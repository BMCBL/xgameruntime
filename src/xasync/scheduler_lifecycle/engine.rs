// SPDX-License-Identifier: GPL-3.0-only
//! Shared executor, context ownership, delayed work and waiter lifecycle.
use super::{Completion, Disposition, Receipt, SubmitError, lock};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

type Id = u64;
type Callback = Box<dyn FnOnce(Disposition) + Send + 'static>;

struct Job {
    id: Id,
    context: Id,
    disposition: Disposition,
    callback: Callback,
    receipt: Receipt,
}

struct ContextState {
    closing: bool,
    orphaned: bool,
    outstanding: usize,
}

#[derive(Default)]
struct State {
    next_id: Id,
    stopping: bool,
    contexts: HashMap<Id, ContextState>,
    ready: VecDeque<Job>,
    delayed: BTreeMap<(Instant, Id), Job>,
    waiting: HashMap<Id, Job>,
}

impl State {
    fn id(&mut self) -> Result<Id, SubmitError> {
        self.next_id = self.next_id.checked_add(1).ok_or(SubmitError::Exhausted)?;
        Ok(self.next_id)
    }

    fn enqueue_cancel(&mut self, mut job: Job) {
        job.disposition = Disposition::Cancelled;
        self.ready.push_back(job);
    }

    // Tasks in ready/delayed/waiting are exclusively held by this mutex.
    // Claimed tasks are uninterruptible; termination waits for their unwind.
    fn terminate(&mut self, id: Id, orphaned: bool) {
        let Some(ctx) = self.contexts.get_mut(&id) else {
            return;
        };
        ctx.orphaned |= orphaned;
        if !ctx.closing {
            ctx.closing = true;
            for job in self.ready.iter_mut().filter(|job| job.context == id) {
                job.disposition = Disposition::Cancelled;
            }
            let keys: Vec<_> = self
                .delayed
                .iter()
                .filter_map(|(key, job)| (job.context == id).then_some(*key))
                .collect();
            for key in keys {
                if let Some(job) = self.delayed.remove(&key) {
                    self.enqueue_cancel(job);
                }
            }
            let keys: Vec<_> = self
                .waiting
                .iter()
                .filter_map(|(key, job)| (job.context == id).then_some(*key))
                .collect();
            for key in keys {
                if let Some(job) = self.waiting.remove(&key) {
                    self.enqueue_cancel(job);
                }
            }
        }
        self.remove_orphan(id);
    }

    fn remove_orphan(&mut self, id: Id) {
        if self
            .contexts
            .get(&id)
            .is_some_and(|c| c.orphaned && c.outstanding == 0)
        {
            self.contexts.remove(&id);
        }
    }
}

#[derive(Default)]
struct Core {
    state: Mutex<State>,
    ready: Condvar,
    timer: Condvar,
    drained: Condvar,
}

impl Core {
    fn terminate(&self, id: Id, orphaned: bool) {
        lock(&self.state).terminate(id, orphaned);
        self.ready.notify_all();
        self.timer.notify_one();
        self.drained.notify_all();
    }

    fn stop(&self) {
        let mut state = lock(&self.state);
        state.stopping = true;
        let ids: Vec<_> = state.contexts.keys().copied().collect();
        for id in ids {
            state.terminate(id, false);
        }
        drop(state);
        self.ready.notify_all();
        self.timer.notify_one();
        self.drained.notify_all();
    }

    fn worker(&self) {
        loop {
            let job = {
                let mut state = lock(&self.state);
                loop {
                    if let Some(job) = state.ready.pop_front() {
                        break job;
                    }
                    if state.stopping {
                        return;
                    }
                    state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            };
            let Job {
                context,
                disposition,
                callback,
                receipt,
                ..
            } = job;
            let panicked = panic::catch_unwind(AssertUnwindSafe(|| callback(disposition))).is_err();
            receipt.publish(Completion {
                disposition,
                panicked,
            });
            let mut state = lock(&self.state);
            let ctx = state
                .contexts
                .get_mut(&context)
                .expect("accepted task must retain its context until completion");
            ctx.outstanding = ctx
                .outstanding
                .checked_sub(1)
                .expect("task must be consumed exactly once");
            let drained = ctx.closing && ctx.outstanding == 0;
            state.remove_orphan(context);
            if drained {
                self.drained.notify_all();
            }
        }
    }

    fn timer_worker(&self) {
        let mut state = lock(&self.state);
        loop {
            if state.stopping {
                return;
            }
            match state.delayed.first_key_value().map(|(key, _)| *key) {
                Some(key) if key.0 <= Instant::now() => {
                    let job = state.delayed.remove(&key).expect("timer entry");
                    state.ready.push_back(job);
                    self.ready.notify_one();
                }
                Some(key) => {
                    let delay = key.0.saturating_duration_since(Instant::now());
                    (state, _) = self
                        .timer
                        .wait_timeout(state, delay)
                        .unwrap_or_else(|e| e.into_inner());
                }
                None => {
                    state = self.timer.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
    }
}

/// Owns one physical worker pool and one timer thread. Multiple independent
/// contexts can share these workers without sharing their termination state.
pub struct Scheduler {
    core: Arc<Core>,
    threads: Vec<JoinHandle<()>>,
}

impl Scheduler {
    pub fn new(worker_count: usize) -> io::Result<Self> {
        if worker_count == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no workers"));
        }
        let mut scheduler = Self {
            core: Arc::new(Core::default()),
            threads: Vec::new(),
        };
        for i in 0..worker_count {
            let worker = scheduler.core.clone();
            scheduler.threads.push(
                thread::Builder::new()
                    .name(format!("scheduler-worker-{i}"))
                    .spawn(move || worker.worker())?,
            );
        }
        let timer = scheduler.core.clone();
        scheduler.threads.push(
            thread::Builder::new()
                .name("scheduler-timer".into())
                .spawn(move || timer.timer_worker())?,
        );
        Ok(scheduler)
    }

    pub fn context(&self) -> Result<QueueContext, SubmitError> {
        let mut state = lock(&self.core.state);
        if state.stopping {
            return Err(SubmitError::Closed);
        }
        let id = state.id()?;
        state.contexts.insert(
            id,
            ContextState {
                closing: false,
                orphaned: false,
                outstanding: 0,
            },
        );
        Ok(QueueContext(Arc::new(ContextLease {
            core: self.core.clone(),
            id,
        })))
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.core.stop();
        // Destruction within a callback cannot synchronously join itself or
        // other callbacks that are waiting for it. Threads still own Core and
        // drain accepted work. An external owner joins all of them.
        let reentrant = self
            .threads
            .iter()
            .any(|h| h.thread().id() == thread::current().id());
        if !reentrant {
            for thread in self.threads.drain(..) {
                let _ = thread.join();
            }
        }
    }
}

struct ContextLease {
    core: Arc<Core>,
    id: Id,
}

impl Drop for ContextLease {
    fn drop(&mut self) {
        self.core.terminate(self.id, true);
    }
}

#[derive(Clone)]
pub struct QueueContext(Arc<ContextLease>);

enum Location {
    Ready,
    Delayed(Instant),
    Waiting,
}

impl QueueContext {
    fn insert(&self, location: Location, callback: Callback) -> Result<(Id, Receipt), SubmitError> {
        let core = &self.0.core;
        let mut state = lock(&core.state);
        let context = self.0.id;
        if state.stopping || !state.contexts.get(&context).is_some_and(|c| !c.closing) {
            return Err(SubmitError::Closed);
        }
        let id = state.id()?;
        let ctx = state.contexts.get_mut(&context).expect("live context");
        ctx.outstanding = ctx
            .outstanding
            .checked_add(1)
            .ok_or(SubmitError::Exhausted)?;
        let receipt = Receipt::default();
        let job = Job {
            id,
            context,
            disposition: Disposition::Run,
            callback,
            receipt: receipt.clone(),
        };
        match location {
            Location::Ready => {
                state.ready.push_back(job);
                core.ready.notify_one();
            }
            Location::Delayed(deadline) => {
                state.delayed.insert((deadline, id), job);
                core.timer.notify_one();
            }
            Location::Waiting => {
                state.waiting.insert(id, job);
            }
        }
        Ok((id, receipt))
    }

    pub fn submit(
        &self,
        callback: impl FnOnce(Disposition) + Send + 'static,
    ) -> Result<Receipt, SubmitError> {
        self.insert(Location::Ready, Box::new(callback))
            .map(|(_, receipt)| receipt)
    }

    pub fn submit_after(
        &self,
        delay: Duration,
        callback: impl FnOnce(Disposition) + Send + 'static,
    ) -> Result<Receipt, SubmitError> {
        let deadline = Instant::now()
            .checked_add(delay)
            .ok_or(SubmitError::InvalidDelay)?;
        self.insert(Location::Delayed(deadline), Box::new(callback))
            .map(|(_, receipt)| receipt)
    }

    /// A one-shot wait registration, signalled by its owner without a blocked
    /// waiter thread. Unregister can cancel even a signalled but unclaimed job.
    pub fn register_wait(
        &self,
        callback: impl FnOnce(Disposition) + Send + 'static,
    ) -> Result<WaitTicket, SubmitError> {
        let (id, receipt) = self.insert(Location::Waiting, Box::new(callback))?;
        Ok(WaitTicket {
            lease: Arc::new(WaitLease {
                core: Arc::downgrade(&self.0.core),
                id,
            }),
            receipt,
        })
    }

    pub fn terminate(&self) {
        self.0.core.terminate(self.0.id, false);
    }

    pub fn wait_terminated(&self, timeout: Duration) -> bool {
        let core = &self.0.core;
        let still_live = |s: &mut State| {
            s.contexts
                .get(&self.0.id)
                .is_some_and(|ctx| !ctx.closing || ctx.outstanding != 0)
        };
        let (mut state, _) = core
            .drained
            .wait_timeout_while(lock(&core.state), timeout, still_live)
            .unwrap_or_else(|e| e.into_inner());
        !still_live(&mut state)
    }
}

#[derive(Clone)]
pub struct WaitTicket {
    lease: Arc<WaitLease>,
    receipt: Receipt,
}

struct WaitLease {
    core: Weak<Core>,
    id: Id,
}

impl Drop for WaitLease {
    fn drop(&mut self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let mut state = lock(&core.state);
        // Dropping the last registration abandons only an unsignalled wait.
        // A signal already admitted to the ready queue retains its disposition.
        if let Some(job) = state.waiting.remove(&self.id) {
            state.enqueue_cancel(job);
            core.ready.notify_one();
        }
    }
}

impl WaitTicket {
    pub fn receipt(&self) -> Receipt {
        self.receipt.clone()
    }

    pub fn signal(&self) -> bool {
        let Some(core) = self.lease.core.upgrade() else {
            return false;
        };
        let mut state = lock(&core.state);
        let Some(job) = state.waiting.remove(&self.lease.id) else {
            return false;
        };
        state.ready.push_back(job);
        core.ready.notify_one();
        true
    }

    /// true: no normal readiness callback can start; a cancellation will
    /// be delivered. false: it has already been cancelled, claimed or finished.
    /// receipt().wait(...) is the explicit barrier for callback unwinding.
    pub fn unregister(&self) -> bool {
        let Some(core) = self.lease.core.upgrade() else {
            return false;
        };
        let mut state = lock(&core.state);
        if let Some(job) = state.waiting.remove(&self.lease.id) {
            state.enqueue_cancel(job);
            core.ready.notify_one();
            return true;
        }
        if let Some(job) = state.ready.iter_mut().find(|job| job.id == self.lease.id) {
            if job.disposition == Disposition::Run {
                job.disposition = Disposition::Cancelled;
                return true;
            }
        }
        false
    }
}
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

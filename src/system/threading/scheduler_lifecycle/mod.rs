// SPDX-License-Identifier: GPL-3.0-only
//! Standalone scheduler lifecycle API, independent of the platform ABI.
//! From the project root: rustc --edition=2024 --test src/system/threading/scheduler_lifecycle/mod.rs -o /tmp/scheduler-lifecycle-tests
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

mod engine;
pub use engine::{QueueContext, Scheduler, WaitTicket};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Run,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub disposition: Disposition,
    pub panicked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    Closed,
    Exhausted,
    InvalidDelay,
}

#[derive(Clone, Default)]
pub struct Receipt(Arc<(Mutex<Option<Completion>>, Condvar)>);

impl Receipt {
    pub fn completion(&self) -> Option<Completion> {
        *lock(&self.0.0)
    }

    pub fn wait(&self, timeout: Duration) -> Option<Completion> {
        let (value, cv) = &*self.0;
        let (done, _) = cv
            .wait_timeout_while(lock(value), timeout, |v| v.is_none())
            .unwrap_or_else(|e| e.into_inner());
        *done
    }

    fn publish(&self, value: Completion) {
        let (done, cv) = &*self.0;
        let mut done = lock(done);
        debug_assert!(done.is_none());
        *done = Some(value);
        cv.notify_all();
    }
}

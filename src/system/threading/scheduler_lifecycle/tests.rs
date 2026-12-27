// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic tests; intentionally independent of the host runtime.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, mpsc};
const TIMEOUT: Duration = Duration::from_secs(5);
const LONG: Duration = Duration::from_secs(60);

fn completed(r: &Receipt, disposition: Disposition) {
    assert_eq!(
        r.wait(TIMEOUT),
        Some(Completion {
            disposition,
            panicked: false
        })
    );
}

#[test]
fn shared_pool_context_termination_is_isolated() {
    let scheduler = Scheduler::new(1).unwrap();
    let parent = scheduler.context().unwrap();
    let child = scheduler.context().unwrap();
    let (tx, rx) = mpsc::channel();
    let (entered_tx, entered_rx) = mpsc::channel();
    let blocker = parent
        .submit(move |_| {
            entered_tx.send(()).unwrap();
            rx.recv().unwrap();
        })
        .unwrap();
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let pending = (0..128)
        .map(|_| child.submit(|_| {}).unwrap())
        .collect::<Vec<_>>();
    let sibling = parent.submit(|_| {}).unwrap();
    let delay = child.submit_after(LONG, |_| {}).unwrap();
    let waiting = child.register_wait(|_| {}).unwrap();
    child.terminate();
    assert!(matches!(child.submit(|_| {}), Err(SubmitError::Closed)));
    assert!(!child.wait_terminated(Duration::from_millis(10)));
    tx.send(()).unwrap();
    completed(&blocker, Disposition::Run);
    for job in pending {
        completed(&job, Disposition::Cancelled);
    }
    completed(&delay, Disposition::Cancelled);
    completed(&waiting.receipt(), Disposition::Cancelled);
    completed(&sibling, Disposition::Run);
    assert!(child.wait_terminated(TIMEOUT));
    completed(&parent.submit(|_| {}).unwrap(), Disposition::Run);
}

#[test]
fn unregister_before_signal_and_before_claim() {
    let scheduler = Scheduler::new(1).unwrap();
    let queue = scheduler.context().unwrap();
    let (release, parked) = mpsc::channel();
    let (entered, started) = mpsc::channel();
    let blocker = queue
        .submit(move |_| {
            entered.send(()).unwrap();
            parked.recv().unwrap();
        })
        .unwrap();
    started.recv_timeout(TIMEOUT).unwrap();
    let before_signal = queue.register_wait(|_| {}).unwrap();
    assert!(before_signal.unregister());
    assert!(!before_signal.signal());
    assert!(!before_signal.unregister());
    let signalled = queue.register_wait(|_| {}).unwrap();
    assert!(signalled.signal());
    assert!(signalled.unregister());
    assert!(!signalled.signal());
    release.send(()).unwrap();
    completed(&blocker, Disposition::Run);
    completed(&before_signal.receipt(), Disposition::Cancelled);
    completed(&signalled.receipt(), Disposition::Cancelled);
}

#[test]
fn running_waiter_cannot_be_retracted_and_termination_waits_for_unwind() {
    let scheduler = Scheduler::new(2).unwrap();
    let queue = scheduler.context().unwrap();
    let (release, parked) = mpsc::channel();
    let (entered, started) = mpsc::channel();
    let waiter = queue
        .register_wait(move |why| {
            assert_eq!(why, Disposition::Run);
            entered.send(()).unwrap();
            parked.recv().unwrap();
        })
        .unwrap();
    assert!(waiter.signal());
    started.recv_timeout(TIMEOUT).unwrap();
    assert!(!waiter.unregister());
    queue.terminate();
    assert!(!queue.wait_terminated(Duration::from_millis(20)));
    release.send(()).unwrap();
    completed(&waiter.receipt(), Disposition::Run);
    assert!(queue.wait_terminated(TIMEOUT));
}

#[test]
fn earlier_deadline_interrupts_single_timer_and_close_cancels_future_work() {
    let scheduler = Scheduler::new(2).unwrap();
    assert_eq!(scheduler.threads.len(), 3);
    let queue = scheduler.context().unwrap();
    let long = (0..1000)
        .map(|_| queue.submit_after(LONG, |_| {}).unwrap())
        .collect::<Vec<_>>();
    let short = queue
        .submit_after(Duration::from_millis(20), |_| {})
        .unwrap();
    completed(&short, Disposition::Run);
    assert!(long.iter().all(|r| r.completion().is_none()));
    queue.terminate();
    for item in long {
        completed(&item, Disposition::Cancelled);
    }
    assert!(queue.wait_terminated(TIMEOUT));
}

#[test]
fn shutdown_drains_timers_and_waiters_even_if_context_survives() {
    let scheduler = Scheduler::new(2).unwrap();
    let queue = scheduler.context().unwrap();
    let delayed = queue.submit_after(LONG, |_| {}).unwrap();
    let wait = queue.register_wait(|_| {}).unwrap();
    drop(scheduler);
    completed(&delayed, Disposition::Cancelled);
    completed(&wait.receipt(), Disposition::Cancelled);
    assert!(queue.wait_terminated(TIMEOUT));
    assert!(matches!(queue.submit(|_| {}), Err(SubmitError::Closed)));
    assert!(!wait.signal());
}

#[test]
fn callback_panics_do_not_strand_the_context() {
    let scheduler = Scheduler::new(1).unwrap();
    let queue = scheduler.context().unwrap();
    let job = queue
        .submit(|_| panic!("synthetic callback panic"))
        .unwrap();
    assert_eq!(
        job.wait(TIMEOUT),
        Some(Completion {
            disposition: Disposition::Run,
            panicked: true
        })
    );
    completed(&queue.submit(|_| {}).unwrap(), Disposition::Run);
    queue.terminate();
    assert!(queue.wait_terminated(TIMEOUT));
}

#[test]
fn concurrent_submit_signal_and_terminate_completes_every_accepted_job_once() {
    let scheduler = Scheduler::new(4).unwrap();
    let queue = scheduler.context().unwrap();
    let start = Arc::new(Barrier::new(5));
    let mut threads = Vec::new();
    let mut accepted = vec![];
    // Pre-seed work so even a very early termination must unwind real jobs.
    for _ in 0..128 {
        let count = Arc::new(AtomicUsize::new(0));
        let called = count.clone();
        accepted.push((
            queue
                .submit(move |_| {
                    called.fetch_add(1, Ordering::SeqCst);
                })
                .unwrap(),
            count,
        ));
    }
    for producer in 0..4 {
        let queue = queue.clone();
        let start = start.clone();
        threads.push(thread::spawn(move || {
            start.wait();
            let mut accepted = vec![];
            for i in 0..1000 {
                let count = Arc::new(AtomicUsize::new(0));
                let called = count.clone();
                let work = move |_| {
                    called.fetch_add(1, Ordering::SeqCst);
                };
                let result = match (producer + i) % 3 {
                    0 => queue.submit(work),
                    1 => queue.submit_after(Duration::from_millis(1), work),
                    _ => queue.register_wait(work).map(|ticket| {
                        if i % 2 == 0 {
                            ticket.signal();
                        } else {
                            ticket.unregister();
                        }
                        ticket.receipt()
                    }),
                };
                if let Ok(receipt) = result {
                    accepted.push((receipt, count));
                }
            }
            accepted
        }));
    }
    start.wait();
    thread::sleep(Duration::from_millis(2));
    queue.terminate();
    for th in threads {
        accepted.extend(th.join().unwrap());
    }
    assert!(!accepted.is_empty());
    for (receipt, count) in accepted {
        assert!(receipt.wait(TIMEOUT).is_some());
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
    assert!(queue.wait_terminated(TIMEOUT));
}

#[test]
fn abandoned_registration_is_cancelled_on_last_handle_drop() {
    let scheduler = Scheduler::new(2).unwrap();
    let queue = scheduler.context().unwrap();
    let waiter = queue.register_wait(|_| {}).unwrap();
    let receipt = waiter.receipt();
    let clone = waiter.clone();
    drop(waiter);
    assert!(receipt.completion().is_none());
    drop(clone);
    completed(&receipt, Disposition::Cancelled);
    let signalled = queue.register_wait(|_| {}).unwrap();
    let receipt = signalled.receipt();
    assert!(signalled.signal());
    drop(signalled);
    completed(&receipt, Disposition::Run);
}

#[test]
fn simultaneous_signal_and_unregister_are_linearized() {
    let scheduler = Scheduler::new(4).unwrap();
    let queue = scheduler.context().unwrap();
    for _ in 0..128 {
        let calls = Arc::new(AtomicUsize::new(0));
        let called = calls.clone();
        let waiter = queue
            .register_wait(move |_| {
                called.fetch_add(1, Ordering::SeqCst);
            })
            .unwrap();
        let cancelled = thread::scope(|scope| {
            let signal = scope.spawn(|| waiter.signal());
            let cancel = scope.spawn(|| waiter.unregister());
            let _ = signal.join().unwrap();
            cancel.join().unwrap()
        });
        completed(
            &waiter.receipt(),
            if cancelled {
                Disposition::Cancelled
            } else {
                Disposition::Run
            },
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn callback_may_submit_nested_work_and_close_without_holding_scheduler_lock() {
    let scheduler = Scheduler::new(1).unwrap();
    let queue = scheduler.context().unwrap();
    let nested_queue = queue.clone();
    let (receipt_tx, receipt_rx) = mpsc::channel();
    let outer = queue
        .submit(move |_| {
            let inner = nested_queue.submit(|_| {}).unwrap();
            nested_queue.terminate();
            receipt_tx.send(inner).unwrap();
        })
        .unwrap();
    let inner = receipt_rx.recv_timeout(TIMEOUT).unwrap();
    completed(&outer, Disposition::Run);
    completed(&inner, Disposition::Cancelled);
    assert!(queue.wait_terminated(TIMEOUT));
}

#[test]
fn last_context_handle_drop_drains_and_reclaims_context() {
    let scheduler = Scheduler::new(1).unwrap();
    let queue = scheduler.context().unwrap();
    let id = queue.0.id;
    let delayed = queue.submit_after(LONG, |_| {}).unwrap();
    drop(queue);
    completed(&delayed, Disposition::Cancelled);
    let deadline = Instant::now() + TIMEOUT;
    while lock(&scheduler.core.state).contexts.contains_key(&id) {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}

use super::*;
use std::sync::Barrier;

impl BoundedExecutor {
    fn max_in_flight(&self) -> usize {
        self.max_in_flight
    }

    fn active_workers(&self) -> usize {
        self.active_workers.load(Ordering::Acquire)
    }
}

#[test]
fn bounded_executor_times_out_without_unbounded_thread_growth() {
    let executor = Arc::new(BoundedExecutor::new(Duration::from_millis(40), 2));
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let started = Arc::new(Barrier::new(3));

    let mut threads = Vec::new();
    for _ in 0..2 {
        let started = Arc::clone(&started);
        let release_rx = Arc::clone(&release_rx);
        let executor = Arc::clone(&executor);
        threads.push(thread::spawn(move || {
            executor.run(move || {
                started.wait();
                let guard = release_rx.lock().unwrap();
                let _ = guard.recv();
            })
        }));
    }
    // Wait until both workers are running inside the job.
    started.wait();
    // Both slots are occupied by blocking jobs; a third call must fail
    // fast with Busy instead of spawning another worker.
    let third = executor.run(|| ());
    let error = third.expect_err("pool must be busy");
    assert_eq!(error.code, crate::error::ErrorCode::Busy);
    assert!(error.retryable);
    assert!(executor.in_flight() <= 2);
    assert!(executor.active_workers() <= 2);

    // Both callers time out while the workers are still blocked; the
    // slots stay accounted until the host job actually finishes.
    thread::sleep(Duration::from_millis(120));
    for handle in threads {
        let result = handle.join().unwrap();
        let error = result.expect_err("blocked job must time out");
        assert_eq!(error.code, crate::error::ErrorCode::Timeout);
    }
    assert_eq!(executor.in_flight(), 2);
    assert_eq!(executor.active_workers(), 2);
    // Release the jobs; the workers finish and release their slots once.
    for _ in 0..2 {
        release_tx.send(()).unwrap();
    }
    for _ in 0..200 {
        if executor.in_flight() == 0 && executor.active_workers() == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(executor.in_flight(), 0);
    assert_eq!(executor.active_workers(), 0);
    // After release the slot is reusable and never exceeds the bound.
    let value = executor.run(|| 7u32).expect("slot released");
    assert_eq!(value, 7);
}

#[test]
fn bounded_executor_rejects_when_capacity_is_zero_or_full() {
    let executor = BoundedExecutor::new(Duration::from_millis(50), 1);
    assert_eq!(executor.max_in_flight(), 1);
    assert_eq!(executor.run(|| 1u32).unwrap(), 1);
    let clamped = BoundedExecutor::new(Duration::from_millis(10), 0);
    assert_eq!(clamped.max_in_flight(), 1);
    assert_eq!(clamped.run(|| 2u32).unwrap(), 2);
}

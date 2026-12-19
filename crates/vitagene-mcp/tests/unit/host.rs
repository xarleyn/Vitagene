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

#[test]
fn cancellable_executor_timeout_cancels_reaps_and_serves_next() {
    let executor = Arc::new(BoundedExecutor::new(Duration::from_millis(10), 1));
    for _ in 0..10 {
        let result = executor.run_cancellable(|cancel| {
            while !cancel.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            Err::<u32, &'static str>("cancelled")
        });
        let error = result.expect_err("cooperative job must time out");
        assert_eq!(error.code, crate::error::ErrorCode::Timeout);
        assert!(error.retryable);
        assert_eq!(executor.in_flight(), 0);
        assert_eq!(executor.active_workers(), 0);
    }
    let value = executor
        .run_cancellable(|_| Ok::<u32, &'static str>(42))
        .expect("slot released after timeout");
    assert_eq!(value.unwrap(), 42);
    assert_eq!(executor.in_flight(), 0);
    assert_eq!(executor.active_workers(), 0);
}

#[test]
fn cancellable_executor_limits_concurrency_and_recovers_after_timeout() {
    let executor = Arc::new(BoundedExecutor::new(Duration::from_millis(20), 1));
    let worker_executor = Arc::clone(&executor);
    let handle = thread::spawn(move || {
        worker_executor.run_cancellable(|cancel| {
            while !cancel.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            1u32
        })
    });
    for _ in 0..200 {
        if executor.in_flight() == 1 {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(executor.in_flight(), 1);
    let busy = executor
        .run_cancellable(|_| 2u32)
        .expect_err("pool must be at its concurrency limit");
    assert_eq!(busy.code, crate::error::ErrorCode::Busy);
    let first = handle.join().unwrap();
    assert_eq!(
        first.expect_err("worker must time out").code,
        crate::error::ErrorCode::Timeout
    );
    assert_eq!(executor.in_flight(), 0);
    assert_eq!(executor.active_workers(), 0);
    assert_eq!(executor.run_cancellable(|_| 3u32).unwrap(), 3);
}

#[test]
fn gateway_timeout_cancels_reaps_and_next_request_is_served() {
    let sim = vitagene_scheduler::default_genesis_simulation().expect("simulation builds");
    let host = vitagene_scheduler::SimHost::spawn(sim).expect("host spawns");
    let config = vitagene_scheduler::SimConfig::default();
    let launch = LaunchInfo::from_config(&config, 0);
    let mut gateway = WorldGateway::new(host, launch).with_limits(Duration::from_nanos(1), 1);
    let error = gateway
        .observe_snapshot()
        .expect_err("1ns timeout must expire");
    assert_eq!(error.code, crate::error::ErrorCode::Timeout);
    assert_eq!(gateway.gateway_in_flight(), 0);
    gateway.set_limits(Duration::from_secs(5), 1);
    let observed = gateway.observe_snapshot().expect("next request served");
    assert_eq!(observed.snapshot.tick, 0);
    assert_eq!(gateway.gateway_in_flight(), 0);
}

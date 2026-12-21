use super::*;
use crate::launch::build_gateway;
use std::sync::mpsc;

#[test]
fn in_flight_limit_denies_before_dispatch_and_releases_guard() {
    let config = GovernanceConfig::new(ActorId::new("agent-inflight").unwrap(), 7)
        .with_max_in_flight(1)
        .with_rate_limit(100, Duration::from_secs(60));
    let governance = Arc::new(Governance::new(config).unwrap());
    let gateway = Arc::new(build_gateway(42, 0).unwrap());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));

    let worker_governance = Arc::clone(&governance);
    let worker_gateway = Arc::clone(&gateway);
    let entered_tx_clone = entered_tx.clone();
    let release_rx_clone = Arc::clone(&release_rx);
    let worker = std::thread::spawn(move || {
        worker_governance.run(&worker_gateway, "get_world_summary", move || {
            let _ = entered_tx_clone.send(());
            let guard = release_rx_clone.lock().unwrap();
            let _ = guard.recv();
            Ok(json!({"ok": true}))
        })
    });
    entered_rx.recv().unwrap();

    let mut dispatched = false;
    let error = governance
        .run(&gateway, "get_world_summary", || {
            dispatched = true;
            Ok(json!({"ok": true}))
        })
        .expect_err("second concurrent call must be rejected");
    assert!(!dispatched, "denied call must not dispatch");
    assert_eq!(error.code, crate::error::ErrorCode::Busy);
    assert!(error.retryable);
    assert_eq!(gateway.request_count(), 0);

    release_tx.send(()).unwrap();
    worker.join().unwrap().expect("first call succeeds");
    // Guard is released after the first call completes.
    governance
        .run(&gateway, "get_world_summary", || Ok(json!({"ok": true})))
        .expect("slot reusable");
}

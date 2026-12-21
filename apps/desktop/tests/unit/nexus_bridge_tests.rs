use super::*;
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, default_genesis_simulation};

#[test]
fn expanding_from_desktop_replaces_the_frame_subscription_and_resumes() {
    let dir = tests::TestDir::new("nexus-expansion");
    let repo = WorldRepository::open(&dir.path).unwrap();
    let host = SimHost::spawn_with_repository(
        default_genesis_simulation().unwrap(),
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        repo,
    )
    .unwrap();
    let backend = SchedulerBackend::from_host_with_repository_dir(host, &dir.path);
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    let receive = |epoch, tick| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(delivery) = bridge.poll_frame()
                && delivery.frame.tick == tick
                && delivery.frame.world_epoch == epoch
            {
                assert_eq!(delivery.frame.summary.state, SimState::Paused);
                let config = bridge.world_configuration(&delivery.frame).unwrap();
                break (delivery.frame.branch_id, config);
            }
            assert!(Instant::now() < deadline, "timed out at {epoch}/{tick}");
            thread::sleep(Duration::from_millis(2));
        }
    };
    let (original, initial) = receive(0, 0);
    assert_eq!(initial.territory_side, 1);
    assert_eq!(bridge.step(2).unwrap(), CommandOutcome::Queued);
    receive(0, 2);
    assert_eq!(
        bridge
            .command(BridgeCommand::ExpandWorld { side: 1, epoch: 0 })
            .unwrap(),
        CommandOutcome::Queued
    );
    let (branch, expanded) = receive(1, 2);
    assert_ne!(branch, original);
    assert_eq!(expanded.territory_side, 3);
    assert_eq!(
        expanded.geometry.width_cells,
        3 * initial.geometry.width_cells
    );
    assert_eq!(
        expanded.geometry.height_cells,
        3 * initial.geometry.height_cells
    );
    assert_eq!(bridge.step(1).unwrap(), CommandOutcome::Queued);
    assert_eq!(receive(1, 3).0, branch);
}

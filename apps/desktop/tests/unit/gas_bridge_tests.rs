use super::*;
use vitagene_persistence::CommitRequest;
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, Ruleset, SimConfig, Simulation};

fn report(tick: u64) -> Arc<GasReport> {
    Arc::new(GasReport {
        start_tick: 0,
        end_tick: tick,
        width: 1,
        height: 1,
        cell_size_raw: 1 << 16,
        tile_size: 8,
        photooxidation_enabled: false,
        total: GasRegion::default(),
        regions: vec![GasRegion::default()],
    })
}

#[test]
fn gas_report_stays_with_accepted_frame_through_coalescing_rejection_and_reset() {
    let world = DemoWorld::new(4);
    let frame = |id| world.build_frame(id, id, id, SimState::Paused, 1, 1);
    let mut slot = BridgeShared::new("test", CheckpointSupport::Unavailable("test".into()));
    slot.accept_frame_with_gas(frame(1), Some(report(1)))
        .unwrap();
    let last = report(2);
    slot.accept_frame_with_gas(frame(2), Some(last.clone()))
        .unwrap();
    assert!(
        slot.accept_frame_with_gas(frame(1), Some(report(1)))
            .is_err()
    );
    let (delivery, gas) = slot.take_latest_with_gas().unwrap();
    assert_eq!(delivery.frame.tick, 2);
    assert!(Arc::ptr_eq(&gas.unwrap(), &last));
    slot.accept_frame_with_gas(frame(3), Some(report(2)))
        .unwrap();
    assert!(slot.take_latest_with_gas().unwrap().1.is_none());
    slot.accept_frame_with_gas(frame(4), Some(report(4)))
        .unwrap();
    slot.accept_frame(frame(5)).unwrap();
    assert!(slot.take_latest_with_gas().unwrap().1.is_none());
    slot.accept_frame_with_gas(frame(6), Some(report(6)))
        .unwrap();
    slot.reset_for_world_activation(0, 0, SimState::Paused);
    assert!(slot.take_latest_with_gas().is_none());
}

#[test]
fn gas_report_reaches_desktop_on_pause_and_restarts_at_loaded_tick() {
    const Q: i32 = 1 << 16;
    let mut config = SimConfig {
        initial_cells: 1,
        light_uniform_raw: Q,
        ..SimConfig::default()
    };
    config.set_ruleset_profile(Ruleset::EcologyV4);
    config.abiotic.carbon_dioxide_uniform_raw = 4 * Q;
    let mut sim =
        Simulation::from_asm(config, "GENE Day\n LOAD R0, #1\n CONVERT R0, 0, 1\nEND\n").unwrap();
    sim.run_ticks(6).unwrap();
    let dir = tests::TestDir::new("gas-restart");
    let repo = WorldRepository::open(&dir.path).unwrap();
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
            CommitRequest::manual(HOST_BRANCH_ID, None, "gas-restart"),
        )
        .unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let backend = SchedulerBackend::from_host_with_repository_dir(host, &dir.path);
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    let receive = |epoch, tick| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((delivery, report)) = bridge.poll_frame_with_gas()
                && delivery.frame.tick == tick
                && delivery.frame.world_epoch == epoch
            {
                let report = report.expect("an ecology 4 frame carries its own report");
                assert_eq!(report.end_tick, delivery.frame.tick);
                assert_eq!(delivery.frame.summary.state, SimState::Paused);
                break report;
            }
            assert!(Instant::now() < deadline, "timed out at tick {tick}");
            thread::sleep(Duration::from_millis(2));
        }
    };
    let initial = receive(0, 6);
    assert_eq!(initial.total.produced_raw, 0);
    assert_eq!(initial.start_tick, 6);
    assert_eq!(bridge.step(6).unwrap(), CommandOutcome::Queued);
    let stepped = receive(0, 12);
    assert_eq!(stepped.total.produced_raw, i64::from(Q));
    assert_eq!(stepped.total.producer.unwrap().raw(), 1);
    assert_eq!(
        stepped.total.oxygen_raw - initial.total.oxygen_raw,
        i64::from(Q)
    );
    assert_eq!(
        initial.total.carbon_dioxide_raw - stepped.total.carbon_dioxide_raw,
        i64::from(Q)
    );
    assert_eq!(
        stepped
            .regions
            .iter()
            .filter(|tile| tile.producer.is_some())
            .count(),
        1
    );
    bridge.request_keyframe().unwrap();
    assert_eq!(receive(0, 12), stepped);
    bridge
        .restore_checkpoint(RestoreCommandV1 { checkpoint_id })
        .unwrap();
    assert_eq!(receive(1, 6), initial);
    bridge.step(6).unwrap();
    assert_eq!(receive(1, 12), stepped);
}

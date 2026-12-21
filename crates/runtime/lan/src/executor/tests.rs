use super::*;
use vitagene_scheduler::desktop_living_simulation;

fn wait(client: &Client, ready: impl Fn(&LanSnapshot) -> bool) -> LanSnapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let view = client.snapshot();
        assert!(view.error.is_none(), "{:?}", view.error);
        if ready(&view) {
            return view;
        }
        assert!(Instant::now() < deadline, "{view:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stale_image_reloads_only_that_phase_and_an_aborted_tick_invalidates_all() {
    let loopback = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let main = Client::new(loopback);
    let helper = Client::new(loopback);
    main.dispatch(LanAction::Host);
    let host = wait(&main, |s| s.mode == LanMode::Hosting);
    helper.dispatch(LanAction::Search);
    helper.dispatch(LanAction::Probe(host.address));
    let found = wait(&helper, |s| !s.servers.is_empty());
    helper.dispatch(LanAction::Join {
        server: found.servers[0].clone(),
        code: host.code,
    });
    wait(&main, |s| s.nodes.len() == 2);

    let mut reference = desktop_living_simulation().unwrap();
    let mut sim = desktop_living_simulation().unwrap();
    let mut step = || {
        for _ in 0..3 {
            let mut plan = main.begin_tick().unwrap();
            sim.step_regions(plan.as_mut()).unwrap();
            reference.step().unwrap();
            assert_eq!(sim.state_hash(), reference.state_hash());
        }
        main.snapshot().nodes[1].clone()
    };
    let initial = step();
    assert_eq!(initial.total_syncs, 4);
    let peer = main.shared.lock().unwrap().slots[0].peer.clone().unwrap();
    {
        // Simulate older VM data at the coordinator. The receiving slot must
        // reject these edits and wait for a new image before computing.
        let mut store = peer.store.blocking_lock();
        let vm = (wire::phase_id(RegionPhase::GeneVm), 0);
        let image = store.take(vm, u64::MAX).unwrap();
        store.install(
            vm,
            RegionPhase::GeneVm,
            image.tick - 1,
            &image.input,
            &image.output,
        );
    }
    let recovered = step();
    assert_eq!(recovered.total_syncs, initial.total_syncs + 1);
    assert!(recovered.total_updates > initial.total_updates);
    assert!(main.snapshot().error.is_none());
    // Start a step but never commit. All tentative updates must be discarded.
    main.begin_tick().unwrap().start_tick(6);
    let resumed = step();
    assert_eq!(resumed.total_syncs, recovered.total_syncs + 4);
    assert!(main.snapshot().error.is_none());
    assert_eq!(
        helper.snapshot().nodes[0].resident_bytes,
        resumed.resident_bytes
    );
}

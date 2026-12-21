//! Actual loopback discovery and encrypted UDP work, including a separate process.

use std::{
    io::Write,
    net::{Ipv4Addr, SocketAddrV4},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use vitagene_lan::{Client, LanAction, LanMode, LanSnapshot};
use vitagene_scheduler::{
    default_genesis_simulation, desktop_living_simulation,
    regions::{RegionExecutor, RegionPhase, RegionSource, RegionTask, RegionWorld},
};

const WAIT: Duration = Duration::from_secs(10);

fn wait(client: &Client, test: impl Fn(&LanSnapshot) -> bool) -> LanSnapshot {
    let deadline = Instant::now() + WAIT;
    loop {
        let view = client.snapshot();
        if test(&view) {
            return view;
        }
        assert!(Instant::now() < deadline, "{view:?} {:?}", view.error);
        thread::sleep(Duration::from_millis(10));
    }
}

fn host() -> (Client, LanSnapshot) {
    let client = Client::new(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
    assert!(client.begin_tick().is_none());
    client.dispatch(LanAction::Host);
    let view = wait(&client, |s| s.mode == LanMode::Hosting);
    assert_eq!(view.code.len(), 8);
    assert_eq!(view.nodes.len(), 1);
    assert!(client.begin_tick().is_none());
    (client, view)
}

fn join(address: String, code: String, direct: bool) -> Client {
    let target: SocketAddrV4 = address.parse().unwrap();
    let client = Client::new(SocketAddrV4::new(
        Ipv4Addr::LOCALHOST,
        if direct { 0 } else { target.port() },
    ));
    client.dispatch(LanAction::Search);
    if direct {
        client.dispatch(LanAction::Probe(address.clone()));
    }
    let found = wait(&client, |s| s.servers.iter().any(|e| e.address == address));
    assert!(found.code.is_empty());
    assert!(
        found
            .servers
            .iter()
            .all(|s| s.name.starts_with("Vitagene · "))
    );
    let server = found
        .servers
        .into_iter()
        .find(|e| e.address == address)
        .unwrap();
    client.dispatch(LanAction::Join { server, code });
    client
}

#[test]
fn discovery_still_works_after_an_oversized_datagram() {
    let (main, view) = host();
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.send_to(&[0; 4096], &view.address).unwrap();
    let helper = join(view.address, view.code, true);
    wait(&helper, |s| s.mode == LanMode::Working);
    wait(&main, |s| s.nodes.len() == 2);
}

#[test]
fn rejects_bad_code_and_recovers_on_a_new_search() {
    let (main, view) = host();
    let wrong = if view.code == "00000000" {
        "12345678"
    } else {
        "00000000"
    };
    let helper = join(view.address.clone(), wrong.to_owned(), true);
    wait(&helper, |s| s.error.is_some());
    assert!(main.begin_tick().is_none());
    helper.dispatch(LanAction::Search);
    helper.dispatch(LanAction::Probe(view.address.clone()));
    let discovered = wait(&helper, |s| !s.servers.is_empty());
    let mut stale = discovered.servers[0].clone();
    stale.name.push('X');
    helper.dispatch(LanAction::Join {
        server: stale,
        code: view.code.clone(),
    });
    wait(&helper, |s| {
        s.mode == LanMode::Searching && s.error.is_some()
    });
    assert!(main.begin_tick().is_none());
    helper.dispatch(LanAction::Join {
        server: discovered.servers[0].clone(),
        code: view.code,
    });
    wait(&helper, |s| s.mode == LanMode::Working);
    wait(&main, |s| s.nodes.len() == 2);
    main.dispatch(LanAction::Stop);
    wait(&main, |s| s.mode == LanMode::Off && s.code.is_empty());
    wait(&helper, |s| s.mode == LanMode::Off);
}

#[test]
fn an_assignment_survives_disconnect_and_repartitions_next_tick() {
    let (main, view) = host();
    let helper = join(view.address, view.code, false);
    wait(&helper, |s| s.mode == LanMode::Working);
    wait(&main, |s| s.nodes.len() == 2);
    let mut assignment = main.begin_tick().unwrap();
    let mut sim = default_genesis_simulation().unwrap();
    let mut reference = default_genesis_simulation().unwrap();
    helper.dispatch(LanAction::Stop);
    wait(&main, |s| s.nodes.len() == 1);
    // The old two-way plan still contains the lost node.
    assert_eq!(assignment.partitions(), 2);
    sim.step_regions(assignment.as_mut()).unwrap();
    reference.step().unwrap();
    assert_eq!(sim.state_hash(), reference.state_hash());
    assert!(main.begin_tick().is_none());
    let after = main.snapshot();
    assert!(after.error.as_deref().unwrap().contains("досчитан"));
    assert_eq!(after.status, view.status);
}

#[test]
fn helper_process() {
    if std::env::var_os("VITAGENE_LAN_TEST_CHILD").is_none() {
        return;
    }
    let mut parameters = String::new();
    std::io::stdin().read_line(&mut parameters).unwrap();
    let (address, code) = parameters.trim().split_once(' ').unwrap();
    let helper = join(address.to_owned(), code.to_owned(), false);
    wait(&helper, |s| s.mode == LanMode::Working);
    // EOF is an explicit barrier from the parent, independent of how long
    // full-snapshot comparisons take on a debug runner.
    let mut barrier = String::new();
    assert_eq!(std::io::stdin().read_line(&mut barrier).unwrap(), 0);
    let view = helper.snapshot();
    assert_eq!(view.tick, 12);
    let node = &view.nodes[0];
    assert!((2..=3).contains(&node.region));
    assert!(node.resident_bytes > 0 && node.total_updates > node.total_syncs);
}

// Price the original LAN v1 protocol on the same inputs and actual replies.
// Includes both framing headers and the old zstd level/threshold but no QUIC.
struct Traffic<'a> {
    executor: &'a mut dyn RegionExecutor,
    legacy: &'a mut u64,
}

fn legacy_bytes(payload: &[u8]) -> u64 {
    if payload.len() >= 4096 {
        payload
            .len()
            .min(zstd::bulk::compress(payload, 1).unwrap().len()) as u64
    } else {
        payload.len() as u64
    }
}

impl RegionExecutor for Traffic<'_> {
    fn partitions(&self) -> u8 {
        self.executor.partitions()
    }
    fn start_tick(&mut self, previous: u64) {
        self.executor.start_tick(previous);
    }
    fn commit_tick(&mut self, tick: u64) {
        self.executor.commit_tick(tick);
    }
    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>, String> {
        for task in &tasks[1..] {
            *self.legacy += 18 + 4 + legacy_bytes(&task.payload);
        }
        let replies = self.executor.submit(tick, phase, tasks)?;
        for reply in &replies[1..] {
            *self.legacy += 8 + 4 + legacy_bytes(reply);
        }
        Ok(replies)
    }
}

#[test]
fn two_remote_processes_share_the_live_world_across_all_three_phases() {
    let (main, view) = host();
    let mut children = Vec::new();
    for _ in 0..2 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .env("VITAGENE_LAN_TEST_CHILD", "1")
            .args(["--exact", "helper_process", "--nocapture"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.as_mut().unwrap(),
            "{} {}",
            view.address,
            view.code
        )
        .unwrap();
        children.push(child);
    }
    wait(&main, |s| s.nodes.len() == 3);
    let mut reference = desktop_living_simulation().unwrap();
    let mut sim = desktop_living_simulation().unwrap();
    let mut metrics = LanSnapshot::default();
    let mut legacy = 0;
    let mut warmup = (0, 0);
    for _ in 0..12 {
        let mut plan = main.begin_tick().unwrap();
        assert_eq!(plan.partitions(), 3);
        sim.step_regions(&mut Traffic {
            executor: plan.as_mut(),
            legacy: &mut legacy,
        })
        .unwrap();
        metrics = main.snapshot();
        if metrics.tick == 3 {
            warmup = (
                legacy,
                metrics.nodes.iter().map(|n| n.total_bytes).sum::<u64>(),
            );
        }
        reference.step().unwrap();
        assert_eq!(sim.state_hash(), reference.state_hash());
        assert_eq!(
            sim.to_snapshot_v2_complete(vitagene_scheduler::HOST_WORLD_ID)
                .unwrap(),
            reference
                .to_snapshot_v2_complete(vitagene_scheduler::HOST_WORLD_ID)
                .unwrap()
        );
    }
    assert_eq!(metrics.tick, 12);
    assert_eq!(metrics.nodes.len(), 3);
    let actual = metrics.nodes.iter().map(|n| n.total_bytes).sum::<u64>();
    eprintln!(
        "LAN v1 vs resident in bytes: all 12 ticks {legacy} -> {actual}, ticks 4..12 {} -> {}",
        legacy - warmup.0,
        actual - warmup.1
    );
    assert!(actual < legacy && actual - warmup.1 < legacy - warmup.0);
    eprintln!("{} {:?}", sim.state_hash_hex(), metrics.nodes);
    for node in &metrics.nodes[1..] {
        assert!(node.resident_bytes > 0 && node.total_updates > node.total_syncs);
        assert!(node.bytes > 0 && node.units_fields > 0 && node.busy_us > 0);
    }
    assert!(
        metrics.nodes[1..]
            .iter()
            .any(|n| n.units_vm > 0 && n.units_physics > 0)
    );
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    main.dispatch(LanAction::Stop);
    wait(&main, |s| s.mode == LanMode::Off);
}

#[test]
fn surviving_slot_keeps_its_state_through_local_takeover_and_replacement() {
    let (main, view) = host();
    let join_next = || {
        let client = join(view.address.clone(), view.code.clone(), true);
        wait(&client, |s| s.mode == LanMode::Working);
        client
    };
    let a = join_next();
    wait(&main, |s| s.nodes.len() == 2);
    let b = join_next();
    wait(&main, |s| s.nodes.len() == 3);
    let mut reference = desktop_living_simulation().unwrap();
    let mut sim = desktop_living_simulation().unwrap();
    let mut run = |n| {
        for _ in 0..n {
            let mut plan = main.begin_tick().unwrap();
            sim.step_regions(plan.as_mut()).unwrap();
            reference.step().unwrap();
            assert_eq!(sim.state_hash(), reference.state_hash());
        }
        main.snapshot().nodes
    };
    let before = run(6);
    assert_eq!(b.snapshot().nodes[0].region, 3);
    a.dispatch(LanAction::Stop);
    wait(&main, |s| s.nodes.len() == 3 && s.nodes[1].local);
    let fallback = run(3);
    assert!(fallback[1].local && fallback[1].region == 2);
    assert_eq!(fallback[2].name, before[2].name);
    assert_eq!(fallback[2].total_syncs, before[2].total_syncs);
    assert!(fallback[2].total_updates > before[2].total_updates);

    let c = join_next();
    wait(&main, |s| s.nodes.len() == 3 && !s.nodes[1].local);
    let restored = run(6);
    assert_eq!(c.snapshot().nodes[0].region, 2);
    assert!(restored[1].total_syncs > 0 && restored[1].total_updates > 0);
    assert_eq!(restored[2].name, before[2].name);
    assert_eq!(restored[2].total_syncs, before[2].total_syncs);
    // A genuinely new slot changes geometry and invalidates every old base.
    let _d = join_next();
    wait(&main, |s| s.nodes.len() == 4);
    let larger = run(3);
    assert!(larger[2].total_syncs > before[2].total_syncs);
    assert_eq!(
        sim.to_snapshot_v2_complete(vitagene_scheduler::HOST_WORLD_ID)
            .unwrap(),
        reference
            .to_snapshot_v2_complete(vitagene_scheduler::HOST_WORLD_ID)
            .unwrap()
    );
}

#[test]
fn changing_world_epoch_and_rewinding_start_with_full_images() {
    let (main, view) = host();
    let _helper = join(view.address, view.code, true);
    wait(&main, |s| s.nodes.len() == 2);
    let game = vitagene_scheduler::SimHost::spawn_default().unwrap();
    let run = |sim: &mut vitagene_scheduler::Simulation, epoch| {
        for _ in 0..3 {
            let mut plan = main
                .begin_world_tick(RegionWorld {
                    world: game.world_id(),
                    branch: game.branch_id(),
                    epoch,
                })
                .unwrap();
            sim.step_regions(plan.as_mut()).unwrap();
        }
        main.snapshot().nodes[1].total_syncs
    };
    let mut sim = default_genesis_simulation().unwrap();
    let first = run(&mut sim, 10);
    assert!(first > 0);
    let switched = run(&mut sim, 11);
    assert!(switched > first);
    let mut rewound = default_genesis_simulation().unwrap();
    assert!(run(&mut rewound, 11) > switched);
    let mut reference = default_genesis_simulation().unwrap();
    reference.run_ticks(3).unwrap();
    assert_eq!(rewound.state_hash(), reference.state_hash());
}

#[test]
fn game_host_uses_paired_workers_and_can_detach_while_paused() {
    use std::sync::Arc;
    use vitagene_protocol::sim::{SimCommandV1, SimRequestV1, SimStatus, StepCommandV1};
    use vitagene_scheduler::SimHost;

    let (main, view) = host();
    let main = Arc::new(main);
    let helper = join(view.address, view.code, true);
    wait(&helper, |s| s.mode == LanMode::Working);
    wait(&main, |s| s.nodes.len() == 2);
    let game = SimHost::spawn_default().unwrap();
    game.set_region_source(Some(main.clone()));
    let step = |id, revision| {
        let reply = game
            .request(SimRequestV1::command(
                id,
                42,
                game.world_id(),
                game.branch_id(),
                game.world_epoch(),
                revision,
                SimCommandV1::Step(StepCommandV1 { count: 6 }),
            ))
            .unwrap();
        assert_eq!(reply.status, SimStatus::Completed);
    };
    step(1, 0);
    let view = wait(&helper, |s| s.tick == 6);
    assert!(
        view.nodes[0].units_fields > 0
            && view.nodes[0].units_physics > 0
            && view.nodes[0].units_vm > 0
    );
    game.set_region_source(None);
    step(2, 6);
    assert_eq!(main.snapshot().tick, 6);
    main.dispatch(LanAction::Stop);
}

//! Whole-world local stepping vs a paired QUIC worker on loopback.
//! Each six-tick sample includes the environment, GeneVM and physics.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use vitagene_lan::{Client, LanAction, LanSnapshot};
use vitagene_scheduler::{Simulation, desktop_living_simulation, regions::RegionSource};

const TICKS: u64 = 6;

fn wait(client: &Client, ready: impl Fn(&LanSnapshot) -> bool) -> LanSnapshot {
    let start = Instant::now();
    loop {
        let view = client.snapshot();
        assert!(view.error.is_none(), "{:?}", view.error);
        if ready(&view) {
            return view;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "LAN connection timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn advance(world: &mut Simulation, host: &Client) {
    for _ in 0..TICKS {
        let mut executor = host.begin_tick().expect("paired worker");
        world.step_regions(executor.as_mut()).unwrap();
    }
    assert_eq!(host.snapshot().nodes.len(), 2, "worker disconnected");
}

fn measure(c: &mut Criterion) {
    let loopback = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let host = Client::new(loopback);
    let worker = Client::new(loopback);
    host.dispatch(LanAction::Host);
    let ready = wait(&host, |s| !s.code.is_empty());
    worker.dispatch(LanAction::Search);
    worker.dispatch(LanAction::Probe(ready.address.clone()));
    let discovered = wait(&worker, |s| !s.servers.is_empty());
    worker.dispatch(LanAction::Join {
        server: discovered.servers[0].clone(),
        code: ready.code,
    });
    wait(&host, |s| s.nodes.len() == 2);

    let build = || desktop_living_simulation().unwrap();
    let mut baseline = build();
    let mut distributed = build();
    baseline.run_ticks(TICKS).unwrap();
    advance(&mut distributed, &host);
    assert_eq!(baseline.state_hash(), distributed.state_hash());
    let mut group = c.benchmark_group("lan_regions/desktop_living");
    group
        .sample_size(20)
        .throughput(Throughput::Elements(TICKS));
    group.bench_function("local", |b| {
        b.iter_batched_ref(
            build,
            |world| world.run_ticks(TICKS).unwrap(),
            BatchSize::PerIteration,
        )
    });
    group.bench_function("quic_two_regions", |b| {
        b.iter_batched_ref(
            build,
            |world| advance(world, &host),
            BatchSize::PerIteration,
        )
    });
    group.finish();
    host.dispatch(LanAction::Stop);
    worker.dispatch(LanAction::Stop);
}

criterion_group!(benches, measure);
criterion_main!(benches);

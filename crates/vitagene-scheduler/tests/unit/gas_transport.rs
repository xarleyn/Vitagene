//! ADR-0034. Check the actual chemistry and observer on both sides of
//! a chunk boundary and of the torus. All inputs are exact raw amounts.
use super::*;
use vitagene_core::Fx;
use vitagene_protocol::sim::{SimCommandV1, SimRequestV1, SimStatus, StepCommandV1};
use vitagene_world::{FieldChannel as Channel, WorldConfig};

const IDLE: &str = "GENE Idle\n    HALT\nEND\n";

fn config() -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(17, 11, Fx::ONE).with_chunk_size(4),
        initial_cells: 0,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    cfg
}

#[test]
fn finite_gas_pulse_preserves_rounding_and_moves_only_one_edge_per_step() {
    for channel in [Channel::Oxygen, Channel::CarbonDioxide] {
        for rate in [Fx::ZERO, Fx::from_ratio(1, 16), Fx::ONE] {
            let mut cfg = config();
            cfg.chemistry = cfg.chemistry.with_diffusion_rate(channel, rate);
            let mut sim = Simulation::from_asm(cfg, IDLE).unwrap();
            sim.world.set_field(channel, 0, 3, Fx::from_raw(i32::MAX));
            let before = sim.gas_inventory().unwrap();
            let mut monitor = GasMonitor::new(&sim).unwrap();
            for _ in 0..3 {
                sim.step().unwrap();
                monitor.observe(&sim);
            }
            let sample = |x, y| sim.world().get_field(channel, x, y).raw();
            let flux =
                (i64::from(i32::MAX) * i64::from(rate.raw()) / (4 * i64::from(Fx::ONE_RAW))) as i32;
            assert_eq!(sample(0, 3), i32::MAX - 4 * flux);
            for (x, y) in [(0, 2), (0, 4), (1, 3), (16, 3)] {
                assert_eq!(sample(x, y), flux);
            }
            assert_eq!(sample(15, 3), 0);
            let report = monitor.report(&sim);
            let edge = report.region(16, 3).unwrap();
            let influx = if channel == Channel::Oxygen {
                edge.oxygen_inflow_raw
            } else {
                edge.carbon_dioxide_inflow_raw
            };
            assert_eq!(influx, i64::from(flux));
            assert!(report.region(17, 3).is_none());
            assert_eq!(report.total.oxygen_inflow_raw, 0);
            assert_eq!(report.total.carbon_dioxide_inflow_raw, 0);
            for _ in 0..60 {
                sim.step().unwrap();
                assert_eq!(sim.gas_inventory().unwrap(), before);
                assert!(
                    sim.world()
                        .fields()
                        .current(channel)
                        .iter()
                        .all(|v| *v >= Fx::ZERO)
                );
            }
        }
    }
}

#[test]
fn gas_patterns_and_decay_are_checked_before_genesis_and_on_wire() {
    let pattern = ToxinPatchPattern {
        seed: 231,
        count: 2,
        radius: 3,
        inside_raw: 0,
        outside_raw: Fx::ONE_RAW,
    };
    let mut cfg = config();
    cfg.abiotic.oxygen_patches = Some(pattern);
    cfg.abiotic.carbon_dioxide_patches = Some(ToxinPatchPattern {
        seed: 123,
        ..pattern
    });
    for bad in [
        ToxinPatchPattern {
            count: 0,
            ..pattern
        },
        ToxinPatchPattern {
            count: MAX_GAS_PATCHES + 1,
            ..pattern
        },
        ToxinPatchPattern {
            radius: u32::MAX,
            ..pattern
        },
        ToxinPatchPattern {
            inside_raw: -1,
            ..pattern
        },
    ] {
        let mut invalid = cfg.clone();
        invalid.abiotic.oxygen_patches = Some(bad);
        assert!(invalid.validate().is_err());
    }
    for channel in [Channel::Oxygen, Channel::CarbonDioxide] {
        let mut bad = cfg.clone();
        bad.chemistry = bad.chemistry.with_decay_rate(channel, Fx::ONE);
        assert!(bad.validate().is_err());
        bad.chemistry = cfg
            .chemistry
            .with_diffusion_rate(channel, Fx::from_raw(Fx::ONE_RAW + 1));
        assert!(bad.validate().is_err());
    }
    let sim = Simulation::from_asm(cfg.clone(), IDLE).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let bytes = snapshot.world_config.encode_payload().unwrap();
    let decoded = vitagene_protocol::snapshot_v2::WorldConfigV2::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, snapshot.world_config);
    assert!(
        vitagene_protocol::snapshot_v2::WorldConfigV2::decode_payload(&bytes[..bytes.len() - 1])
            .is_err()
    );
    let mut missing = snapshot.clone();
    missing.world_config.gas_cycle = None;
    assert!(missing.world_config.encode_payload().is_err());
    assert!(Simulation::from_snapshot_v2(&missing).is_err());
    for rules in [Ruleset::Legacy, Ruleset::Ecology, Ruleset::EcologyV3] {
        let mut bad = cfg.clone();
        bad.set_ruleset_profile(rules);
        assert!(bad.validate().is_err());
        let mut mixed = snapshot.world_config.clone();
        mixed.ruleset_version = rules as u32;
        assert!(mixed.encode_payload().is_err());
    }
    let mut negative = snapshot.clone();
    negative.fields.channels[Channel::Oxygen.index()].next_raw[0] = -1;
    assert!(Simulation::from_snapshot_v2(&negative).is_err());
    let mut changed = cfg.clone();
    changed.abiotic.oxygen_patches.as_mut().unwrap().seed += 1;
    let other = Simulation::from_asm(changed, IDLE).unwrap();
    assert_ne!(other.genesis_digest(), sim.genesis_digest());
    assert_ne!(
        other.state_root_v2(HOST_WORLD_ID).unwrap().root(),
        sim.state_root_v2(HOST_WORLD_ID).unwrap().root()
    );
}

#[test]
fn finite_gas_exchange_is_identical_across_worker_counts() {
    let mut cfg = config();
    cfg.initial_cells = 16;
    cfg.abiotic.oxygen_patches = Some(ToxinPatchPattern {
        seed: 42,
        count: 2,
        radius: 3,
        inside_raw: 0,
        outside_raw: Fx::ONE_RAW * 2,
    });
    cfg.abiotic.carbon_dioxide_uniform_raw = 3 * Fx::ONE_RAW;
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Channel::Oxygen, Fx::from_ratio(1, 16))
        .with_diffusion_rate(Channel::CarbonDioxide, Fx::ONE);
    let run = |workers| {
        let mut sim = Simulation::from_asm(cfg.clone(), G0_PHOTOTROPH_ASM).unwrap();
        sim.set_execution_runtime(ExecutionRuntime::new(workers, 1).unwrap())
            .unwrap();
        let mut monitor = GasMonitor::new(&sim).unwrap();
        let initial = sim.gas_inventory().unwrap().closed_sums();
        for _ in 0..60 {
            sim.step().unwrap();
            monitor.observe(&sim);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
        }
        (sim.state_hash(), monitor.report(&sim))
    };
    let sequential = run(1);
    assert_eq!(sequential, run(2));
    assert_eq!(sequential, run(4));
}

#[test]
fn uniform_gases_do_not_drift_and_host_delivers_the_same_interval_as_headless() {
    let mut cfg = config();
    cfg.abiotic.oxygen_uniform_raw = 3 * Fx::ONE_RAW;
    cfg.abiotic.carbon_dioxide_uniform_raw = 7 * Fx::ONE_RAW;
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Channel::Oxygen, Fx::ONE)
        .with_diffusion_rate(Channel::CarbonDioxide, Fx::ONE);
    let mut no_cells = Simulation::from_asm(cfg.clone(), IDLE).unwrap();
    no_cells.run_ticks(60).unwrap();
    for (channel, level) in [(Channel::Oxygen, 3), (Channel::CarbonDioxide, 7)] {
        assert!(
            no_cells
                .world()
                .fields()
                .current(channel)
                .iter()
                .all(|v| v.raw() == level * Fx::ONE_RAW)
        );
    }
    cfg.initial_cells = 1;
    let host =
        SimHost::spawn(Simulation::from_asm(cfg.clone(), G0_PHOTOTROPH_ASM).unwrap()).unwrap();
    let mut sim = Simulation::from_asm(cfg, G0_PHOTOTROPH_ASM).unwrap();
    let mut monitor = GasMonitor::new(&sim).unwrap();
    let initial = sim.gas_inventory().unwrap().closed_sums();
    let mut revision = 0;
    for (id, count) in [(1, 59), (2, 1), (3, 7)] {
        let reply = host
            .request(SimRequestV1::command(
                id,
                1,
                host.world_id(),
                host.branch_id(),
                host.world_epoch(),
                revision,
                SimCommandV1::Step(StepCommandV1 { count }),
            ))
            .unwrap();
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        revision = reply.revision;
        for _ in 0..count {
            sim.step().unwrap();
            monitor.observe(&sim);
        }
        let hash = sim.state_hash();
        let expected = monitor.report(&sim);
        assert_eq!(sim.state_hash(), hash);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
        let (frame, _, gas) = host.take_latest_frame_with_gas();
        assert!(frame.is_some());
        assert_eq!(gas.as_ref(), Some(&expected));
        assert_eq!(expected.end_tick, sim.tick().get());
        assert_eq!(
            expected.start_tick,
            if expected.end_tick > 60 { 60 } else { 0 }
        );
        assert_eq!(expected.total.oxygen_inflow_raw, 0);
        assert_eq!(expected.total.carbon_dioxide_inflow_raw, 0);
        assert_eq!(
            expected.total.produced_raw,
            expected.regions.iter().map(|r| r.produced_raw).sum::<i64>()
        );
        assert!(host.take_latest_frame_with_gas().2.is_none());
    }
}

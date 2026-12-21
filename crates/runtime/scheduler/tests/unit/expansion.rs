use super::*;
use crate::{HOST_WORLD_ID, Ruleset};
use vitagene_cell::units::{POTENTIAL_X_U_PER_Q, U_RAW};
use vitagene_physics::Bond;
use vitagene_protocol::{
    WorldSnapshotV2,
    sim_v2::{
        EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
        InterventionKindV1, SelectionOriginV1,
    },
    snapshot_v2::{FieldStateV2, Vec2RawV2, WorldConfigV2},
};
use vitagene_signaling::SignalingConfig;
use vitagene_world::{Boundary, WorldConfig};

const REST: &str = "GENE Rest\n HALT\nEND\n";

fn snapshot(sim: &Simulation) -> WorldSnapshotV2 {
    sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
}

fn assert_rejected(sim: &mut Simulation, side: u8, message: &str) {
    let before = snapshot(sim);
    let error = sim.expand_ring(side).unwrap_err();
    assert!(error.to_string().contains(message), "{error}");
    assert_eq!(snapshot(sim), before);
}

fn assert_center(old: &FieldStateV2, new: &FieldStateV2, dx: u32, dy: u32) {
    assert_eq!(
        (new.width, new.height),
        (old.width + 2 * dx, old.height + 2 * dy)
    );
    assert_eq!(new.channels.len(), old.channels.len());
    assert_eq!(
        old.chemistry_cumulative_sinks_raw,
        new.chemistry_cumulative_sinks_raw
    );
    for y in 0..new.height {
        for x in 0..new.width {
            let i = (y * new.width + x) as usize;
            let origin = ((dx..dx + old.width).contains(&x) && (dy..dy + old.height).contains(&y))
                .then(|| ((y - dy) * old.width + x - dx) as usize);
            assert_eq!(
                new.organic_fuel[i],
                origin.map_or(0, |j| old.organic_fuel[j])
            );
            assert_eq!(
                new.organic_detritus[i],
                origin.map_or(0, |j| old.organic_detritus[j])
            );
            assert_eq!(
                new.flow[i],
                origin.map_or(Vec2RawV2 { x_raw: 0, y_raw: 0 }, |j| old.flow[j])
            );
            for (src, dst) in old.channels.iter().zip(&new.channels) {
                assert_eq!(dst.current_raw[i], origin.map_or(0, |j| src.current_raw[j]));
                assert_eq!(dst.next_raw[i], origin.map_or(0, |j| src.next_raw[j]));
            }
        }
    }
}

fn expand_checked(sim: &mut Simulation, side: u8, dx: u32, dy: u32) {
    let mut before = snapshot(sim);
    let mut audit = sim.audit();
    let offset = sim.world.cell_size().raw();
    let (shift_x, shift_y) = (dx as i32 * offset, dy as i32 * offset);
    sim.expand_ring(side).unwrap();
    let after = snapshot(sim);
    assert_eq!(sim.config.territory_side, side + 2);
    assert_eq!(after.world_config.territory_side, side + 2);
    assert!(sim.replay.record_at(0).is_none());
    assert_center(&before.fields, &after.fields, dx, dy);
    for cell in &mut before.cells.cells {
        cell.position_x_raw += shift_x;
        cell.position_y_raw += shift_y;
        let expected = Vec2::new(
            Fx::from_raw(cell.position_x_raw),
            Fx::from_raw(cell.position_y_raw),
        );
        assert_eq!(sim.world.cell_position(CellId(cell.id)), Some(expected));
    }
    for body in &mut before.physics.bodies {
        body.pos_x_raw += shift_x;
        body.pos_y_raw += shift_y;
    }
    if let Some(bounds) = &mut audit.bounds {
        bounds.min_x_raw += shift_x;
        bounds.min_y_raw += shift_y;
        bounds.max_x_raw += shift_x;
        bounds.max_y_raw += shift_y;
    }
    assert!(audit.balanced);
    assert_eq!(sim.audit(), audit);
    // Apart from the new geometry, fields and journal, require byte-for-byte
    // equivalent state, including all ID allocators and hidden time counters.
    before.world_config = after.world_config.clone();
    before.fields = after.fields.clone();
    before.replay = after.replay.clone();
    before.scheduler.sim_state_hash = after.scheduler.sim_state_hash;
    assert_eq!(before, after);

    let mut decoded = after.clone();
    decoded.world_config =
        WorldConfigV2::decode_payload(&after.world_config.encode_payload().unwrap()).unwrap();
    decoded.fields = FieldStateV2::decode_payload(&after.fields.encode_payload().unwrap()).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&decoded).unwrap();
    assert_eq!(snapshot(&restored), after);
    for _ in 0..6 {
        sim.step().unwrap();
        restored.step().unwrap();
        assert!(sim.audit().balanced);
        assert_eq!(sim.state_hash(), restored.state_hash());
    }
    assert_eq!(snapshot(&restored), snapshot(sim));
    *sim = restored;
}

#[test]
fn all_rings_preserve_buffers_and_resume_from_complete_snapshot() {
    const WIDTH: u32 = 13;
    const HEIGHT: u32 = 9;
    let cfg = SimConfig {
        world: WorldConfig::new(WIDTH, HEIGHT, Fx::from_ratio(5, 2)).with_chunk_size(4),
        initial_cells: 2,
        signaling: SignalingConfig::new(3),
        initial_fuel_raw_per_cell: Q_RAW,
        initial_detritus_raw_per_cell: 2 * Q_RAW,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(cfg, REST).unwrap();
    sim.run_ticks(5).unwrap();
    // The bottom corner chunk contains exactly one field site. Its explicit
    // external input must survive when the old journal is left behind.
    sim.apply_intervention(&InterventionKindV1::EditEnvironment(
        EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::ApplyMatterPulse {
                field_id: FieldChannel::Toxins.index() as u16 + 1,
                layer: 0,
                chunk_x: 3,
                chunk_y: 2,
                delta_q16_16: Q_RAW,
            }],
            declared_external_delta: ExternalConservationDeltaV1::new(
                Q_RAW,
                POTENTIAL_X_U_PER_Q * U_RAW,
            ),
            audit_label: "expansion".to_owned(),
            selection_origin: SelectionOriginV1::UserDirected,
        },
    ))
    .unwrap();
    assert!(sim.replay.record_at(1).is_some());
    sim.organic_fuel[0] += 1;
    sim.organic_fuel[1] -= 1;
    sim.organic_detritus[2] += 1;
    sim.organic_detritus[3] -= 1;
    sim.world.set_flow(0, HEIGHT - 1, Vec2::from_ints(-1, 2));
    for (i, channel) in FieldChannel::ALL.into_iter().enumerate() {
        sim.world
            .set_field_next(channel, i as u32, 0, Fx::from_raw(100 + i as i32));
    }
    for species in 0..3 {
        sim.world
            .set_signal_field(species, WIDTH - 1, 0, Fx::from_raw(10 + i32::from(species)));
        sim.world.set_signal_field_next(
            species,
            0,
            HEIGHT - 1,
            Fx::from_raw(20 + i32::from(species)),
        );
    }
    let mut sim = Simulation::from_snapshot_v2(&snapshot(&sim)).unwrap();
    for side in [1, 3, 5] {
        assert_rejected(&mut sim, side + 2, "изменился");
        expand_checked(&mut sim, side, WIDTH, HEIGHT);
        assert_eq!(sim.audit().external_matter_input_raw, Q_RAW);
    }
    assert_rejected(&mut sim, 7, "7×7");
}

fn bonded_pair(boundary: Boundary, x: i32) -> Simulation {
    let cfg = SimConfig {
        world: WorldConfig::new(16, 8, Fx::ONE).with_boundary(boundary),
        initial_cells: 2,
        ..SimConfig::default()
    };
    let mut sim = Simulation::new_with_founders_at(
        cfg,
        &[assemble(REST).unwrap()],
        Some(&[Vec2::from_ints(1, 2), Vec2::from_ints(x, 2)]),
    )
    .unwrap();
    let (a, b) = (CellId(1), CellId(2));
    let id = sim.bonds.allocate_bond_id();
    sim.bonds
        .insert(Bond {
            bond_id: id,
            cell_a: a,
            cell_b: b,
            slot_a: 0,
            slot_b: 0,
            rest_length: Fx::from_int(2),
            stiffness: Fx::ONE,
            damping: Fx::ZERO,
            strain_ticks: 0,
        })
        .unwrap();
    for cell in [a, b] {
        assert!(sim.cells.get_mut(cell).unwrap().attach_bond(0, id));
    }
    sim.components.add_bond(a, b, sim.tick);
    sim.ensure_transmission_junction(id);
    sim
}

#[test]
fn toroidal_seam_bonds_block_expansion_without_breaking_any_bonds() {
    for x in [9, 15] {
        let mut sim = bonded_pair(Boundary::Toroidal, x);
        assert_rejected(&mut sim, 1, "границу тора");
    }
    expand_checked(&mut bonded_pair(Boundary::Toroidal, 3), 1, 16, 8);
    // A center exactly on the closed wall must not be rounded or wrapped.
    let mut sim = bonded_pair(Boundary::Walled, 16);
    expand_checked(&mut sim, 1, 16, 8);
    assert_eq!(sim.world.boundary(), Boundary::Walled);
}

#[test]
fn fixed_reefs_cannot_silently_change_inside_the_old_map() {
    let mut cfg = SimConfig {
        initial_cells: 0,
        world: WorldConfig::new(96, 96, Fx::ONE),
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV10);
    let mut sim = Simulation::from_asm(cfg, REST).unwrap();
    assert_rejected(&mut sim, 1, "рифы");
}

#[test]
fn territory_extension_is_optional_and_rejects_noncanonical_geometry() {
    let sim = Simulation::from_asm(SimConfig::default(), REST).unwrap();
    let mut config = snapshot(&sim).world_config;
    let legacy = config.encode_payload().unwrap();
    assert_eq!(
        WorldConfigV2::decode_payload(&legacy)
            .unwrap()
            .territory_side,
        1
    );
    config.territory_side = 3;
    config.geometry.width_cells *= 3;
    config.geometry.height_cells *= 3;
    let grid = config.encode_payload().unwrap();
    assert_eq!(grid.len(), legacy.len() + 2);
    config.territory_side = 1;
    let plain = config.encode_payload().unwrap();
    let marker = plain
        .iter()
        .zip(&grid)
        .position(|(a, b)| a != b)
        .unwrap_or(plain.len());
    assert_eq!(&grid[marker..marker + 2], &[13, 3]);
    assert!(WorldConfigV2::decode_payload(&grid[..marker + 1]).is_err());
    for bad_side in [0, 1, 2, 4, 9] {
        let mut bad = grid.clone();
        bad[marker + 1] = bad_side;
        assert!(WorldConfigV2::decode_payload(&bad).is_err());
    }
    config.territory_side = 3;
    config.geometry.height_cells += 1;
    assert!(config.encode_payload().is_err());
}

#[test]
fn limits_are_checked_before_allocating_the_larger_world() {
    let mut cfg = SimConfig {
        world: WorldConfig::new(1280, 1280, Fx::ONE),
        territory_side: 5,
        ..SimConfig::default()
    };
    assert!(Expansion::plan(&cfg, 5).is_ok());
    cfg.signaling = SignalingConfig::new(2);
    assert!(matches!(Expansion::plan(&cfg, 5), Err(SimError::Snapshot(s)) if s.contains("байт")));
    cfg.world.width_cells += 5;
    assert!(matches!(Expansion::plan(&cfg, 5), Err(SimError::Snapshot(s)) if s.contains("узлов")));
    cfg.territory_side = 1;
    cfg.world = WorldConfig::new(16, 8, Fx::from_int(1024));
    assert!(
        matches!(Expansion::plan(&cfg, 1), Err(SimError::Snapshot(s)) if s.contains("пределы мира"))
    );
    cfg.world = WorldConfig::new(128, 128, Fx::ONE).with_spatial_cell_size(Fx::from_ratio(1, 8));
    assert!(
        matches!(Expansion::plan(&cfg, 1), Err(SimError::Snapshot(s)) if s.contains("пространственной сетке"))
    );
}

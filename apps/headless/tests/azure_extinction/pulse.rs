//! One-time, explicitly accounted extraction from a detached replay only.
use std::collections::BTreeMap;
use vitagene_cell::units::{POTENTIAL_X_U_PER_Q, Q_RAW, U_RAW};
use vitagene_genome::Opcode;
use vitagene_protocol::sim_v2::{
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
    InterventionKindV1, SelectionOriginV1,
};
use vitagene_replay::{ExternalInputKind, InputRecord, Phase};
use vitagene_scheduler::{HOST_WORLD_ID, Simulation, apply_replay_input};
use vitagene_world::FieldChannel::Toxins;

pub(super) const FORK: u64 = 80_010;
use super::{EXTINCTION, PAUSE, X};

// Each operation covers a full chunk. The world validates that no tile goes
// negative. No nutrients, free energy or new cells are added.
fn remove(sim: &mut Simulation, quanta_per_tile: i64) {
    let world = sim.world();
    let water = world.field_total_raw(Toxins);
    let dx = world.width_cells();
    let dy = world.height_cells();
    let side = world.chunk_size();
    assert!(dx.is_multiple_of(side) && dy.is_multiple_of(side));
    let mut operations = Vec::new();
    for y in 0..dy / side {
        for x in 0..dx / side {
            operations.push(EnvironmentOperationV1::ApplyMatterPulse {
                field_id: Toxins.index() as u16 + 1,
                layer: 0,
                chunk_x: x as i32,
                chunk_y: y as i32,
                delta_q16_16: -quanta_per_tile * Q_RAW,
            });
        }
    }
    let delta = -quanta_per_tile * i64::from(dx) * i64::from(dy);
    let matter = delta * Q_RAW;
    let energy = delta * POTENTIAL_X_U_PER_Q * U_RAW;
    let change = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations,
        declared_external_delta: ExternalConservationDeltaV1::new(matter, energy),
        audit_label: "VIT-226".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    // Same VGV2INT1 record as the environment intervention tests.
    let mut payload = b"VGV2INT1".to_vec();
    payload.extend_from_slice(&matter.to_le_bytes());
    payload.extend_from_slice(&energy.to_le_bytes());
    payload.extend_from_slice(&change.encode().unwrap());
    let record = InputRecord::new(
        sim.replay_log().next_seq(),
        sim.tick(),
        Phase::COMMIT_BARRIER,
        ExternalInputKind::EnvironmentEdit,
        payload,
    );
    let before = sim.audit();
    apply_replay_input(sim, &record).unwrap();
    let after = sim.audit();
    assert!(after.balanced);
    assert_eq!(sim.world().field_total_raw(Toxins), water + matter);
    assert_eq!(
        after.external_matter_input_raw - before.external_matter_input_raw,
        matter
    );
    assert_eq!(
        after.external_energy_input_raw - before.external_energy_input_raw,
        energy
    );
}

pub(super) fn compare(reference: &Simulation) {
    assert_eq!(reference.tick().get(), FORK);
    assert_eq!(reference.cells().len(), 224);
    let snapshot = reference.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let period = reference.config().light_cycle.unwrap().period_ticks;
    for (q, expected_live, expected_end) in [
        (0, 0, Some(EXTINCTION)),
        (1, 27, Some(83_777)),
        (2, 141, None),
    ] {
        let mut sim = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(sim.state_hash(), reference.state_hash());
        if q > 0 {
            remove(&mut sim, q);
        }
        let mut alive = None;
        let mut empty = None;
        let mut births = BTreeMap::new();
        let mut last_birth = None;
        let mut last_synthesis = None;
        let mut total = sim.audit().matter_by_resource[X];
        for tick in FORK..=PAUSE {
            if tick > FORK {
                sim.step().unwrap();
                for b in &sim.tick_capture().divisions {
                    births.insert(b.child_cell_id, *b);
                    last_birth = Some(tick);
                }
                // There is no conversion left, so total X can only increase.
                let stock = sim.world().field_total_raw(Toxins)
                    + sim.cells().iter().map(|c| i64::from(c.x_raw)).sum::<i64>();
                assert!(stock >= total);
                if stock > total {
                    last_synthesis = Some(tick);
                    total = stock;
                }
            }
            if tick == EXTINCTION {
                alive = Some(sim.cells().len());
            }
            if sim.cells().is_empty() {
                empty = Some(tick);
            }
            if tick == FORK
                || tick.is_multiple_of(period)
                || tick == EXTINCTION
                || empty.is_some()
                || tick == PAUSE
            {
                assert!(sim.audit().balanced);
                assert_eq!(sim.audit().matter_by_resource[X], total);
                println!(
                    "pulse q={q} tick={tick} live={} water_raw={}",
                    sim.cells().len(),
                    sim.world().field_total_raw(Toxins)
                );
            }
            if empty.is_some() {
                break;
            }
        }
        println!(
            "pulse q={q} alive={alive:?} empty={empty:?} last_birth={last_birth:?} last_synthesis={last_synthesis:?} hash={}",
            sim.state_hash_hex()
        );
        assert_eq!(alive, Some(expected_live));
        assert_eq!(empty, expected_end);
        if empty.is_some() {
            continue;
        }
        assert_eq!(sim.cells().len(), 1);
        assert_eq!(last_birth, Some(129_958));
        assert_eq!(last_synthesis, Some(91_368));
        // The surviving lineage lost the instruction before other lineages
        // stopped making X. Follow each birth, not just distinct genomes.
        let makes_x = |id| {
            sim.genomes()
                .get(id)
                .unwrap()
                .genes
                .iter()
                .flat_map(|g| &g.instructions)
                .any(|op| op.opcode() == Some(Opcode::Synthesize) && usize::from(op.ra()) == X)
        };
        let survivor = sim.cells().iter().next().unwrap();
        assert!(!makes_x(survivor.genome));
        assert_eq!(survivor.birth_depth, 417);
        let mut id = survivor.id.raw();
        let mut loss = None;
        while let Some(b) = births.get(&id) {
            assert!(!makes_x(b.child_genome_id));
            if makes_x(b.parent_genome_id) {
                loss = Some((b.tick, b.child_cell_id));
                break;
            }
            id = b.parent_cell_id;
        }
        assert_eq!(loss, Some((83_498, 21_193)));
    }
}

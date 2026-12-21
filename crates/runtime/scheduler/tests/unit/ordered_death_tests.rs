use super::*;
use vitagene_physics::Bond;

const COUNT: u32 = 14;

/// Two interleaved chains with distinct genomes share both spatial buckets.
fn chains() -> Simulation {
    let config = SimConfig {
        initial_cells: COUNT,
        transmission: vitagene_signaling::TransmissionConfig::default().with_enabled(true),
        ..SimConfig::default()
    };
    let founders = [
        assemble("GENE Alpha\n    HALT\nEND\n").unwrap(),
        assemble("GENE Beta\n    HALT\nEND\n").unwrap(),
    ];
    let positions = [Vec2::from_ints(2, 2); COUNT as usize];
    let mut sim = Simulation::new_with_founders_at(config, &founders, Some(&positions)).unwrap();
    for raw in 1..=u64::from(COUNT) - 2 {
        let a = CellId(raw);
        let b = CellId(raw + 2);
        let id = sim.bonds.allocate_bond_id();
        let slot_a = sim.bonds.find_free_slot(a, 2).unwrap();
        let slot_b = sim.bonds.find_free_slot(b, 2).unwrap();
        sim.bonds
            .insert(Bond {
                bond_id: id,
                cell_a: a,
                cell_b: b,
                slot_a,
                slot_b,
                rest_length: Fx::ONE,
                stiffness: Fx::ONE,
                damping: Fx::ZERO,
                strain_ticks: 0,
            })
            .unwrap();
        assert!(
            sim.cells
                .get_mut(a)
                .unwrap()
                .attach_bond(slot_a as usize, id)
        );
        assert!(
            sim.cells
                .get_mut(b)
                .unwrap()
                .attach_bond(slot_b as usize, id)
        );
        sim.components.add_bond(a, b, sim.tick);
        sim.ensure_transmission_junction(id);
    }
    // Cover reservations owned by survivors but targeting a removed cell.
    for (a, b) in [(1, 8), (2, 9), (7, 14), (10, 13)] {
        let source = CellId(a);
        let target = CellId(b);
        sim.pending_attach
            .insert(source, AttachRequest::new(source, target, sim.tick));
        let key = ReservationKey::Attachment { source, target };
        sim.reserve_action(source, 0, &[ReservationRequest::new(key, 1)])
            .unwrap();
    }
    sim.set_career_retention(4).unwrap();
    sim
}

fn assert_same(actual: &Simulation, reference: &Simulation) {
    assert_eq!(actual.world, reference.world);
    assert_eq!(actual.cells.snapshot(), reference.cells.snapshot());
    assert_eq!(actual.bodies, reference.bodies);
    assert_eq!(actual.bonds, reference.bonds);
    assert_eq!(
        actual.transmission_junctions,
        reference.transmission_junctions
    );
    assert_eq!(actual.components, reference.components);
    assert_eq!(actual.lineage, reference.lineage);
    assert_eq!(actual.pending_attach, reference.pending_attach);
    assert_eq!(actual.reservations, reference.reservations);
    assert_eq!(actual.career_snapshot(), reference.career_snapshot());
    assert_eq!(actual.tick_capture, reference.tick_capture);
    assert_eq!(actual.counters, reference.counters);
    assert_eq!(actual.audit(), reference.audit());
    assert!(actual.audit().balanced);
    assert_eq!(actual.state_hash(), reference.state_hash());
}

#[test]
fn ordered_deaths_keep_full_state_after_each_prefix_including_extinction() {
    let order = [7, 8, 3, 4, 11, 12, 1, 13, 9, 5, 6, 14, 2, 10].map(CellId);
    for n in 0..=order.len() {
        let mut reference = chains();
        let mut actual = chains();
        let mut batch = DeathBatch::default();
        for &id in &order[..n] {
            let cause = DeathCause::Environmental;
            let outcome = reference.kill_cell(id, cause).unwrap();
            assert_eq!(
                actual.kill_cell_in_batch(id, cause, &mut batch).unwrap(),
                outcome
            );
        }
        actual.finish_death_indexes(batch).unwrap();
        assert_same(&actual, &reference);
    }
}

#[test]
fn ordered_deaths_flush_only_successful_prefix_when_toxin_return_fails() {
    let mut actual = chains();
    let mut reference = chains();
    let accepted = 5;
    for sim in [&mut actual, &mut reference] {
        let (x, y, _) = field_cell_coords(&sim.world, Vec2::from_ints(2, 2));
        sim.world.set_field(
            FieldChannel::Toxins,
            x,
            y,
            Fx::from_raw(i32::MAX - accepted),
        );
        for cell in sim.cells.iter_mut() {
            cell.x_raw = 1;
            cell.energy_raw = 0;
        }
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        let baseline = sim.audit();
        sim.initial_matter_raw = baseline.matter_total_raw;
        sim.initial_energy_pool_raw = baseline.energy_pool_raw;
    }
    assert!(matches!(
        actual.metabolism_phase(),
        Err(SimError::Overflow("field"))
    ));
    for cell in reference.cells.iter_mut() {
        cell.advance_age(1);
        reference.careers.age(cell.id, cell.age_ticks, 0);
    }
    for raw in 1..=accepted {
        reference
            .kill_cell(CellId(raw as u64), DeathCause::MaintenanceUnpaid)
            .unwrap()
            .unwrap();
    }
    assert_same(&actual, &reference);
}

fn restored_star(next_organism_id: u64) -> Simulation {
    let config = SimConfig {
        initial_cells: 5,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, "GENE Stay\n    HALT\nEND\n").unwrap();
    let center = CellId(1);
    for (slot, leaf) in [CellId(2), CellId(3), CellId(4)].into_iter().enumerate() {
        let id = sim.bonds.allocate_bond_id();
        sim.bonds
            .insert(Bond {
                bond_id: id,
                cell_a: center,
                cell_b: leaf,
                slot_a: slot as u8,
                slot_b: 0,
                rest_length: Fx::ONE,
                stiffness: Fx::ONE,
                damping: Fx::ZERO,
                strain_ticks: 0,
            })
            .unwrap();
        assert!(sim.cells.get_mut(center).unwrap().attach_bond(slot, id));
        assert!(sim.cells.get_mut(leaf).unwrap().attach_bond(0, id));
        sim.components.try_add_bond(center, leaf, sim.tick).unwrap();
    }
    let mut graph = sim.components.snapshot();
    graph.next_organism_id = next_organism_id;
    sim.components.restore_snapshot(graph).unwrap();
    let snapshot = sim
        .to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
        .unwrap();
    let bytes = snapshot.organisms.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::snapshot_v2::OrganismStateV2::decode_payload(&bytes).unwrap(),
        snapshot.organisms
    );
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    assert_eq!(restored.components.next_organism_id_raw(), next_organism_id);
    assert_eq!(restored.components.component_of(center).unwrap().raw(), 1);
    restored
}

#[test]
fn organism_id_exhaustion_after_v2_restore_cannot_overwrite_a_fragment() {
    let ids = [CellId(1), CellId(5)];
    for next in [u64::MAX, u64::MAX - 1] {
        let mut sim = restored_star(next);
        let before = sim
            .to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
            .unwrap();
        assert_eq!(
            sim.components.try_remove_cells_in_order(&ids, sim.tick),
            Err(MorphogenesisError::OrganismIdExhausted),
        );
        assert!(matches!(
            sim.kill_cell(CellId(1), DeathCause::Environmental),
            Err(SimError::Morphogenesis(
                MorphogenesisError::OrganismIdExhausted
            ))
        ));
        let detach =
            ActionEnvelope::new(sim.tick, CellId(1), 0, ActionIntent::Detach { target: 0 });
        assert!(matches!(
            sim.resolve_action_envelopes(&[detach]),
            Err(SimError::Morphogenesis(
                MorphogenesisError::OrganismIdExhausted
            ))
        ));
        // A preflight failure must not replay the previous tick's debugger events.
        sim.tick_capture.dead_cells.insert(99);
        assert!(matches!(
            sim.step(),
            Err(SimError::Morphogenesis(
                MorphogenesisError::OrganismIdExhausted
            ))
        ));
        assert_eq!(sim.tick_capture, TickCapture::default());
        assert_eq!(
            sim.to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
                .unwrap(),
            before
        );
    }

    let mut sim = restored_star(u64::MAX - 2);
    for id in ids {
        sim.kill_cell(id, DeathCause::Environmental)
            .unwrap()
            .unwrap();
    }
    let owners = [2, 3, 4].map(|id| sim.components.component_of(CellId(id)).unwrap().raw());
    assert_eq!(owners, [1, u64::MAX - 2, u64::MAX - 1]);
    assert_eq!(sim.components.component_count(), 3);
    assert_eq!(sim.components.next_organism_id_raw(), u64::MAX);
    let snapshot = sim
        .to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
        .unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    assert_eq!(sim.components, restored.components);
}

#[test]
fn organism_id_exhaustion_precedes_founder_and_intervention_mutations() {
    use vitagene_protocol::dto::GenomeV1;
    use vitagene_protocol::sim_v2::{
        InjectGenomeProposalV1, InterventionKindV1, SelectionOriginV1, SpawnPlacementV1,
    };
    let mut sim = restored_star(u64::MAX);
    let before = sim
        .to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
        .unwrap();
    let genome = sim.cells.get(CellId(1)).unwrap().genome;
    assert!(matches!(
        sim.spawn_cell_at(genome, Vec2::from_ints(4, 4)),
        Err(SimError::Morphogenesis(
            MorphogenesisError::OrganismIdExhausted
        ))
    ));
    let kind = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: GenomeV1::new(
            u32::from(vitagene_genome::ISA_VERSION),
            sim.genomes.get_bytes(genome).unwrap().to_vec(),
        ),
        placement: SpawnPlacementV1 {
            x_q16_16: 5 * 65_536,
            y_q16_16: 6 * 65_536,
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65_536,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    assert!(matches!(
        sim.validate_intervention(&kind),
        Err(crate::intervention::InterventionError::Overflow(
            "organism id"
        ))
    ));
    assert!(matches!(
        sim.apply_intervention(&kind),
        Err(crate::intervention::InterventionError::Overflow(
            "organism id"
        ))
    ));
    assert_eq!(
        sim.to_snapshot_v2_complete(crate::host::HOST_WORLD_ID)
            .unwrap(),
        before
    );
}

#[test]
fn organism_id_exhaustion_still_allows_ticks_without_splits_or_births() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 1,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, "GENE Stay\n    HALT\nEND\n").unwrap();
    let mut graph = sim.components.snapshot();
    graph.next_organism_id = u64::MAX;
    sim.components.restore_snapshot(graph).unwrap();
    sim.run_ticks(6).unwrap();
    assert_eq!(sim.cells.len(), 1);
    assert_eq!(sim.components.next_organism_id_raw(), u64::MAX);
}

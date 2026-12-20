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
        actual.finish_death_indexes(batch);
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

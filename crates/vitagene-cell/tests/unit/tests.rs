//! Cell lifecycle, replication, division, death, and store tests.

use vitagene_core::{BondId, CellId, GenomeId, Tick, Vec2};

use crate::{
    Cell, CellConfig, CellError, CellStore, DeathCause, LifecycleState, MaintenanceOutcome,
    ReplicationAdvance, units,
};

fn raw_u(u: i64) -> i32 {
    units::u_to_raw(u) as i32
}

fn raw_q(q: i64) -> i32 {
    units::q_to_raw(q) as i32
}

fn founder(store: &mut CellStore, genome: u64) -> CellId {
    let config = CellConfig::default();
    store
        .spawn(
            GenomeId::new(genome),
            Vec2::from_ints(3, 4),
            Tick::ZERO,
            &config,
        )
        .expect("spawn")
}

#[test]
fn store_allocator_is_deterministic_and_snapshot_roundtrips() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    assert!(store.is_empty());
    assert_eq!(store.peek_next_cell_id().unwrap(), CellId::new(1));
    let a = founder(&mut store, 10);
    let b = founder(&mut store, 20);
    assert_eq!(a, CellId::new(1));
    assert_eq!(b, CellId::new(2));
    assert_eq!(store.ids().collect::<Vec<_>>(), vec![a, b]);
    assert_eq!(store.len(), 2);

    let cell = store.get(a).unwrap();
    assert_eq!(cell.energy_raw, raw_u(512));
    assert_eq!(cell.b_raw, raw_q(8));
    assert_eq!(cell.m_raw, raw_q(4));
    assert_eq!(cell.f_raw, 0);
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, 65_536);
    assert!(cell.is_alive());

    // Duplicate insertion is rejected without changing the store.
    let duplicate = Cell::new(a, GenomeId::new(99), Vec2::ZERO, Tick::ZERO, 0, &config);
    assert_eq!(store.insert(duplicate), Err(CellError::DuplicateCellId(a)));
    assert_eq!(store.len(), 2);

    let snapshot = store.snapshot();
    assert_eq!(snapshot.next_cell_id, 3);
    assert_eq!(snapshot.cells.len(), 2);
    assert!(snapshot.cells.windows(2).all(|w| w[0].id < w[1].id));

    let mut restored = CellStore::restore(snapshot.clone()).unwrap();
    assert_eq!(restored, store);
    assert_eq!(restored.snapshot(), snapshot);
    assert_eq!(restored.allocate_id().unwrap(), CellId::new(3));
    assert_eq!(restored.next_cell_id_raw(), 4);

    // Invalid snapshots are rejected.
    let bad = crate::CellStoreSnapshot {
        next_cell_id: 2,
        cells: snapshot.cells.clone(),
    };
    assert_eq!(
        CellStore::restore(bad),
        Err(CellError::InvalidNextCellId { next: 2, max: 2 })
    );
    let mut reversed = snapshot.cells.clone();
    reversed.reverse();
    let bad_order = crate::CellStoreSnapshot {
        next_cell_id: 3,
        cells: reversed,
    };
    assert_eq!(
        CellStore::restore(bad_order),
        Err(CellError::DuplicateCellId(CellId::new(1)))
    );
}

#[test]
fn replication_state_machine_and_division() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 7);
    let parent = store.get_mut(id).unwrap();
    parent.energy_raw = raw_u(1536);
    parent.b_raw = raw_q(16);
    parent.m_raw = raw_q(8);
    parent.f_raw = raw_q(10);
    parent.n_raw = 101; // odd raw to test floor/remainder split
    parent.d_raw = 11;
    parent.x_raw = 7;

    let start = store
        .start_replication(id, Tick::new(122), 64, &config)
        .unwrap();
    assert_eq!(start.copy_cost_raw, units::u_to_raw(128));
    assert_eq!(start.duration_ticks, 12);
    assert_eq!(start.reserved_b_raw, raw_q(8));
    assert_eq!(start.reserved_m_raw, raw_q(4));
    {
        let cell = store.get(id).unwrap();
        assert_eq!(cell.energy_raw, raw_u(1536) - raw_u(128));
        assert!(cell.is_replicating());
        // Reserves stay inside the pools and are counted once.
        assert_eq!(cell.b_raw, raw_q(16));
        assert_eq!(cell.m_raw, raw_q(8));
        assert_eq!(cell.free_biomass_raw(), raw_q(8));
        assert_eq!(cell.free_membrane_raw(), raw_q(4));
        assert_eq!(cell.reserved_b_raw(), raw_q(8));
        assert_eq!(cell.reserved_m_raw(), raw_q(4));
    }
    // A second start is rejected while replication is active.
    assert!(matches!(
        store.start_replication(id, Tick::new(122), 64, &config),
        Err(CellError::InvalidLifecycle(_))
    ));

    for t in 123..134 {
        let advance = store
            .advance_replication(id, Tick::new(t), &config)
            .unwrap();
        assert!(matches!(
            advance,
            ReplicationAdvance::InProgress {
                elapsed_ticks,
                duration_ticks: 12
            } if elapsed_ticks == (t - 122) as u32
        ));
    }
    let ready = store
        .advance_replication(id, Tick::new(134), &config)
        .unwrap();
    assert_eq!(
        ready,
        ReplicationAdvance::Ready {
            ready_tick: Tick::new(134),
            expires_tick: Tick::new(734),
        }
    );
    assert!(store.get(id).unwrap().is_ready_to_divide());

    // No space keeps the cell Ready and consumes no id or energy.
    let energy_before = store.get(id).unwrap().energy_raw;
    let next_before = store.peek_next_cell_id().unwrap();
    let err = store
        .divide(
            id,
            Tick::new(134),
            GenomeId::new(7),
            Vec2::from_ints(5, 4),
            |_candidate| false,
            &config,
        )
        .unwrap_err();
    assert_eq!(err, CellError::NoSpace);
    {
        let cell = store.get(id).unwrap();
        assert!(cell.is_ready_to_divide());
        assert_eq!(cell.energy_raw, energy_before);
        assert_eq!(cell.reserved_b_raw(), raw_q(8));
    }
    assert_eq!(store.peek_next_cell_id().unwrap(), next_before);
    assert_eq!(store.len(), 1);

    // Successful division splits energy/matter deterministically.
    let outcome = store
        .divide(
            id,
            Tick::new(134),
            GenomeId::new(7),
            Vec2::from_ints(5, 4),
            |_candidate| true,
            &config,
        )
        .unwrap();
    assert!(!outcome.mutated);
    assert_eq!(outcome.parent_id, id);
    let child = &outcome.child;
    assert_eq!(child.id, CellId::new(2));
    assert_eq!(outcome.child_id(), child.id);
    assert_eq!(child.genome, GenomeId::new(7));
    assert_eq!(child.position, Vec2::from_ints(5, 4));
    assert_eq!(child.velocity, Vec2::ZERO);
    assert_eq!(child.birth_tick, Tick::new(134));
    assert_eq!(child.birth_depth, 1);
    assert_eq!(child.age_ticks, 0);
    assert_eq!(child.damage_raw, 0);
    assert_eq!(child.membrane_integrity_raw, 65_536);
    assert_eq!(child.light_accumulator_raw, 0);
    assert_eq!(child.bond_count(), 0);
    assert_eq!(child.lifecycle, LifecycleState::Active);

    // Energy: parent started division with 1408u; cost 64u -> 1344u -> 672u each.
    assert_eq!(child.energy_raw, raw_u(672));
    assert_eq!(store.get(id).unwrap().energy_raw, raw_u(672));
    // B/M: exactly the reserved amounts move to the child.
    assert_eq!(child.b_raw, raw_q(8));
    assert_eq!(child.m_raw, raw_q(4));
    assert_eq!(store.get(id).unwrap().b_raw, raw_q(8));
    assert_eq!(store.get(id).unwrap().m_raw, raw_q(4));
    // Free pools: floor half to child, remainder to parent.
    assert_eq!(child.f_raw, raw_q(5));
    assert_eq!(store.get(id).unwrap().f_raw, raw_q(5));
    assert_eq!(child.n_raw, 50);
    assert_eq!(store.get(id).unwrap().n_raw, 51);
    assert_eq!(child.d_raw, 5);
    assert_eq!(store.get(id).unwrap().d_raw, 6);
    assert_eq!(child.x_raw, 3);
    assert_eq!(store.get(id).unwrap().x_raw, 4);

    let parent_after = store.get(id).unwrap();
    assert!(parent_after.is_alive());
    assert_eq!(parent_after.lifecycle, LifecycleState::Active);
    assert_eq!(parent_after.reserved_b_raw(), 0);
    assert_eq!(store.len(), 2);
    assert_eq!(store.get(child.id), Some(child));

    // Total matter and post-cost energy conservation.
    let total_matter = store.total_matter_raw();
    let expected_matter = raw_q(16) as i64 + raw_q(8) as i64 + raw_q(10) as i64 + 101 + 11 + 7;
    assert_eq!(total_matter, expected_matter);
    assert_eq!(store.total_energy_raw(), units::u_to_raw(1536 - 128 - 64));
    assert_eq!(store.ids().collect::<Vec<_>>(), vec![id, child.id]);
}

#[test]
fn division_mutation_flag_is_caller_genome_difference() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 1);
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(1536);
        cell.b_raw = raw_q(16);
        cell.m_raw = raw_q(8);
    }
    store
        .start_replication(id, Tick::new(10), 12, &config)
        .unwrap();
    // duration = 2 * ceil(12 / 12) = 2
    assert_eq!(
        store
            .advance_replication(id, Tick::new(12), &config)
            .unwrap(),
        ReplicationAdvance::Ready {
            ready_tick: Tick::new(12),
            expires_tick: Tick::new(612),
        }
    );
    let outcome = store
        .divide(
            id,
            Tick::new(12),
            GenomeId::new(2),
            Vec2::from_ints(1, 1),
            |_| true,
            &config,
        )
        .unwrap();
    assert!(outcome.mutated);
    assert_eq!(outcome.child.genome, GenomeId::new(2));
    assert_eq!(store.get(id).unwrap().genome, GenomeId::new(1));
}

#[test]
fn division_energy_split_remainder_goes_to_parent_and_child_not_damaged() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 1);
    {
        let cell = store.get_mut(id).unwrap();
        cell.b_raw = raw_q(16);
        cell.m_raw = raw_q(8);
        cell.energy_raw = raw_u(1536);
    }
    store
        .start_replication(id, Tick::new(5), 64, &config)
        .unwrap();
    store
        .advance_replication(id, Tick::new(17), &config)
        .unwrap();
    store.get_mut(id).unwrap().apply_damage(1234).unwrap();
    // Make remaining energy odd: division cost 64u + 2*256u + 5 raw.
    let division_cost = config.division_cost_raw as i64;
    let min_child = config.min_daughter_energy_raw as i64;
    let total = division_cost + 2 * min_child + 5;
    store.get_mut(id).unwrap().energy_raw = total as i32;

    let outcome = store
        .divide(
            id,
            Tick::new(17),
            GenomeId::new(1),
            Vec2::ZERO,
            |_| true,
            &config,
        )
        .unwrap();
    let remaining = total - division_cost;
    let child_e = remaining / 2;
    let parent_e = remaining - child_e;
    assert_eq!(outcome.child.energy_raw as i64, child_e);
    assert_eq!(store.get(id).unwrap().energy_raw as i64, parent_e);
    assert_eq!(parent_e - child_e, 1);
    // Damage is not inherited; parent keeps its own damage/integrity.
    assert_eq!(outcome.child.damage_raw, 0);
    assert_eq!(outcome.child.membrane_integrity_raw, 65_536);
    let parent = store.get(id).unwrap();
    assert_eq!(parent.damage_raw, 1234);
    assert_eq!(parent.membrane_integrity_raw, 65_536 - 1234);
}

#[test]
fn replication_timeout_and_cancellation_release_reserves_without_refund() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 3);
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(1536);
        cell.b_raw = raw_q(16);
        cell.m_raw = raw_q(8);
    }
    let start = store
        .start_replication(id, Tick::new(100), 64, &config)
        .unwrap();
    assert_eq!(start.duration_ticks, 12);
    let after_copy = raw_u(1536) - raw_u(128);

    // Cancel while copying: reserves released, energy not refunded.
    let cancel = store.cancel_replication(id).unwrap();
    assert_eq!(cancel.released_b_raw, raw_q(8));
    assert_eq!(cancel.released_m_raw, raw_q(4));
    assert_eq!(cancel.energy_refunded_raw, 0);
    {
        let cell = store.get(id).unwrap();
        assert_eq!(cell.lifecycle, LifecycleState::Active);
        assert_eq!(cell.energy_raw, after_copy);
        assert_eq!(cell.b_raw, raw_q(16));
        assert_eq!(cell.m_raw, raw_q(8));
    }
    assert_eq!(store.cancel_replication(id), Err(CellError::NotReplicating));

    // Restart (top up energy since the first copy cost was not refunded).
    store.get_mut(id).unwrap().energy_raw = raw_u(1536);
    let start = store
        .start_replication(id, Tick::new(100), 64, &config)
        .unwrap();
    assert_eq!(start.copy_cost_raw, units::u_to_raw(128));
    let energy_after_second_copy = raw_u(1536) - raw_u(128);
    let ready = store
        .advance_replication(id, Tick::new(112), &config)
        .unwrap();
    assert_eq!(
        ready,
        ReplicationAdvance::Ready {
            ready_tick: Tick::new(112),
            expires_tick: Tick::new(712),
        }
    );
    // One tick before expiry it is still Ready.
    assert_eq!(
        store
            .advance_replication(id, Tick::new(711), &config)
            .unwrap(),
        ReplicationAdvance::Ready {
            ready_tick: Tick::new(112),
            expires_tick: Tick::new(712),
        }
    );
    // At expiry reserves are released and the lifecycle returns to Active.
    let timed_out = store
        .advance_replication(id, Tick::new(712), &config)
        .unwrap();
    assert_eq!(
        timed_out,
        ReplicationAdvance::TimedOut {
            released_b_raw: raw_q(8),
            released_m_raw: raw_q(4),
        }
    );
    {
        let cell = store.get(id).unwrap();
        assert_eq!(cell.lifecycle, LifecycleState::Active);
        assert_eq!(cell.energy_raw, energy_after_second_copy);
        assert_eq!(cell.b_raw, raw_q(16));
        assert_eq!(cell.m_raw, raw_q(8));
    }
    // Advance on active is a no-op.
    assert_eq!(
        store
            .advance_replication(id, Tick::new(800), &config)
            .unwrap(),
        ReplicationAdvance::NotReplicating
    );

    // A Ready cell that expires before divide returns ReservationExpired and
    // releases reserves too.
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(1536);
    }
    store
        .start_replication(id, Tick::new(1000), 64, &config)
        .unwrap();
    store
        .advance_replication(id, Tick::new(1012), &config)
        .unwrap();
    let err = store
        .divide(
            id,
            Tick::new(1612),
            GenomeId::new(3),
            Vec2::ZERO,
            |_| true,
            &config,
        )
        .unwrap_err();
    assert_eq!(err, CellError::ReservationExpired);
    let cell = store.get(id).unwrap();
    assert_eq!(cell.lifecycle, LifecycleState::Active);
    assert_eq!(cell.reserved_b_raw(), 0);
    assert_eq!(cell.reserved_m_raw(), 0);
}

#[test]
fn replication_validates_thresholds_lengths_and_long_genome_cost() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 4);

    // Default founder has too few resources for replication (E512 B8 M4).
    let err = store
        .start_replication(id, Tick::ZERO, 64, &config)
        .unwrap_err();
    assert!(matches!(err, CellError::InsufficientBiomass { .. }));

    store.get_mut(id).unwrap().b_raw = raw_q(16);
    store.get_mut(id).unwrap().m_raw = raw_q(8);
    // Energy still 512u < 1536u.
    let err = store
        .start_replication(id, Tick::ZERO, 64, &config)
        .unwrap_err();
    assert_eq!(
        err,
        CellError::InsufficientEnergy {
            required_raw: units::u_to_raw(1536),
            available_raw: units::u_to_raw(512),
        }
    );
    assert_eq!(store.get(id).unwrap().lifecycle, LifecycleState::Active);

    // Length bounds.
    store.get_mut(id).unwrap().energy_raw = raw_u(1536);
    assert_eq!(
        store.start_replication(id, Tick::ZERO, 0, &config),
        Err(CellError::InvalidGenomeLength {
            instructions: 0,
            min: 1,
            max: 4096,
        })
    );
    assert_eq!(
        store.start_replication(id, Tick::ZERO, 4097, &config),
        Err(CellError::InvalidGenomeLength {
            instructions: 4097,
            min: 1,
            max: 4096,
        })
    );

    // Long genome: L=1000 requires 1640u.
    store.get_mut(id).unwrap().energy_raw = raw_u(1640) - 1;
    let err = store
        .start_replication(id, Tick::new(0), 1000, &config)
        .unwrap_err();
    assert_eq!(
        err,
        CellError::InsufficientEnergy {
            required_raw: units::u_to_raw(1640),
            available_raw: units::u_to_raw(1640) - 1,
        }
    );

    store.get_mut(id).unwrap().energy_raw = raw_u(1640);
    let start = store
        .start_replication(id, Tick::ZERO, 1000, &config)
        .unwrap();
    assert_eq!(start.copy_cost_raw, units::u_to_raw(1064));
    assert_eq!(start.duration_ticks, 168);
    assert_eq!(store.get(id).unwrap().energy_raw, raw_u(1640 - 1064));

    // Low membrane after cancel.
    store.cancel_replication(id).unwrap();
    {
        let cell = store.get_mut(id).unwrap();
        cell.m_raw = raw_q(7);
        cell.energy_raw = raw_u(1536);
    }
    assert!(matches!(
        store.start_replication(id, Tick::ZERO, 64, &config),
        Err(CellError::InsufficientMembrane { .. })
    ));
}

#[test]
fn fractional_death_preview_rounds_the_whole_cell_once() {
    let mut store = CellStore::new();
    let id = founder(&mut store, 5);
    let cell = store.get_mut(id).unwrap();
    cell.energy_raw = 0;
    cell.b_raw += 3;
    cell.m_raw += 3;
    // Two pools of 3 raw at 48u/q carry one raw of energy together.
    // Conversion into detritus has exactly the same potential.
    let expected = units::u_to_raw(12 * 48) + 1;
    let preview = cell.preview_death(DeathCause::MaintenanceUnpaid).unwrap();
    assert_eq!(preview.heat_raw, 0);
    assert_eq!(preview.energy_in_raw, expected);
    assert_eq!(preview.energy_out_raw, expected);
    assert!(preview.is_conserved());
    assert_eq!(
        store.kill_cell(id, DeathCause::MaintenanceUnpaid).unwrap(),
        preview
    );
}

#[test]
fn death_rejects_unrepresentable_wall_return_before_removal() {
    let mut store = CellStore::new();
    let id = founder(&mut store, 5);
    store.get_mut(id).unwrap().envelope_q16 = crate::Q16_ONE_RAW;
    let before = store.get(id).unwrap().clone();
    let config = crate::PhenotypeMechanicsConfig {
        envelope_full_mass_q_raw: i64::MAX,
        ..crate::PhenotypeMechanicsConfig::default()
    };
    assert!(matches!(
        store.kill_cell_with_config(id, DeathCause::Environmental, &config),
        Err(CellError::InvalidLifecycle(_))
    ));
    assert_eq!(store.get(id), Some(&before));
}

#[test]
fn death_return_is_exactly_conserved_and_reserves_counted_once() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 5);
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(100);
        cell.n_raw = raw_q(2);
        cell.f_raw = raw_q(3);
        cell.b_raw = raw_q(10);
        cell.m_raw = raw_q(5);
        cell.d_raw = raw_q(1);
        cell.x_raw = raw_q(4);
    }
    let preview = store.preview_death(id, DeathCause::Environmental).unwrap();
    let outcome = store.kill_cell(id, DeathCause::Environmental).unwrap();
    assert_eq!(preview, outcome);
    assert_eq!(outcome.cell_id, id);
    assert_eq!(outcome.cause, DeathCause::Environmental);
    assert_eq!(outcome.to_detritus_q, units::q_to_raw(19)); // B10+M5+F3+D1
    assert_eq!(outcome.to_field_nutrients_q, units::q_to_raw(2));
    assert_eq!(outcome.to_field_toxin_q, units::q_to_raw(4));
    assert_eq!(outcome.heat_raw, units::u_to_raw(100 + 3 * 16));
    assert_eq!(outcome.matter_in_raw, units::q_to_raw(25));
    assert_eq!(outcome.matter_out_raw, units::q_to_raw(25));
    assert!(outcome.is_matter_conserved());
    assert!(outcome.is_energy_conserved());
    assert!(outcome.is_conserved());
    let expected_in = units::u_to_raw(100)
        + 10 * units::u_to_raw(48)
        + 5 * units::u_to_raw(48)
        + 3 * units::u_to_raw(64)
        + units::u_to_raw(48)
        + 4 * units::u_to_raw(32);
    assert_eq!(outcome.energy_in_raw, expected_in);
    assert_eq!(outcome.energy_out_raw, expected_in);
    assert!(store.is_empty());
    // No double release.
    assert_eq!(
        store.kill_cell(id, DeathCause::Environmental),
        Err(CellError::CellNotFound(id))
    );

    // Death while replicating: reserves live inside b_raw/m_raw, counted once.
    let id2 = founder(&mut store, 6);
    {
        let cell = store.get_mut(id2).unwrap();
        cell.energy_raw = raw_u(1536);
        cell.b_raw = raw_q(16);
        cell.m_raw = raw_q(8);
        cell.f_raw = raw_q(1);
    }
    store
        .start_replication(id2, Tick::new(7), 64, &config)
        .unwrap();
    let remaining_energy = raw_u(1536) - raw_u(128);
    let outcome2 = store
        .kill_cell(id2, DeathCause::DamageLimitExceeded)
        .unwrap();
    assert_eq!(outcome2.to_detritus_q, units::q_to_raw(16 + 8 + 1));
    assert_eq!(
        outcome2.heat_raw,
        remaining_energy as i64 + units::u_to_raw(16)
    );
    assert!(outcome2.is_conserved());
    assert!(store.is_empty());
}

#[test]
fn death_during_ready_reservation_is_conserved() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 8);
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = raw_u(1536);
        cell.b_raw = raw_q(16);
        cell.m_raw = raw_q(8);
    }
    store
        .start_replication(id, Tick::new(0), 64, &config)
        .unwrap();
    store
        .advance_replication(id, Tick::new(12), &config)
        .unwrap();
    let outcome = store.kill_cell(id, DeathCause::MembraneRuptured).unwrap();
    assert_eq!(outcome.to_detritus_q, units::q_to_raw(24));
    assert_eq!(outcome.matter_in_raw, units::q_to_raw(24));
    assert_eq!(outcome.heat_raw, units::u_to_raw(1536 - 128));
    assert!(outcome.is_conserved());
}

#[test]
fn damage_and_repair_helpers() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 9);
    let cell = store.get_mut(id).unwrap();
    assert_eq!(cell.apply_damage(1000).unwrap(), 1000);
    assert_eq!(cell.damage_raw, 1000);
    assert_eq!(cell.membrane_integrity_raw, 65_536 - 1000);
    assert_eq!(cell.apply_damage(0), Err(CellError::InvalidAmount(0)));

    let cost = config.repair_cost_raw(400) as i32;
    let energy_before = cell.energy_raw;
    let repair = cell.repair(400, cost).unwrap();
    assert_eq!(repair.repaired_raw, 400);
    assert_eq!(repair.energy_paid_raw, cost);
    assert_eq!(cell.damage_raw, 600);
    assert_eq!(cell.membrane_integrity_raw, 65_536 - 600);
    assert_eq!(cell.energy_raw, energy_before - cost);

    // Partial repair when amount exceeds damage.
    let energy_before = cell.energy_raw;
    let repair = cell.repair(10_000, cost).unwrap();
    assert_eq!(repair.repaired_raw, 600);
    assert_eq!(repair.energy_paid_raw, cost);
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, 65_536);
    assert_eq!(cell.energy_raw, energy_before - cost);

    // Repair at zero damage charges nothing.
    let repair = cell.repair(100, cost).unwrap();
    assert_eq!(repair.repaired_raw, 0);
    assert_eq!(repair.energy_paid_raw, 0);

    // Insufficient energy leaves damage unchanged.
    cell.apply_damage(500).unwrap();
    cell.energy_raw = 3;
    assert_eq!(
        cell.repair(100, cost),
        Err(CellError::InsufficientEnergy {
            required_raw: cost as i64,
            available_raw: 3,
        })
    );
    assert_eq!(cell.damage_raw, 500);
    assert_eq!(cell.energy_raw, 3);
    assert_eq!(cell.repair(100, -1), Err(CellError::InvalidEnergyCost(-1)));
    assert_eq!(cell.repair(0, 0), Err(CellError::InvalidAmount(0)));
}

#[test]
fn maintenance_charges_or_kills_when_unpaid() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = founder(&mut store, 11);
    let initial = store.get(id).unwrap().energy_raw;
    for _ in 0..100 {
        assert_eq!(
            store.charge_maintenance(id, &config).unwrap(),
            MaintenanceOutcome::Paid { cost_raw: raw_u(1) }
        );
    }
    assert_eq!(store.get(id).unwrap().energy_raw, initial - raw_u(100));

    // Unpaid maintenance kills the cell and removes it.
    store.get_mut(id).unwrap().energy_raw = 10;
    let outcome = store.charge_maintenance(id, &config).unwrap();
    match outcome {
        MaintenanceOutcome::Died(death) => {
            assert_eq!(death.cause, DeathCause::MaintenanceUnpaid);
            assert!(death.heat_raw >= 10);
            assert!(death.is_conserved());
        }
        MaintenanceOutcome::Paid { .. } => panic!("expected death"),
    }
    assert!(store.is_empty());
    assert_eq!(
        store.charge_maintenance(id, &config),
        Err(CellError::CellNotFound(id))
    );
}

#[test]
fn bond_slots_and_age_helpers() {
    let config = CellConfig::default();
    let mut cell = Cell::new(
        CellId::new(9),
        GenomeId::new(1),
        Vec2::ZERO,
        Tick::new(100),
        2,
        &config,
    );
    assert_eq!(cell.bond_count(), 0);
    assert!(cell.attach_bond(0, BondId::new(1)));
    assert!(!cell.attach_bond(0, BondId::new(2)));
    assert!(cell.attach_bond(5, BondId::new(3)));
    assert!(!cell.attach_bond(6, BondId::new(4)));
    assert_eq!(cell.bond_count(), 2);
    assert_eq!(cell.bond_at(0), Some(BondId::new(1)));
    assert_eq!(cell.bond_at(6), None);
    assert_eq!(cell.detach_bond(0), Some(BondId::new(1)));
    assert_eq!(cell.detach_bond(0), None);
    assert_eq!(cell.bond_count(), 1);
    cell.advance_age(25);
    assert_eq!(cell.age_ticks, 25);
    assert_eq!(cell.age_at(Tick::new(125)), 25);
}

#[test]
fn mark_dead_prevents_actions() {
    let config = CellConfig::default();
    let mut cell = Cell::new(
        CellId::new(1),
        GenomeId::new(1),
        Vec2::ZERO,
        Tick::new(0),
        0,
        &config,
    );
    assert!(cell.preview_death(DeathCause::UserCommand).is_ok());
    cell.mark_dead(DeathCause::BiomassCollapsed);
    assert!(!cell.is_alive());
    assert!(cell.preview_death(DeathCause::UserCommand).is_err());
    assert_eq!(
        cell.charge_maintenance(&config),
        Err(CellError::CellDead(CellId::new(1)))
    );
    assert_eq!(
        cell.start_replication(Tick::ZERO, 64, &config),
        Err(CellError::CellDead(CellId::new(1)))
    );
    assert_eq!(
        cell.apply_damage(1),
        Err(CellError::CellDead(CellId::new(1)))
    );
    assert_eq!(cell.repair(1, 1), Err(CellError::CellDead(CellId::new(1))));
}

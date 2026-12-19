//! VIT-110 / ADR-0019 asymmetric division split policy tests.

use vitagene_cell::units::{q_to_raw, u_to_raw};
use vitagene_cell::{
    CellConfig, CellError, CellStore, DIVISION_SHARE_HALF_Q16, DIVISION_SHARE_ONE_Q16,
    DivisionSplitPolicy,
};
use vitagene_core::{GenomeId, Tick, Vec2};

fn ready_store(config: &CellConfig, energy_raw: i32) -> (CellStore, vitagene_core::CellId) {
    let mut store = CellStore::new();
    let id = store
        .spawn(GenomeId(1), Vec2::ZERO, Tick::ZERO, config)
        .unwrap();
    let cell = store.get_mut(id).unwrap();
    cell.energy_raw = energy_raw;
    cell.b_raw = q_to_raw(16) as i32;
    cell.m_raw = q_to_raw(8) as i32;
    cell.n_raw = 101;
    cell.f_raw = 100;
    cell.d_raw = 11;
    cell.x_raw = 7;
    store
        .start_replication(id, Tick::new(10), 12, config)
        .unwrap();
    assert!(matches!(
        store
            .advance_replication(id, Tick::new(12), config)
            .unwrap(),
        vitagene_cell::ReplicationAdvance::Ready { .. }
    ));
    (store, id)
}

#[test]
fn default_policy_is_byte_for_byte_equal_split() {
    assert_eq!(
        DivisionSplitPolicy::default().energy_child_share_q16,
        DIVISION_SHARE_HALF_Q16
    );
    let config = CellConfig::default();
    let energy = u_to_raw(1536) as i32;
    let (mut store, id) = ready_store(&config, energy);
    let before_divide = i64::from(store.get(id).unwrap().energy_raw);
    let outcome = store
        .divide_with_policy(
            id,
            Tick::new(12),
            GenomeId(1),
            Vec2::from_ints(1, 1),
            |_| true,
            &config,
            DivisionSplitPolicy::default(),
        )
        .unwrap();
    let remaining = before_divide - i64::from(config.division_cost_raw);
    assert_eq!(i64::from(outcome.child.energy_raw), remaining / 2);
    assert_eq!(
        i64::from(store.get(id).unwrap().energy_raw),
        remaining - remaining / 2
    );
    // Free pools split floor half with remainder to parent.
    assert_eq!(outcome.child.n_raw, 50);
    assert_eq!(store.get(id).unwrap().n_raw, 51);
    assert_eq!(outcome.child.f_raw, 50);
    assert_eq!(outcome.child.d_raw, 5);
    assert_eq!(outcome.child.x_raw, 3);
    // Structural reserves move exactly; unreserved B/M stay with parent.
    assert_eq!(outcome.child.b_raw, q_to_raw(8) as i32);
    assert_eq!(store.get(id).unwrap().b_raw, q_to_raw(8) as i32);
}

#[test]
fn asymmetric_policy_biases_energy_and_free_pools_deterministically() {
    let config = CellConfig::default();
    let energy = u_to_raw(2000) as i32;
    let policy = DivisionSplitPolicy {
        energy_child_share_q16: 49_152, // 0.75
        matter_child_share_q16: 16_384, // 0.25
    };
    assert!(!policy.is_legacy_equal());

    let (mut first, id_a) = ready_store(&config, energy);
    let (mut second, id_b) = ready_store(&config, energy);
    let before_divide = i64::from(first.get(id_a).unwrap().energy_raw);
    let before_divide_second = i64::from(second.get(id_b).unwrap().energy_raw);
    assert_eq!(before_divide, before_divide_second);
    let outcome_a = first
        .divide_with_policy(
            id_a,
            Tick::new(12),
            GenomeId(1),
            Vec2::from_ints(1, 1),
            |_| true,
            &config,
            policy,
        )
        .unwrap();
    let outcome_b = second
        .divide_with_policy(
            id_b,
            Tick::new(12),
            GenomeId(1),
            Vec2::from_ints(1, 1),
            |_| true,
            &config,
            policy,
        )
        .unwrap();
    assert_eq!(outcome_a.child, outcome_b.child);
    assert_eq!(
        first.get(id_a).unwrap().energy_raw,
        second.get(id_b).unwrap().energy_raw
    );

    let remaining = before_divide - i64::from(config.division_cost_raw);
    let expected_child = (remaining * 49_152) / 65_536;
    assert_eq!(i64::from(outcome_a.child.energy_raw), expected_child);
    assert_eq!(
        i64::from(first.get(id_a).unwrap().energy_raw),
        remaining - expected_child
    );
    assert_eq!(outcome_a.child.n_raw, 25);
    assert_eq!(first.get(id_a).unwrap().n_raw, 76);
    assert_eq!(outcome_a.child.f_raw, 25);
    assert_eq!(outcome_a.child.d_raw, 2);
    assert_eq!(outcome_a.child.x_raw, 1);
    // Matter conservation across both cells.
    let total_before = 101 + 100 + 11 + 7 + q_to_raw(16) + q_to_raw(8);
    assert_eq!(
        outcome_a.child.total_matter_raw() + first.get(id_a).unwrap().total_matter_raw(),
        total_before
    );
}

#[test]
fn invalid_share_is_rejected_without_mutation() {
    let config = CellConfig::default();
    let (mut store, id) = ready_store(&config, u_to_raw(2000) as i32);
    let before = store.snapshot();
    let err = store
        .divide_with_policy(
            id,
            Tick::new(12),
            GenomeId(1),
            Vec2::ZERO,
            |_| true,
            &config,
            DivisionSplitPolicy {
                energy_child_share_q16: DIVISION_SHARE_ONE_Q16 + 1,
                matter_child_share_q16: DIVISION_SHARE_HALF_Q16,
            },
        )
        .unwrap_err();
    assert_eq!(err, CellError::InvalidDivisionShare(65_537));
    assert_eq!(store.snapshot(), before);

    let err = store
        .divide_with_policy(
            id,
            Tick::new(12),
            GenomeId(1),
            Vec2::ZERO,
            |_| true,
            &config,
            DivisionSplitPolicy {
                energy_child_share_q16: -1,
                matter_child_share_q16: DIVISION_SHARE_HALF_Q16,
            },
        )
        .unwrap_err();
    assert_eq!(err, CellError::InvalidDivisionShare(-1));
}

#[test]
fn biased_division_preserves_minimum_daughter_energy_on_both_sides() {
    let config = CellConfig::default();
    let energy = config.replication_min_energy_raw.max(
        (i64::from(config.min_daughter_energy_raw) * 2
            + i64::from(config.division_cost_raw)
            + config.replication_copy_cost_raw(12)) as i32,
    );
    let (mut store, id) = ready_store(&config, energy);
    let before = store.snapshot();
    // All energy to the child violates the parent's minimum energy.
    let err = store
        .divide_with_policy(
            id,
            Tick::new(12),
            GenomeId(1),
            Vec2::ZERO,
            |_| true,
            &config,
            DivisionSplitPolicy {
                energy_child_share_q16: DIVISION_SHARE_ONE_Q16,
                matter_child_share_q16: DIVISION_SHARE_HALF_Q16,
            },
        )
        .unwrap_err();
    assert!(matches!(err, CellError::DivisionEnergyTooLow { .. }));
    assert_eq!(store.snapshot(), before);
}

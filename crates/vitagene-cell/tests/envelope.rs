//! Functional cell envelope helpers, configuration validation and death/repair
//! accounting tests (VIT-87, ADR-0013).

use vitagene_cell::units::{q_raw, q_to_raw, u_raw, u_to_raw};
use vitagene_cell::{
    Cell, CellConfig, CellError, CellStore, DeathCause, PhenotypeMechanicsConfig, Q16_ONE_RAW,
    effective_thickness_q16, mul_q16_floor_i128,
};
use vitagene_core::{CellId, GenomeId, Tick, Vec2};

fn cell_with_wall(config: &CellConfig, envelope_q16: i32, integrity_q16: i32) -> Cell {
    let mut cell = Cell::new(CellId(1), GenomeId(1), Vec2::ZERO, Tick::ZERO, 0, config);
    cell.envelope_q16 = envelope_q16;
    cell.envelope_integrity_q16 = integrity_q16;
    cell
}

#[test]
fn phenotype_mechanics_defaults_match_adr_and_validate_bounds() {
    let config = PhenotypeMechanicsConfig::default();
    assert!(config.is_default());
    assert_eq!(config.version, 1);
    assert_eq!(config.envelope_full_mass_q_raw, q_to_raw(4));
    assert_eq!(config.envelope_build_rate_q16, Q16_ONE_RAW / 16);
    assert_eq!(config.envelope_build_energy_per_full_raw, u_to_raw(64));
    assert_eq!(config.envelope_maint_linear_raw, u_to_raw(2));
    assert_eq!(config.envelope_maint_quadratic_raw, u_to_raw(6));
    assert_eq!(config.envelope_decay_rate_q16, Q16_ONE_RAW / 64);
    assert_eq!(config.envelope_protect_k_q16, 22_938);
    assert_eq!(config.envelope_diffusion_penalty_k_q16, 26_214);
    assert!(config.validate().is_ok());

    let mut bad = config;
    bad.version = 2;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_full_mass_q_raw = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_build_rate_q16 = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_build_rate_q16 = Q16_ONE_RAW + 1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_build_energy_per_full_raw = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_maint_linear_raw = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_maint_quadratic_raw = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_decay_rate_q16 = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_decay_rate_q16 = Q16_ONE_RAW + 1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_protect_k_q16 = 0;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_diffusion_penalty_k_q16 = -1;
    assert!(bad.validate().is_err());
    bad = config;
    bad.envelope_diffusion_penalty_k_q16 = Q16_ONE_RAW;
    assert!(bad.validate().is_err());
}

#[test]
fn envelope_mass_and_maintenance_are_monotone_and_convex() {
    let config = PhenotypeMechanicsConfig::default();
    assert_eq!(config.envelope_mass_raw(0), 0);
    assert_eq!(config.envelope_mass_raw(-10), 0);
    assert_eq!(config.envelope_mass_raw(Q16_ONE_RAW + 10), q_to_raw(4));
    assert_eq!(config.envelope_mass_raw(Q16_ONE_RAW), q_to_raw(4));
    let mut previous = 0i64;
    for e in (0..=Q16_ONE_RAW).step_by(4096) {
        let mass = config.envelope_mass_raw(e);
        assert!(mass >= previous);
        previous = mass;
    }

    assert_eq!(config.envelope_maintenance_cost_raw(0), 0);
    assert!(config.envelope_maintenance_cost_raw(Q16_ONE_RAW) > 0);
    let mut previous_cost = 0i128;
    let mut previous_delta = 0i128;
    for e in (0..=Q16_ONE_RAW).step_by(8192) {
        let cost = config.envelope_maintenance_cost_raw(e);
        assert!(cost >= previous_cost);
        if e > 0 && e < Q16_ONE_RAW {
            let delta = cost - previous_cost;
            assert!(delta >= previous_delta, "maintenance must be convex");
            previous_delta = delta;
        }
        previous_cost = cost;
    }
    let c1 = config.envelope_maintenance_cost_raw(Q16_ONE_RAW / 4);
    let c2 = config.envelope_maintenance_cost_raw(Q16_ONE_RAW / 2);
    let c4 = config.envelope_maintenance_cost_raw(Q16_ONE_RAW);
    assert!(c1 > 0 && c2 > c1 && c4 > c2);
}

#[test]
fn build_limits_respect_mass_and_energy_without_overdraw() {
    let config = PhenotypeMechanicsConfig::default();
    for dx in [0, 1, 4096, Q16_ONE_RAW] {
        assert_eq!(config.envelope_build_cost_raw(dx), {
            let raw = i128::from(dx) * i128::from(config.envelope_build_energy_per_full_raw);
            (raw + i128::from(Q16_ONE_RAW) - 1) / i128::from(Q16_ONE_RAW)
        });
    }
    assert_eq!(config.envelope_build_cost_raw(0), 0);

    let dx_cap = 4096;
    assert_eq!(config.build_max_dx_for_mass(0, dx_cap, 0), 0);
    let enough_mass = config.envelope_mass_raw(dx_cap);
    assert_eq!(config.build_max_dx_for_mass(0, dx_cap, enough_mass), dx_cap);
    let partial = config.envelope_mass_raw(dx_cap) / 2;
    let dx_m = config.build_max_dx_for_mass(0, dx_cap, partial);
    assert!(dx_m > 0 && dx_m < dx_cap);
    assert!(config.envelope_mass_raw(dx_m) <= partial);
    assert!(config.envelope_mass_raw(dx_m + 1) > partial);
    // Never exceeds the remaining target room or cap.
    assert_eq!(
        config.build_max_dx_for_mass(Q16_ONE_RAW - 100, dx_cap, i64::MAX),
        100
    );

    assert_eq!(config.build_max_dx_for_energy(dx_cap, 0), 0);
    let cost = i64::try_from(config.envelope_build_cost_raw(dx_cap)).unwrap();
    assert_eq!(config.build_max_dx_for_energy(dx_cap, cost), dx_cap);
    let dx_below = config.build_max_dx_for_energy(dx_cap, cost - 1);
    assert!(dx_below > 0 && dx_below < dx_cap);
    assert!(config.envelope_build_cost_raw(dx_below) <= i128::from(cost - 1));
    assert!(config.envelope_build_cost_raw(dx_below + 1) > i128::from(cost - 1));
    assert_eq!(config.build_max_dx_for_energy(dx_cap, -1), 0);
}

#[test]
fn diffusion_and_protection_are_bounded_and_monotone() {
    let config = PhenotypeMechanicsConfig::default();
    assert_eq!(config.diffusion_multiplier_q16(0), Q16_ONE_RAW);
    let full = config.diffusion_multiplier_q16(Q16_ONE_RAW);
    assert_eq!(full, Q16_ONE_RAW - config.envelope_diffusion_penalty_k_q16);
    assert!(full > 0);
    assert!(config.diffusion_multiplier_q16(-5) == Q16_ONE_RAW);
    assert!(config.diffusion_multiplier_q16(Q16_ONE_RAW + 5) == full);
    let mut previous = Q16_ONE_RAW;
    for x in (0..=Q16_ONE_RAW).step_by(4096) {
        let multiplier = config.diffusion_multiplier_q16(x);
        assert!(multiplier <= previous);
        assert!(multiplier >= full);
        previous = multiplier;
    }
    let request = 2 * 65_536;
    assert_eq!(config.scale_absorb_amount_raw(request, 0), request);
    let half = config.scale_absorb_amount_raw(request, config.envelope_protect_k_q16);
    assert!(half < request);
    assert_eq!(config.scale_absorb_amount_raw(0, Q16_ONE_RAW), 0);
    assert_eq!(config.scale_absorb_amount_raw(-1, Q16_ONE_RAW), 0);

    assert_eq!(config.protection_residual_raw(10_000, 0), 10_000);
    assert_eq!(config.protection_residual_raw(0, Q16_ONE_RAW), 0);
    let mut previous_residual = 10_000i64;
    for x in (0..=Q16_ONE_RAW).step_by(4096) {
        let residual = config.protection_residual_raw(10_000, x);
        assert!(residual >= 1);
        assert!(residual <= previous_residual);
        previous_residual = residual;
    }
    let protected = config.protection_residual_raw(10_000, Q16_ONE_RAW);
    let expected = ((10_000i128 * i128::from(config.envelope_protect_k_q16)
        + i128::from(Q16_ONE_RAW + config.envelope_protect_k_q16)
        - 1)
        / i128::from(Q16_ONE_RAW + config.envelope_protect_k_q16)) as i64;
    assert_eq!(protected, expected);
}

#[test]
fn effective_thickness_and_helpers_are_exact() {
    assert_eq!(effective_thickness_q16(0, Q16_ONE_RAW), 0);
    assert_eq!(
        effective_thickness_q16(Q16_ONE_RAW, Q16_ONE_RAW),
        Q16_ONE_RAW
    );
    assert_eq!(
        effective_thickness_q16(Q16_ONE_RAW / 2, Q16_ONE_RAW / 2),
        Q16_ONE_RAW / 4
    );
    assert_eq!(effective_thickness_q16(-1, Q16_ONE_RAW), 0);
    assert_eq!(
        effective_thickness_q16(Q16_ONE_RAW, Q16_ONE_RAW + 1),
        Q16_ONE_RAW
    );
    assert_eq!(
        mul_q16_floor_i128(i128::from(Q16_ONE_RAW), i128::from(Q16_ONE_RAW)),
        i128::from(Q16_ONE_RAW)
    );
    assert_eq!(mul_q16_floor_i128(3, 5), 0);
    assert_eq!(mul_q16_floor_i128(65_536, 3), 3);
}

#[test]
fn envelope_repair_restores_wall_then_cell_atomically() {
    let cell_config = CellConfig::default();
    let mut cell = cell_with_wall(&cell_config, Q16_ONE_RAW / 2, Q16_ONE_RAW - 1_000);
    cell.damage_raw = 500;
    cell.membrane_integrity_raw -= 500;
    cell.energy_raw = 10_000;

    let cost = 100i32;
    let outcome = cell.repair_with_envelope(800, 0, cost).unwrap();
    assert_eq!(outcome.envelope_repaired_raw, 800);
    assert_eq!(outcome.cell_repaired_raw, 0);
    assert_eq!(outcome.energy_paid_raw, cost);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW - 200);
    assert_eq!(cell.damage_raw, 500);
    assert_eq!(cell.energy_raw, 10_000 - cost);

    let outcome = cell.repair_with_envelope(200, 500, 50).unwrap();
    assert_eq!(outcome.envelope_repaired_raw, 200);
    assert_eq!(outcome.cell_repaired_raw, 500);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(
        cell.membrane_integrity_raw,
        cell_config.max_membrane_integrity_raw
    );

    // Zero repair is a free no-op outcome (the scheduler rejects the action).
    let zero = cell.repair_with_envelope(0, 0, 0).unwrap();
    assert_eq!(zero.energy_paid_raw, 0);
    assert_eq!(zero.envelope_repaired_raw, 0);

    // Validation is atomic: overdrawn repair does not change state.
    cell.envelope_integrity_q16 -= 1;
    let before = cell.clone();
    assert_eq!(
        cell.repair_with_envelope(1, 0, cell.energy_raw + 1),
        Err(CellError::InsufficientEnergy {
            required_raw: i64::from(before.energy_raw) + 1,
            available_raw: i64::from(before.energy_raw),
        })
    );
    assert_eq!(cell, before);
    assert!(cell.repair_with_envelope(1, 0, -1).is_err());
    assert!(cell.repair_with_envelope(-1, 0, 0).is_err());
    assert!(cell.repair_with_envelope(0, 1, 0).is_err());
    // Exactly max envelope repair is accepted (scheduler validates cost > 0).
    assert!(cell.repair_with_envelope(1, 0, 0).is_ok());
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
}

#[test]
fn wall_mass_is_included_once_in_matter_and_death_return() {
    let cell_config = CellConfig::default();
    let phenotype = PhenotypeMechanicsConfig {
        envelope_full_mass_q_raw: q_to_raw(8),
        ..PhenotypeMechanicsConfig::default()
    };
    let wall_mass = phenotype.envelope_mass_raw(Q16_ONE_RAW / 2);
    assert_eq!(wall_mass, q_to_raw(4));

    let mut cell = cell_with_wall(&cell_config, Q16_ONE_RAW / 2, Q16_ONE_RAW);
    cell.energy_raw = u_raw(100);
    cell.n_raw = q_raw(2);
    cell.f_raw = q_raw(3);
    cell.b_raw = q_raw(10);
    cell.m_raw = q_raw(5);
    cell.d_raw = q_raw(1);
    cell.x_raw = q_raw(4);

    let explicit = cell.explicit_matter_raw();
    assert_eq!(cell.total_matter_raw_with(&phenotype), explicit + wall_mass);
    let preview = cell
        .preview_death_with_config(DeathCause::Environmental, &phenotype)
        .unwrap();
    assert_eq!(preview.to_detritus_q, q_to_raw(19) + wall_mass);
    assert_eq!(preview.matter_in_raw, q_to_raw(25) + wall_mass);
    assert_eq!(preview.matter_out_raw, preview.matter_in_raw);
    assert!(preview.is_matter_conserved());
    assert!(preview.is_energy_conserved());

    let mut store = CellStore::new();
    let id = store
        .spawn(GenomeId(1), Vec2::ZERO, Tick::ZERO, &cell_config)
        .unwrap();
    {
        let stored = store.get_mut(id).unwrap();
        *stored = cell.clone();
    }
    let killed = store
        .kill_cell_with_config(id, DeathCause::Environmental, &phenotype)
        .unwrap();
    assert_eq!(killed.to_detritus_q, preview.to_detritus_q);
    assert_eq!(store.total_matter_raw_with(&phenotype), 0);
    assert_eq!(
        store.kill_cell_with_config(id, DeathCause::Environmental, &phenotype),
        Err(CellError::CellNotFound(id))
    );
}

#[test]
fn division_child_inherits_target_not_built_wall() {
    let config = CellConfig::default();
    let mut store = CellStore::new();
    let id = store
        .spawn(GenomeId(1), Vec2::ZERO, Tick::ZERO, &config)
        .unwrap();
    {
        let cell = store.get_mut(id).unwrap();
        cell.energy_raw = u_raw(1536) as i32;
        cell.b_raw = q_raw(16) as i32;
        cell.m_raw = q_raw(8) as i32;
        cell.envelope_q16 = Q16_ONE_RAW / 2;
        cell.envelope_integrity_q16 = Q16_ONE_RAW - 10_000;
        cell.phenotype_maintained = true;
    }
    store
        .start_replication(id, Tick::new(10), 12, &config)
        .unwrap();
    assert!(matches!(
        store
            .advance_replication(id, Tick::new(12), &config)
            .unwrap(),
        vitagene_cell::ReplicationAdvance::Ready { .. }
    ));
    let outcome = store
        .divide(
            id,
            Tick::new(12),
            GenomeId(2),
            Vec2::from_ints(1, 1),
            |_| true,
            &config,
        )
        .unwrap();
    assert_eq!(outcome.child.envelope_q16, 0);
    assert_eq!(outcome.child.envelope_integrity_q16, Q16_ONE_RAW);
    assert!(!outcome.child.phenotype_maintained);
    let parent = store.get(id).unwrap();
    assert_eq!(parent.envelope_q16, Q16_ONE_RAW / 2);
    assert_eq!(parent.envelope_integrity_q16, Q16_ONE_RAW - 10_000);
    assert!(parent.phenotype_maintained);
}

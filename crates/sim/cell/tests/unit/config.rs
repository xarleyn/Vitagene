use super::*;
use crate::units::{q_to_raw, u_to_raw};

#[test]
fn v1_defaults_match_adr_0009() {
    let config = CellConfig::default();
    assert_eq!(config.initial_energy_raw as i64, u_to_raw(512));
    assert_eq!(config.initial_biomass_raw as i64, q_to_raw(8));
    assert_eq!(config.initial_membrane_raw as i64, q_to_raw(4));
    assert_eq!(config.maintenance_cost_raw as i64, u_to_raw(1));
    assert_eq!(config.replication_copy_base_cost_raw as i64, u_to_raw(64));
    assert_eq!(
        config.replication_copy_cost_per_instruction_raw as i64,
        u_to_raw(1)
    );
    assert_eq!(config.replication_min_energy_raw as i64, u_to_raw(1536));
    assert_eq!(config.replication_min_biomass_raw as i64, q_to_raw(16));
    assert_eq!(config.replication_min_membrane_raw as i64, q_to_raw(8));
    assert_eq!(config.replication_reserve_biomass_raw as i64, q_to_raw(8));
    assert_eq!(config.replication_reserve_membrane_raw as i64, q_to_raw(4));
    assert_eq!(config.division_cost_raw as i64, u_to_raw(64));
    assert_eq!(config.min_daughter_energy_raw as i64, u_to_raw(256));
    assert_eq!(config.replication_timeout_ticks, 600);
}

#[test]
fn replication_cost_and_duration_formulas() {
    let config = CellConfig::default();
    assert_eq!(config.replication_copy_cost_raw(64), u_to_raw(128));
    assert_eq!(config.replication_required_energy_raw(64), u_to_raw(1536));
    assert_eq!(config.replication_duration_ticks(64), 12);
    assert_eq!(config.replication_duration_ticks(1), 2);
    assert_eq!(config.replication_duration_ticks(12), 2);
    assert_eq!(config.replication_duration_ticks(13), 4);
    assert_eq!(config.replication_duration_ticks(1000), 168);

    // For long genomes the dynamic threshold wins:
    // C_rep = 64 + 1000 = 1064u; + division 64u + 2*256u = 1640u.
    assert_eq!(config.replication_required_energy_raw(1000), u_to_raw(1640));
    assert_eq!(config.replication_copy_cost_raw(4096), u_to_raw(4160));
}

#[test]
fn standalone_copy_prices_are_nonnegative_and_thresholds_do_not_wrap() {
    let mut config = CellConfig {
        replication_copy_base_cost_raw: -1,
        ..CellConfig::default()
    };
    assert_eq!(config.replication_copy_cost_raw(2), u_to_raw(2));
    config.replication_copy_cost_per_instruction_raw = -1;
    assert_eq!(config.replication_copy_cost_raw(2), 0);
    config.replication_copy_base_cost_raw = i32::MAX;
    config.replication_copy_cost_per_instruction_raw = i32::MAX;
    config.division_cost_raw = i32::MAX;
    config.min_daughter_energy_raw = i32::MAX;
    assert_eq!(config.replication_required_energy_raw(u32::MAX), i64::MAX);
}

#[test]
fn repair_cost_rounds_up() {
    let config = CellConfig::default();
    assert_eq!(config.repair_cost_raw(0), 0);
    assert_eq!(config.repair_cost_raw(Q_RAW as i32), u_to_raw(12));
    assert_eq!(config.repair_cost_raw(1), 1);
    assert_eq!(config.repair_cost_raw(Q_RAW as i32 / 2), u_to_raw(6));
}

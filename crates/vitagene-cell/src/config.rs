//! Live-tunable cell lifecycle configuration.
//!
//! Every number below is a v1 tuning default (ADR-0009), not a biological
//! constant. Energy fields are raw Q16.16 (`1u = 256 raw`); matter fields are
//! raw Q16.16 (`1q = 65_536 raw`); damage/integrity fields use Q16.16 units
//! where `1.0 = 65_536 raw`.

use crate::units::{Q_RAW, q_raw, u_raw};

/// Default number of deterministic connection slots per cell.
pub const BOND_SLOTS: usize = 6;

/// Cell lifecycle and physical action cost configuration.
///
/// The VM instruction costs are owned by `vitagene-genevm`; this configuration
/// only holds the cell-side physical costs (maintenance, replication copying,
/// division, repair) and lifecycle thresholds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellConfig {
    /// Energy of a newly spawned/generated cell (`512u`).
    pub initial_energy_raw: i32,
    /// Biomass of a newly spawned/generated cell (`8q`).
    pub initial_biomass_raw: i32,
    /// Membrane material of a newly spawned/generated cell (`4q`).
    pub initial_membrane_raw: i32,
    /// Default cell radius in Q16.16 world units (`1.0`).
    pub default_radius_raw: i32,
    /// Basal maintenance charged on every base tick (`1u`).
    pub maintenance_cost_raw: i32,
    /// Fixed part of replication copying cost (`64u`).
    pub replication_copy_base_cost_raw: i32,
    /// Per-instruction part of replication copying cost (`1u` per instruction).
    pub replication_copy_cost_per_instruction_raw: i32,
    /// Static minimum energy to start replication (`1536u`).
    pub replication_min_energy_raw: i32,
    /// Minimum biomass to start replication (`16q`).
    pub replication_min_biomass_raw: i32,
    /// Minimum membrane to start replication (`8q`).
    pub replication_min_membrane_raw: i32,
    /// Biomass reserved for the daughter at replication start (`8q`).
    /// Reserves stay in the parent's `b_raw` and are counted once.
    pub replication_reserve_biomass_raw: i32,
    /// Membrane reserved for the daughter at replication start (`4q`).
    pub replication_reserve_membrane_raw: i32,
    /// Minimum allowed genome length in instructions (`1`).
    pub replication_min_instructions: u32,
    /// Maximum allowed genome length in instructions (`4096`).
    pub replication_max_instructions: u32,
    /// Instructions copied per duration step (`12`).
    pub replication_duration_instruction_divisor: u32,
    /// Multiplier applied to `ceil(L / divisor)` (`2`).
    pub replication_duration_factor: u32,
    /// Base ticks a `ReadyToDivide` reservation stays valid (`600`).
    pub replication_timeout_ticks: u64,
    /// Energy cost of a successful division (`64u`).
    pub division_cost_raw: i32,
    /// Minimum energy each daughter must have after division (`256u`).
    pub min_daughter_energy_raw: i32,
    /// Membrane integrity at birth (`1.0` = `65_536 raw`).
    pub max_membrane_integrity_raw: i32,
    /// Maximum accumulated damage (`1.0` = `65_536 raw`).
    pub max_damage_raw: i32,
    /// Energy cost for repairing one full damage unit (`12u` per `1.0`).
    pub repair_cost_per_unit_raw: i32,
}

impl Default for CellConfig {
    fn default() -> Self {
        Self {
            initial_energy_raw: u_raw(512),
            initial_biomass_raw: q_raw(8),
            initial_membrane_raw: q_raw(4),
            default_radius_raw: Q_RAW as i32,
            maintenance_cost_raw: u_raw(1),
            replication_copy_base_cost_raw: u_raw(64),
            replication_copy_cost_per_instruction_raw: u_raw(1),
            replication_min_energy_raw: u_raw(1536),
            replication_min_biomass_raw: q_raw(16),
            replication_min_membrane_raw: q_raw(8),
            replication_reserve_biomass_raw: q_raw(8),
            replication_reserve_membrane_raw: q_raw(4),
            replication_min_instructions: 1,
            replication_max_instructions: 4096,
            replication_duration_instruction_divisor: 12,
            replication_duration_factor: 2,
            replication_timeout_ticks: 600,
            division_cost_raw: u_raw(64),
            min_daughter_energy_raw: u_raw(256),
            max_membrane_integrity_raw: Q_RAW as i32,
            max_damage_raw: Q_RAW as i32,
            repair_cost_per_unit_raw: u_raw(12),
        }
    }
}

impl CellConfig {
    /// Copying duration in base ticks: `factor * ceil(L / divisor)`.
    pub fn replication_duration_ticks(&self, genome_len_instructions: u32) -> u32 {
        let divisor = u64::from(self.replication_duration_instruction_divisor.max(1));
        let len = u64::from(genome_len_instructions);
        let steps = len.div_ceil(divisor);
        let steps = u32::try_from(steps).unwrap_or(u32::MAX);
        self.replication_duration_factor.saturating_mul(steps)
    }

    /// Copying cost `C_rep = base + per_instruction * L` in raw energy.
    pub fn replication_copy_cost_raw(&self, genome_len_instructions: u32) -> i64 {
        self.replication_copy_base_cost_raw as i64
            + self.replication_copy_cost_per_instruction_raw as i64 * genome_len_instructions as i64
    }

    /// Energy required to start replication of a genome of length `L`:
    /// `max(replication_min_energy, C_rep + division_cost + 2 * min_daughter)`.
    pub fn replication_required_energy_raw(&self, genome_len_instructions: u32) -> i64 {
        let copy = self.replication_copy_cost_raw(genome_len_instructions);
        let long_genome_min =
            copy + self.division_cost_raw as i64 + 2 * self.min_daughter_energy_raw as i64;
        (self.replication_min_energy_raw as i64).max(long_genome_min)
    }

    /// Energy cost to repair `damage_raw` (Q16.16 damage units): `12u` per
    /// full unit, rounded up so any positive repair costs at least 1 raw.
    pub fn repair_cost_raw(&self, damage_raw: i32) -> i64 {
        if damage_raw <= 0 {
            return 0;
        }
        let numerator = damage_raw as i64 * self.repair_cost_per_unit_raw as i64;
        let numerator = u64::try_from(numerator).unwrap_or(0);
        let denominator = Q_RAW as u64;
        i64::try_from(numerator.div_ceil(denominator)).unwrap_or(i64::MAX)
    }
}

#[cfg(test)]
mod tests {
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
    fn repair_cost_rounds_up() {
        let config = CellConfig::default();
        assert_eq!(config.repair_cost_raw(0), 0);
        assert_eq!(config.repair_cost_raw(Q_RAW as i32), u_to_raw(12));
        assert_eq!(config.repair_cost_raw(1), 1);
        assert_eq!(config.repair_cost_raw(Q_RAW as i32 / 2), u_to_raw(6));
    }
}

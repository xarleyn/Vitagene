use super::*;

// Optional geometry prefix, followed by the regular configuration extensions.
const TERRITORY_EXTENSION: u8 = 13;

// ---------------------------------------------------------------------------
// Configuration DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightGradientV2 {
    pub min_raw: i32,
    pub max_raw: i32,
    pub axis: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightCycleV2 {
    pub period_ticks: u64,
    pub on_ticks: u64,
    pub on_level_raw: i32,
    pub off_level_raw: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NutrientPatchPatternV2 {
    pub seed: u64,
    pub count: u32,
    pub radius: u32,
    pub inside_raw: i32,
    pub outside_raw: i32,
}

/// Deterministic scattered patch pattern (toxin/temperature VIT-113 fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldPatchPatternV2 {
    pub seed: u64,
    pub count: u32,
    pub radius: u32,
    pub inside_raw: i32,
    pub outside_raw: i32,
}

/// ADR-0034/0037/0038/0046. Mandatory gas configuration for gas-cycle rulesets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GasCycleConfigV2 {
    pub oxygen_patches: Option<FieldPatchPatternV2>,
    pub carbon_dioxide_patches: Option<FieldPatchPatternV2>,
}

pub const GAS_CYCLE_RULESET: u32 = 4;
pub const PHOTOOXIDATION_RULESET: u32 = 5;
/// ADR-0038. Local seasons and deterministic division arbitration.
pub const SEASONAL_ECOLOGY_RULESET: u32 = 6;
/// Bonded reinforcement, contact receptors and directed regrowth (ADR-0042).
pub const LIVING_MEMBRANE_RULESET: u32 = 7;
/// ADR-0046. Permeable reefs, currents and seasonal nutrient transport.
pub const STRAITS_RULESET: u32 = 8;
/// Multi-site repair and bonded supply (ADR-0051).
pub const WOUND_CLOSURE_RULESET: u32 = 9;
/// Directional wall and reef contacts in the straits (ADR-0052).
pub const OBSTACLE_CONTACT_RULESET: u32 = 10;
/// Multi-hop circulation through bonded tissue (ADR-0053).
pub const CIRCULATION_RULESET: u32 = 11;
/// Straits with toxin respiration, a shield receptor and dormancy.
pub const TOXIN_RESPIRATION_RULESET: u32 = 12;
pub const MAX_GAS_PATCHES: u32 = 64;

/// Periodic temperature cycle DTO (VIT-113).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureCycleV2 {
    pub period_ticks: u64,
    pub high_ticks: u64,
    pub high_level_raw: i32,
    pub low_level_raw: i32,
}

/// Additive v2 abiotic configuration extension (VIT-113). Encoded only when
/// non-default so legacy/default payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbioticConfigV2 {
    pub decomposition_rate_raw: i32,
    pub oxygen_uniform_raw: i32,
    pub carbon_dioxide_uniform_raw: i32,
    pub toxin_patches: Option<FieldPatchPatternV2>,
    pub temperature_patches: Option<FieldPatchPatternV2>,
    pub temperature_cycle: Option<TemperatureCycleV2>,
    pub temperature_reference_raw: i32,
    pub temperature_safe_min_raw: i32,
    pub temperature_safe_max_raw: i32,
    pub temperature_reaction_min_factor_raw: i32,
    pub temperature_maintenance_slope_raw: i32,
    pub temperature_damage_per_span_raw: i32,
}

impl AbioticConfigV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if !(0..=65_536).contains(&self.decomposition_rate_raw) {
            return Err(ProtocolError::InvalidPayload(
                "v2 abiotic decomposition rate out of Q16.16 [0,1]".to_owned(),
            ));
        }
        if self.oxygen_uniform_raw < 0 || self.carbon_dioxide_uniform_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 abiotic gas field values must be non-negative".to_owned(),
            ));
        }
        if let Some(p) = &self.toxin_patches
            && (p.count == 0 || p.radius == 0 || p.inside_raw < 0 || p.outside_raw < 0)
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 toxin patches require count/radius > 0 and non-negative levels".to_owned(),
            ));
        }
        if let Some(p) = &self.temperature_patches
            && (p.count == 0 || p.radius == 0)
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 temperature patches require count/radius > 0".to_owned(),
            ));
        }
        if let Some(c) = &self.temperature_cycle
            && (c.period_ticks == 0 || c.high_ticks > c.period_ticks)
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 temperature cycle requires period > 0 and high_ticks <= period".to_owned(),
            ));
        }
        if self.temperature_cycle.is_some() && self.temperature_patches.is_some() {
            return Err(ProtocolError::InvalidPayload(
                "v2 temperature cycle and patches are mutually exclusive".to_owned(),
            ));
        }
        if self.temperature_safe_min_raw >= self.temperature_reference_raw
            || self.temperature_reference_raw >= self.temperature_safe_max_raw
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 temperature range requires safe_min < reference < safe_max".to_owned(),
            ));
        }
        if !(0..=65_536).contains(&self.temperature_reaction_min_factor_raw)
            || !(0..=65_536).contains(&self.temperature_maintenance_slope_raw)
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 temperature factors/slope out of Q16.16 [0,1]".to_owned(),
            ));
        }
        if self.temperature_damage_per_span_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 thermal damage rate must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    fn write_patch(enc: &mut Encoder, patch: Option<FieldPatchPatternV2>) {
        match patch {
            Some(p) => {
                enc.write_u8(1);
                enc.write_u64(p.seed);
                enc.write_u32(p.count);
                enc.write_u32(p.radius);
                enc.write_i32(p.inside_raw);
                enc.write_i32(p.outside_raw);
            }
            None => enc.write_u8(0),
        }
    }

    fn read_patch(dec: &mut Decoder<'_>) -> Result<Option<FieldPatchPatternV2>, ProtocolError> {
        match dec.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(FieldPatchPatternV2 {
                seed: dec.read_u64()?,
                count: dec.read_u32()?,
                radius: dec.read_u32()?,
                inside_raw: dec.read_i32()?,
                outside_raw: dec.read_i32()?,
            })),
            _ => Err(ProtocolError::InvalidPayload(
                "v2 abiotic patch flag must be 0 or 1".to_owned(),
            )),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.decomposition_rate_raw);
        enc.write_i32(self.oxygen_uniform_raw);
        enc.write_i32(self.carbon_dioxide_uniform_raw);
        Self::write_patch(enc, self.toxin_patches);
        Self::write_patch(enc, self.temperature_patches);
        match self.temperature_cycle {
            Some(c) => {
                enc.write_u8(1);
                enc.write_u64(c.period_ticks);
                enc.write_u64(c.high_ticks);
                enc.write_i32(c.high_level_raw);
                enc.write_i32(c.low_level_raw);
            }
            None => enc.write_u8(0),
        }
        enc.write_i32(self.temperature_reference_raw);
        enc.write_i32(self.temperature_safe_min_raw);
        enc.write_i32(self.temperature_safe_max_raw);
        enc.write_i32(self.temperature_reaction_min_factor_raw);
        enc.write_i32(self.temperature_maintenance_slope_raw);
        enc.write_i32(self.temperature_damage_per_span_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let decomposition_rate_raw = dec.read_i32()?;
        let oxygen_uniform_raw = dec.read_i32()?;
        let carbon_dioxide_uniform_raw = dec.read_i32()?;
        let toxin_patches = Self::read_patch(dec)?;
        let temperature_patches = Self::read_patch(dec)?;
        let temperature_cycle = match dec.read_u8()? {
            0 => None,
            1 => Some(TemperatureCycleV2 {
                period_ticks: dec.read_u64()?,
                high_ticks: dec.read_u64()?,
                high_level_raw: dec.read_i32()?,
                low_level_raw: dec.read_i32()?,
            }),
            _ => {
                return Err(ProtocolError::InvalidPayload(
                    "v2 abiotic temperature cycle flag must be 0 or 1".to_owned(),
                ));
            }
        };
        let value = Self {
            decomposition_rate_raw,
            oxygen_uniform_raw,
            carbon_dioxide_uniform_raw,
            toxin_patches,
            temperature_patches,
            temperature_cycle,
            temperature_reference_raw: dec.read_i32()?,
            temperature_safe_min_raw: dec.read_i32()?,
            temperature_safe_max_raw: dec.read_i32()?,
            temperature_reaction_min_factor_raw: dec.read_i32()?,
            temperature_maintenance_slope_raw: dec.read_i32()?,
            temperature_damage_per_span_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldGeometryV2 {
    pub width_cells: u32,
    pub height_cells: u32,
    pub cell_size_raw: i32,
    pub chunk_size: u32,
    pub boundary_toroidal: bool,
    pub spatial_cell_size_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChemistryConfigV2 {
    pub diffusion_rates_raw: Vec<i32>,
    pub decay_rates_raw: Vec<i32>,
    pub advection_strength_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadenceConfigV2 {
    pub base_hz: u32,
    pub environment_hz: u32,
    pub perception_hz: u32,
    pub genevm_hz: u32,
    pub metabolism_hz: u32,
    pub physics_hz: u32,
    pub evolution_hz: u32,
    pub statistics_hz: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellConfigV2 {
    pub initial_energy_raw: i32,
    pub initial_biomass_raw: i32,
    pub initial_membrane_raw: i32,
    pub default_radius_raw: i32,
    pub maintenance_cost_raw: i32,
    pub replication_copy_base_cost_raw: i32,
    pub replication_copy_cost_per_instruction_raw: i32,
    pub replication_min_energy_raw: i32,
    pub replication_min_biomass_raw: i32,
    pub replication_min_membrane_raw: i32,
    pub replication_reserve_biomass_raw: i32,
    pub replication_reserve_membrane_raw: i32,
    pub replication_min_instructions: u32,
    pub replication_max_instructions: u32,
    pub replication_duration_instruction_divisor: u32,
    pub replication_duration_factor: u32,
    pub replication_timeout_ticks: u64,
    pub division_cost_raw: i32,
    pub min_daughter_energy_raw: i32,
    pub max_membrane_integrity_raw: i32,
    pub max_damage_raw: i32,
    pub repair_cost_per_unit_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetabolismConfigV2 {
    pub max_energy_raw: i64,
    pub max_nutrients_raw: i64,
    pub max_fuel_raw: i64,
    pub max_biomass_raw: i64,
    pub max_membrane_raw: i64,
    pub max_detritus_raw: i64,
    pub max_toxin_raw: i64,
    pub start_energy_raw: i64,
    pub start_nutrients_raw: i64,
    pub start_fuel_raw: i64,
    pub start_biomass_raw: i64,
    pub start_membrane_raw: i64,
    pub start_detritus_raw: i64,
    pub start_toxin_raw: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmConfigV2 {
    pub instructions_per_tick: u32,
    pub max_actions_per_tick: u32,
    pub gene_activation_base_cost: i32,
    pub fault_cost: i32,
    pub costs: Vec<i32>,
    pub trace_capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsConfigV2 {
    pub version: u16,
    pub solver_version: u16,
    pub tick_hz: u32,
    pub base_radius_raw: i32,
    pub base_structural_mass_raw: i32,
    pub min_radius_raw: i32,
    pub max_radius_raw: i32,
    pub min_mass_raw: i32,
    pub structural_mass_divisor_raw: i32,
    pub contact_stiffness_raw: i32,
    pub contact_damping_raw: i32,
    pub bond_stiffness_raw: i32,
    pub bond_damping_raw: i32,
    pub drag_raw: i32,
    pub max_speed_raw: i32,
    pub max_acceleration_raw: i32,
    pub max_bonds_per_cell: u8,
    pub neighbor_search_radius_raw: i32,
    pub bond_overstrain_ratio_raw: i32,
    pub bond_overstrain_ticks: u32,
    pub bond_rupture_ratio_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MorphogenesisConfigV2 {
    pub version: u16,
    pub physics: PhysicsConfigV2,
    pub attach_max_distance_factor_raw: i32,
    pub attach_intent_window_ticks: u64,
    pub bond_creation_energy_per_side_raw: i32,
    pub bond_creation_matter_per_side_raw: i32,
    pub bond_upkeep_energy_per_side_raw: i32,
    pub bond_upkeep_interval_ticks: u64,
    pub division_spawn_gap_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MechanicsConfigV2 {
    pub move_base_cost_raw: i32,
    pub move_per_unit_cost_raw: i32,
    pub move_max_distance_raw: i32,
    pub rotate_cost_raw: i32,
    pub thrust_base_cost_raw: i32,
    pub thrust_per_force_cost_raw: i32,
    pub thrust_max_force_raw: i32,
    pub emit_base_cost_raw: i32,
    pub emit_per_strength_cost_raw: i32,
    pub emit_max_strength_raw: i32,
    pub transfer_cost_raw: i32,
    pub hgt_exchange_cost_raw: i32,
    pub hgt_integrate_cost_raw: i32,
    pub hgt_contact_factor_raw: i32,
    pub partner_search_radius_raw: i32,
}

/// Additive v2 combat/defense configuration extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatConfigV2 {
    pub puncture_cost_raw: i64,
    pub puncture_damage_raw: i32,
    pub digest_cost_raw: i64,
    pub digest_max_dose_raw: i32,
    pub digest_damage_raw: i32,
    pub digest_energy_raw: i32,
    pub digest_heat_divisor: i32,
    pub digest_biomass_ratio: i32,
    pub reinforce_base_cost_raw: i32,
    pub reinforce_per_amount_cost_raw: i32,
    pub reinforce_max_amount_raw: i32,
    pub reinforce_duration_ticks: u64,
    pub toxin_excretion_base_cost_raw: i32,
    pub toxin_excretion_per_q_cost_raw: i32,
    pub toxin_excretion_max_raw: i32,
    pub toxin_damage_per_q_tick_raw: i32,
}

impl CombatConfigV2 {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if self.puncture_cost_raw < 0
            || self.digest_cost_raw < 0
            || self.puncture_damage_raw < 0
            || self.digest_max_dose_raw <= 0
            || self.digest_damage_raw < 0
            || self.digest_energy_raw < 0
            || self.digest_heat_divisor <= 0
            || self.digest_biomass_ratio < 0
            || self.reinforce_base_cost_raw < 0
            || self.reinforce_per_amount_cost_raw < 0
            || self.reinforce_max_amount_raw <= 0
            || self.reinforce_duration_ticks == 0
            || self.toxin_excretion_base_cost_raw < 0
            || self.toxin_excretion_per_q_cost_raw < 0
            || self.toxin_excretion_max_raw <= 0
            || self.toxin_damage_per_q_tick_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 combat config contains negative or zero-bounded values".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i64(self.puncture_cost_raw);
        enc.write_i32(self.puncture_damage_raw);
        enc.write_i64(self.digest_cost_raw);
        enc.write_i32(self.digest_max_dose_raw);
        enc.write_i32(self.digest_damage_raw);
        enc.write_i32(self.digest_energy_raw);
        enc.write_i32(self.digest_heat_divisor);
        enc.write_i32(self.digest_biomass_ratio);
        enc.write_i32(self.reinforce_base_cost_raw);
        enc.write_i32(self.reinforce_per_amount_cost_raw);
        enc.write_i32(self.reinforce_max_amount_raw);
        enc.write_u64(self.reinforce_duration_ticks);
        enc.write_i32(self.toxin_excretion_base_cost_raw);
        enc.write_i32(self.toxin_excretion_per_q_cost_raw);
        enc.write_i32(self.toxin_excretion_max_raw);
        enc.write_i32(self.toxin_damage_per_q_tick_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            puncture_cost_raw: dec.read_i64()?,
            puncture_damage_raw: dec.read_i32()?,
            digest_cost_raw: dec.read_i64()?,
            digest_max_dose_raw: dec.read_i32()?,
            digest_damage_raw: dec.read_i32()?,
            digest_energy_raw: dec.read_i32()?,
            digest_heat_divisor: dec.read_i32()?,
            digest_biomass_ratio: dec.read_i32()?,
            reinforce_base_cost_raw: dec.read_i32()?,
            reinforce_per_amount_cost_raw: dec.read_i32()?,
            reinforce_max_amount_raw: dec.read_i32()?,
            reinforce_duration_ticks: dec.read_u64()?,
            toxin_excretion_base_cost_raw: dec.read_i32()?,
            toxin_excretion_per_q_cost_raw: dec.read_i32()?,
            toxin_excretion_max_raw: dec.read_i32()?,
            toxin_damage_per_q_tick_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive v2 surface-identity receptor compatibility configuration extension.
/// Encoded only when non-default so legacy/default payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceConfigV2 {
    pub surface_sensor_radius_raw: i32,
    pub compatibility_enabled: bool,
    pub attach_min_similarity_raw: i32,
    pub exchange_min_similarity_raw: i32,
    pub puncture_min_similarity_raw: i32,
    pub digest_min_similarity_raw: i32,
}
impl SurfaceConfigV2 {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if self.surface_sensor_radius_raw <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 surface sensor radius must be positive".to_owned(),
            ));
        }
        for (name, value) in [
            ("attach", self.attach_min_similarity_raw),
            ("exchange", self.exchange_min_similarity_raw),
            ("puncture", self.puncture_min_similarity_raw),
            ("digest", self.digest_min_similarity_raw),
        ] {
            if !(0..=65_536).contains(&value) {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 surface {name} similarity threshold {value} out of Q16.16 [0,1]"
                )));
            }
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.surface_sensor_radius_raw);
        enc.write_bool(self.compatibility_enabled);
        enc.write_i32(self.attach_min_similarity_raw);
        enc.write_i32(self.exchange_min_similarity_raw);
        enc.write_i32(self.puncture_min_similarity_raw);
        enc.write_i32(self.digest_min_similarity_raw);
        Ok(())
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            surface_sensor_radius_raw: dec.read_i32()?,
            compatibility_enabled: dec.read_bool()?,
            attach_min_similarity_raw: dec.read_i32()?,
            exchange_min_similarity_raw: dec.read_i32()?,
            puncture_min_similarity_raw: dec.read_i32()?,
            digest_min_similarity_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}
/// Default kin relatedness threshold (`0.5` in Q16.16) used when a world
/// config payload has no extension v11 kin section.
pub const V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16: i32 = 32_768;

/// Default `KIN1` mutation retarget probability (`0.5%` in ppm) used when a
/// world config payload has no extension v11 kin section.
pub const V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM: u32 = 5_000;

/// Denominator for [`KinRecognitionConfigV2::mutation_probability_ppm`].
pub const V2_KIN_MUTATION_PROBABILITY_SCALE: u32 = 1_000_000;

/// Additive v2 kin-recognition configuration extension (ADR-0026, VIT-157).
///
/// Encoded as world-config extension version 11 only when the scheduler has a
/// non-default kin configuration; `None` keeps v1..v10 payloads byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KinRecognitionConfigV2 {
    /// Relatedness threshold in Q16.16 (`0..=65_536`), default `32_768`.
    pub relatedness_threshold_q16: i32,
    /// `KIN1` mutation retarget probability in ppm (`0..=1_000_000`),
    /// default `5_000`.
    pub mutation_probability_ppm: u32,
}

impl Default for KinRecognitionConfigV2 {
    fn default() -> Self {
        Self {
            relatedness_threshold_q16: V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
            mutation_probability_ppm: V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
        }
    }
}

impl KinRecognitionConfigV2 {
    /// True when both fields equal the legacy defaults.
    pub const fn is_default(&self) -> bool {
        self.relatedness_threshold_q16 == V2_DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16
            && self.mutation_probability_ppm == V2_DEFAULT_KIN_MUTATION_PROBABILITY_PPM
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if !(0..=65_536).contains(&self.relatedness_threshold_q16) {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 kin relatedness threshold {} out of Q16.16 [0,1]",
                self.relatedness_threshold_q16
            )));
        }
        if self.mutation_probability_ppm > V2_KIN_MUTATION_PROBABILITY_SCALE {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 kin mutation probability {} ppm exceeds {V2_KIN_MUTATION_PROBABILITY_SCALE}",
                self.mutation_probability_ppm
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.relatedness_threshold_q16);
        enc.write_u32(self.mutation_probability_ppm);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            relatedness_threshold_q16: dec.read_i32()?,
            mutation_probability_ppm: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffspringConfigV2 {
    pub mutation_enabled: bool,
    pub mutation_rate_ppm: u32,
    /// Additive VIT-111 extension: extra raw energy/heat charged per division
    /// per `1.0` genome copy fidelity. `None` means the legacy default and
    /// omits extension bytes.
    pub fidelity_cost_per_full_raw: Option<i64>,
}

/// Explicit diffusion/decay override for one chemical signal species.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalChannelRateV2 {
    pub diffusion_rate_raw: i32,
    pub decay_rate_raw: i32,
}

/// Additive v2 signaling configuration extension (encoded only when the
/// signaling configuration is non-legacy, so legacy snapshots keep their exact
/// canonical bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalingConfigV2 {
    /// Number of signal species `1..=16`.
    pub channel_count: u8,
    /// Per-species rate overrides in `0..channel_count` order.
    pub channel_rates: Vec<Option<SignalChannelRateV2>>,
    /// `EMIT` channel `0..16` -> species index or `V2_UNMAPPED_SIGNAL_ID`.
    pub emit_routes: Vec<u8>,
    /// `RECEIVE` slot `0..16` -> species index or `V2_UNMAPPED_SIGNAL_ID`.
    pub receive_slots: Vec<u8>,
}

impl SignalingConfigV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.channel_count == 0 || usize::from(self.channel_count) > V2_MAX_SIGNAL_CHANNELS {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel count must be in 1..=16".to_owned(),
            ));
        }
        if self.channel_rates.len() != usize::from(self.channel_count) {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel rate count mismatch".to_owned(),
            ));
        }
        for (index, rate) in self.channel_rates.iter().enumerate() {
            if let Some(rate) = rate {
                for (name, raw) in [
                    ("diffusion", rate.diffusion_rate_raw),
                    ("decay", rate.decay_rate_raw),
                ] {
                    if !(0..=65_536).contains(&raw) {
                        return Err(ProtocolError::InvalidPayload(format!(
                            "v2 signaling channel {index} {name} rate {raw} out of Q16.16 [0,1]"
                        )));
                    }
                }
            }
        }
        if self.emit_routes.len() != V2_SIGNAL_ID_COUNT
            || self.receive_slots.len() != V2_SIGNAL_ID_COUNT
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling route table length mismatch".to_owned(),
            ));
        }
        for (channel, &target) in self.emit_routes.iter().enumerate() {
            if target != V2_UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 signaling emit route {channel} target {target} out of range"
                )));
            }
        }
        for (slot, &target) in self.receive_slots.iter().enumerate() {
            if target != V2_UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 signaling receive slot {slot} target {target} out of range"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u8(self.channel_count);
        for rate in &self.channel_rates {
            match rate {
                Some(rate) => {
                    enc.write_option_tag(true);
                    enc.write_i32(rate.diffusion_rate_raw);
                    enc.write_i32(rate.decay_rate_raw);
                }
                None => enc.write_option_tag(false),
            }
        }
        enc.write_count_u32(self.emit_routes.len(), V2_SIGNAL_ID_COUNT, "signaling.emit")?;
        for &route in &self.emit_routes {
            enc.write_u8(route);
        }
        enc.write_count_u32(
            self.receive_slots.len(),
            V2_SIGNAL_ID_COUNT,
            "signaling.receive",
        )?;
        for &slot in &self.receive_slots {
            enc.write_u8(slot);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let channel_count = dec.read_u8()?;
        if channel_count == 0 || usize::from(channel_count) > V2_MAX_SIGNAL_CHANNELS {
            return Err(ProtocolError::InvalidPayload(
                "v2 signaling channel count must be in 1..=16".to_owned(),
            ));
        }
        let mut channel_rates = Vec::with_capacity(usize::from(channel_count));
        for _ in 0..channel_count {
            if dec.read_option_tag()? {
                channel_rates.push(Some(SignalChannelRateV2 {
                    diffusion_rate_raw: dec.read_i32()?,
                    decay_rate_raw: dec.read_i32()?,
                }));
            } else {
                channel_rates.push(None);
            }
        }
        let emit_count = dec.read_count_u32(V2_SIGNAL_ID_COUNT, "signaling.emit")?;
        let mut emit_routes = Vec::with_capacity(emit_count);
        for _ in 0..emit_count {
            emit_routes.push(dec.read_u8()?);
        }
        let receive_count = dec.read_count_u32(V2_SIGNAL_ID_COUNT, "signaling.receive")?;
        let mut receive_slots = Vec::with_capacity(receive_count);
        for _ in 0..receive_count {
            receive_slots.push(dec.read_u8()?);
        }
        let value = Self {
            channel_count,
            channel_rates,
            emit_routes,
            receive_slots,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive v2 conjugation/crossover configuration extension (VIT-112,
/// ADR-0017). Encoded only when non-default (extension version 7) so legacy
/// payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConjugationConfigV2 {
    pub enabled: bool,
    pub crossover_cost_raw: i32,
}

impl ConjugationConfigV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.crossover_cost_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 conjugation crossover cost must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_bool(self.enabled);
        enc.write_i32(self.crossover_cost_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            enabled: dec.read_bool()?,
            crossover_cost_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive v2 differentiation/epigenome-inheritance configuration extension
/// (VIT-110, ADR-0019). Encoded only when non-default (extension version 8)
/// so legacy payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DifferentiationConfigV2 {
    /// Epigenome inheritance mode: `0 = Reset`, `1 = Symmetric`,
    /// `2 = Asymmetric`.
    pub epigenome_inheritance: u8,
    /// Whether division prefers the cell's heading direction.
    pub oriented_division: bool,
    /// Raw energy/heat cost per inherited epigenome mark.
    pub inheritance_cost_per_mark_raw: i32,
    /// Child share of remaining division energy (Q16.16 `[0, 1]`).
    pub division_energy_child_share_q16: i32,
    /// Child share of free `N/F/D/X` matter pools (Q16.16 `[0, 1]`).
    pub division_matter_child_share_q16: i32,
}

impl DifferentiationConfigV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.epigenome_inheritance > 2 {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 epigenome inheritance mode {} out of range 0..=2",
                self.epigenome_inheritance
            )));
        }
        if self.inheritance_cost_per_mark_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 epigenome inheritance cost must be non-negative".to_owned(),
            ));
        }
        for (name, share) in [
            ("energy", self.division_energy_child_share_q16),
            ("matter", self.division_matter_child_share_q16),
        ] {
            if !(0..=65_536).contains(&share) {
                return Err(ProtocolError::InvalidPayload(format!(
                    "v2 division {name} child share {share} out of Q16.16 [0,1]"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u8(self.epigenome_inheritance);
        enc.write_bool(self.oriented_division);
        enc.write_i32(self.inheritance_cost_per_mark_raw);
        enc.write_i32(self.division_energy_child_share_q16);
        enc.write_i32(self.division_matter_child_share_q16);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            epigenome_inheritance: dec.read_u8()?,
            oriented_division: dec.read_bool()?,
            inheritance_cost_per_mark_raw: dec.read_i32()?,
            division_energy_child_share_q16: dec.read_i32()?,
            division_matter_child_share_q16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// ADR-0013 defaults for the VIT-89 pigment/photodamage fields used when
/// decoding legacy extension v9 payloads.
const V2_DEFAULT_PIGMENT_WARM_MAINT_RAW: i64 = 256;
const V2_DEFAULT_PIGMENT_COOL_MAINT_RAW: i64 = 256;
const V2_DEFAULT_PIGMENT_DARK_MAINT_RAW: i64 = 256;
const V2_DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16: i32 = 32_768;
const V2_DEFAULT_PIGMENT_DARK_SHADE_Q16: i32 = 9_830;
const V2_DEFAULT_PIGMENT_DARK_PROTECT_K_Q16: i32 = 16_384;
const V2_DEFAULT_PIGMENT_COOL_PROTECT_K_Q16: i32 = 16_384;
const V2_DEFAULT_PHOTO_SAFE_THRESHOLD_Q16: i32 = V2_Q16_ONE_RAW;
const V2_DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW: i64 = V2_Q16_ONE_RAW as i64 / 4;

/// Additive v2 functional phenotype/wall/pigment mechanics configuration
/// (VIT-87/VIT-89, ADR-0013). Encoded as extension version 9 when only wall
/// fields differ from defaults, version 10 when any pigment/photodamage field
/// differs, so legacy payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhenotypeMechanicsConfigV2 {
    pub version: u16,
    pub envelope_full_mass_q_raw: i64,
    pub envelope_build_rate_q16: i32,
    pub envelope_build_energy_per_full_raw: i64,
    pub envelope_maint_linear_raw: i64,
    pub envelope_maint_quadratic_raw: i64,
    pub envelope_decay_rate_q16: i32,
    pub envelope_protect_k_q16: i32,
    pub envelope_diffusion_penalty_k_q16: i32,
    pub pigment_warm_maint_raw: i64,
    pub pigment_cool_maint_raw: i64,
    pub pigment_dark_maint_raw: i64,
    pub pigment_warm_antenna_gain_q16: i32,
    pub pigment_dark_shade_q16: i32,
    pub pigment_dark_protect_k_q16: i32,
    pub pigment_cool_protect_k_q16: i32,
    pub photo_safe_threshold_q16: i32,
    pub photo_damage_per_excess_raw: i64,
}

impl PhenotypeMechanicsConfigV2 {
    /// True when any VIT-89 pigment/photodamage field differs from defaults.
    pub fn has_pigment_extension(&self) -> bool {
        self.pigment_warm_maint_raw != V2_DEFAULT_PIGMENT_WARM_MAINT_RAW
            || self.pigment_cool_maint_raw != V2_DEFAULT_PIGMENT_COOL_MAINT_RAW
            || self.pigment_dark_maint_raw != V2_DEFAULT_PIGMENT_DARK_MAINT_RAW
            || self.pigment_warm_antenna_gain_q16 != V2_DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16
            || self.pigment_dark_shade_q16 != V2_DEFAULT_PIGMENT_DARK_SHADE_Q16
            || self.pigment_dark_protect_k_q16 != V2_DEFAULT_PIGMENT_DARK_PROTECT_K_Q16
            || self.pigment_cool_protect_k_q16 != V2_DEFAULT_PIGMENT_COOL_PROTECT_K_Q16
            || self.photo_safe_threshold_q16 != V2_DEFAULT_PHOTO_SAFE_THRESHOLD_Q16
            || self.photo_damage_per_excess_raw != V2_DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW
    }

    fn legacy_defaults() -> Self {
        Self {
            version: 1,
            envelope_full_mass_q_raw: 0,
            envelope_build_rate_q16: 0,
            envelope_build_energy_per_full_raw: 0,
            envelope_maint_linear_raw: 0,
            envelope_maint_quadratic_raw: 0,
            envelope_decay_rate_q16: 0,
            envelope_protect_k_q16: 1,
            envelope_diffusion_penalty_k_q16: 0,
            pigment_warm_maint_raw: V2_DEFAULT_PIGMENT_WARM_MAINT_RAW,
            pigment_cool_maint_raw: V2_DEFAULT_PIGMENT_COOL_MAINT_RAW,
            pigment_dark_maint_raw: V2_DEFAULT_PIGMENT_DARK_MAINT_RAW,
            pigment_warm_antenna_gain_q16: V2_DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16,
            pigment_dark_shade_q16: V2_DEFAULT_PIGMENT_DARK_SHADE_Q16,
            pigment_dark_protect_k_q16: V2_DEFAULT_PIGMENT_DARK_PROTECT_K_Q16,
            pigment_cool_protect_k_q16: V2_DEFAULT_PIGMENT_COOL_PROTECT_K_Q16,
            photo_safe_threshold_q16: V2_DEFAULT_PHOTO_SAFE_THRESHOLD_Q16,
            photo_damage_per_excess_raw: V2_DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW,
        }
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.version != 1 {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 phenotype config version {} is not supported",
                self.version
            )));
        }
        if self.envelope_full_mass_q_raw < 0
            || self.envelope_build_energy_per_full_raw < 0
            || self.envelope_maint_linear_raw < 0
            || self.envelope_maint_quadratic_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype wall costs/mass must be non-negative".to_owned(),
            ));
        }
        if !(0..=V2_Q16_ONE_RAW).contains(&self.envelope_build_rate_q16)
            || !(0..=V2_Q16_ONE_RAW).contains(&self.envelope_decay_rate_q16)
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype build/decay rates must be within Q16.16 [0, 1]".to_owned(),
            ));
        }
        if self.envelope_protect_k_q16 <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype protect K must be positive".to_owned(),
            ));
        }
        if !(0..V2_Q16_ONE_RAW).contains(&self.envelope_diffusion_penalty_k_q16) {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype diffusion penalty must be within Q16.16 [0, 1)".to_owned(),
            ));
        }
        if self.pigment_warm_maint_raw < 0
            || self.pigment_cool_maint_raw < 0
            || self.pigment_dark_maint_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 pigment maintenance costs must be non-negative".to_owned(),
            ));
        }
        if self.pigment_warm_antenna_gain_q16 < 0 || self.pigment_dark_shade_q16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 pigment antenna gain and shading must be non-negative".to_owned(),
            ));
        }
        if self.pigment_dark_protect_k_q16 <= 0 || self.pigment_cool_protect_k_q16 <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 pigment protection K values must be positive".to_owned(),
            ));
        }
        if !(0..=V2_Q16_ONE_RAW).contains(&self.photo_safe_threshold_q16) {
            return Err(ProtocolError::InvalidPayload(
                "v2 photo safe threshold must be within Q16.16 [0, 1]".to_owned(),
            ));
        }
        if self.photo_damage_per_excess_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 photo damage per excess must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    /// Legacy v9 layout (wall fields only).
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.version);
        enc.write_i64(self.envelope_full_mass_q_raw);
        enc.write_i32(self.envelope_build_rate_q16);
        enc.write_i64(self.envelope_build_energy_per_full_raw);
        enc.write_i64(self.envelope_maint_linear_raw);
        enc.write_i64(self.envelope_maint_quadratic_raw);
        enc.write_i32(self.envelope_decay_rate_q16);
        enc.write_i32(self.envelope_protect_k_q16);
        enc.write_i32(self.envelope_diffusion_penalty_k_q16);
        Ok(())
    }

    /// Extended v10 layout (wall + VIT-89 pigment/photodamage fields).
    pub(crate) fn encode_into_extended(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.encode_into(enc)?;
        enc.write_i64(self.pigment_warm_maint_raw);
        enc.write_i64(self.pigment_cool_maint_raw);
        enc.write_i64(self.pigment_dark_maint_raw);
        enc.write_i32(self.pigment_warm_antenna_gain_q16);
        enc.write_i32(self.pigment_dark_shade_q16);
        enc.write_i32(self.pigment_dark_protect_k_q16);
        enc.write_i32(self.pigment_cool_protect_k_q16);
        enc.write_i32(self.photo_safe_threshold_q16);
        enc.write_i64(self.photo_damage_per_excess_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            version: dec.read_u16()?,
            envelope_full_mass_q_raw: dec.read_i64()?,
            envelope_build_rate_q16: dec.read_i32()?,
            envelope_build_energy_per_full_raw: dec.read_i64()?,
            envelope_maint_linear_raw: dec.read_i64()?,
            envelope_maint_quadratic_raw: dec.read_i64()?,
            envelope_decay_rate_q16: dec.read_i32()?,
            envelope_protect_k_q16: dec.read_i32()?,
            envelope_diffusion_penalty_k_q16: dec.read_i32()?,
            ..Self::legacy_defaults()
        };
        value.validate()?;
        Ok(value)
    }

    pub(crate) fn decode_from_extended(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let mut value = Self::decode_from(dec)?;
        value.pigment_warm_maint_raw = dec.read_i64()?;
        value.pigment_cool_maint_raw = dec.read_i64()?;
        value.pigment_dark_maint_raw = dec.read_i64()?;
        value.pigment_warm_antenna_gain_q16 = dec.read_i32()?;
        value.pigment_dark_shade_q16 = dec.read_i32()?;
        value.pigment_dark_protect_k_q16 = dec.read_i32()?;
        value.pigment_cool_protect_k_q16 = dec.read_i32()?;
        value.photo_safe_threshold_q16 = dec.read_i32()?;
        value.photo_damage_per_excess_raw = dec.read_i64()?;
        value.validate()?;
        Ok(value)
    }
}

/// Complete v2 world/simulation configuration section (kind `WorldConfig`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldConfigV2 {
    /// Side of the physical territory in original world units (one by default).
    pub territory_side: u8,
    pub world_id: WorldId,
    pub isa_version: u32,
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub determinism_profile: String,
    pub geometry: WorldGeometryV2,
    pub seed: u64,
    pub initial_cells: u32,
    pub max_cells: u32,
    pub initial_spacing_raw: i32,
    pub light_uniform_raw: i32,
    pub light_gradient_raw_per_cell: i32,
    pub light_gradient: Option<LightGradientV2>,
    pub light_cycle: Option<LightCycleV2>,
    pub nutrients_uniform_raw: i32,
    pub nutrient_patches: Option<NutrientPatchPatternV2>,
    pub toxins_uniform_raw: i32,
    pub temperature_uniform_raw: i32,
    pub initial_fuel_raw_per_cell: i64,
    pub initial_detritus_raw_per_cell: i64,
    pub chemistry: ChemistryConfigV2,
    pub cadence: CadenceConfigV2,
    pub cell: CellConfigV2,
    pub metabolism: MetabolismConfigV2,
    pub vm: VmConfigV2,
    pub physics: PhysicsConfigV2,
    pub morphogenesis: MorphogenesisConfigV2,
    pub mechanics: MechanicsConfigV2,
    pub offspring: OffspringConfigV2,
    pub metrics_max_rows: Option<u64>,
    /// Optional additive signaling extension; `None` is the legacy
    /// single-channel configuration and omits the trailing extension bytes.
    pub signaling: Option<SignalingConfigV2>,
    /// Optional additive combat/defense configuration extension. `None`
    /// means the default combat configuration and omits extension bytes.
    pub combat: Option<CombatConfigV2>,
    /// Optional additive surface-identity/compatibility configuration
    /// extension; `None` means the default surface configuration.
    pub surface: Option<SurfaceConfigV2>,
    /// Optional additive bond-mediated neural transmission configuration;
    /// `None` means the disabled legacy default.
    pub transmission: Option<TransmissionConfigV2>,
    /// Optional additive abiotic configuration (VIT-113); `None` means the
    /// neutral default.
    pub abiotic: Option<AbioticConfigV2>,
    /// Optional additive conjugation/crossover configuration (VIT-112,
    /// ADR-0017); `None` means the disabled legacy default.
    pub conjugation: Option<ConjugationConfigV2>,
    /// Optional additive differentiation/epigenome-inheritance configuration
    /// (VIT-110, ADR-0019); `None` means the legacy default.
    pub differentiation: Option<DifferentiationConfigV2>,
    /// Optional additive functional phenotype/wall mechanics configuration
    /// (VIT-87, ADR-0013); `None` means the legacy default config.
    pub phenotype: Option<PhenotypeMechanicsConfigV2>,
    /// Optional additive kin-recognition configuration (ADR-0026, VIT-157);
    /// `None` means the legacy defaults (`32768` threshold, `5000` ppm).
    pub kin: Option<KinRecognitionConfigV2>,
    pub gas_cycle: Option<GasCycleConfigV2>,
}
// VIT-113 abiotic extension note: older v2 payloads omit trailing bytes.

impl WorldConfigV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::WorldConfig
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.world_id.as_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.determinism_profile.len() > V2_MAX_STRING_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "determinism_profile",
                actual: self.determinism_profile.len() as u64,
                limit: V2_MAX_STRING_BYTES as u64,
            });
        }
        if !matches!(self.territory_side, 1 | 3 | 5 | 7)
            || !self
                .geometry
                .width_cells
                .is_multiple_of(u32::from(self.territory_side))
            || !self
                .geometry
                .height_cells
                .is_multiple_of(u32::from(self.territory_side))
        {
            return Err(ProtocolError::InvalidPayload(
                "invalid territory geometry".into(),
            ));
        }
        if self.gas_cycle.is_some()
            != matches!(
                self.ruleset_version,
                GAS_CYCLE_RULESET
                    | PHOTOOXIDATION_RULESET
                    | SEASONAL_ECOLOGY_RULESET
                    | LIVING_MEMBRANE_RULESET
                    | STRAITS_RULESET
                    | WOUND_CLOSURE_RULESET
                    | OBSTACLE_CONTACT_RULESET
                    | CIRCULATION_RULESET
                    | TOXIN_RESPIRATION_RULESET
            )
        {
            return Err(ProtocolError::InvalidPayload(
                "gas cycle extension and ruleset must agree".into(),
            ));
        }
        if let Some(gas) = self.gas_cycle {
            for p in [gas.oxygen_patches, gas.carbon_dioxide_patches]
                .into_iter()
                .flatten()
            {
                if !(1..=MAX_GAS_PATCHES).contains(&p.count)
                    || !(1..=i32::MAX as u32).contains(&p.radius)
                    || p.inside_raw < 0
                    || p.outside_raw < 0
                {
                    return Err(ProtocolError::InvalidPayload("invalid gas patch".into()));
                }
            }
        }
        if self.geometry.width_cells == 0
            || self.geometry.height_cells == 0
            || self.geometry.chunk_size == 0
            || self.cadence.base_hz == 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 world config contains zero dimensions/rates".to_owned(),
            ));
        }
        if self.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
            || self.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 chemistry config channel count mismatch".to_owned(),
            ));
        }
        if self.vm.costs.len() != V2_VM_COST_COUNT {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm config opcode cost count mismatch".to_owned(),
            ));
        }
        if let Some(gradient) = self.light_gradient
            && gradient.axis > 1
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 light gradient axis must be 0 or 1".to_owned(),
            ));
        }
        if let Some(signaling) = &self.signaling {
            signaling.validate()?;
        }
        if let Some(combat) = &self.combat {
            combat.validate()?;
        }
        if let Some(surface) = &self.surface {
            surface.validate()?;
        }
        if let Some(transmission) = &self.transmission {
            transmission.validate()?;
        }
        if let Some(abiotic) = &self.abiotic {
            abiotic.validate()?;
        }
        if let Some(conjugation) = &self.conjugation {
            conjugation.validate()?;
        }
        if let Some(differentiation) = &self.differentiation {
            differentiation.validate()?;
        }
        if let Some(phenotype) = &self.phenotype {
            phenotype.validate()?;
        }
        if let Some(kin) = &self.kin {
            kin.validate()?;
        }
        if let Some(cost) = self.offspring.fidelity_cost_per_full_raw
            && cost < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 offspring fidelity cost must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.encode_payload_with_layout(true)
    }

    /// Canonical logical value for StateRootHash v2: identical to the v2
    /// `WorldConfig` payload except that the placement-only
    /// `geometry.chunk_size` field is omitted (ADR-0022).
    pub(crate) fn encode_state_root_v2_value(&self) -> Result<Vec<u8>, ProtocolError> {
        self.encode_payload_with_layout(false)
    }

    fn encode_payload_with_layout(
        &self,
        include_chunk_size: bool,
    ) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(512);
        write_version(&mut enc);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u32(self.isa_version);
        enc.write_u32(self.ruleset_version);
        enc.write_digest(&self.ruleset_hash);
        enc.write_str_u32(
            &self.determinism_profile,
            V2_MAX_STRING_BYTES,
            "determinism_profile",
        )?;
        enc.write_u32(self.geometry.width_cells);
        enc.write_u32(self.geometry.height_cells);
        enc.write_i32(self.geometry.cell_size_raw);
        if include_chunk_size {
            enc.write_u32(self.geometry.chunk_size);
        }
        enc.write_bool(self.geometry.boundary_toroidal);
        enc.write_i32(self.geometry.spatial_cell_size_raw);
        enc.write_u64(self.seed);
        enc.write_u32(self.initial_cells);
        enc.write_u32(self.max_cells);
        enc.write_i32(self.initial_spacing_raw);
        enc.write_i32(self.light_uniform_raw);
        enc.write_i32(self.light_gradient_raw_per_cell);
        match self.light_gradient {
            Some(g) => {
                enc.write_option_tag(true);
                enc.write_i32(g.min_raw);
                enc.write_i32(g.max_raw);
                enc.write_u8(g.axis);
            }
            None => enc.write_option_tag(false),
        }
        match self.light_cycle {
            Some(c) => {
                enc.write_option_tag(true);
                enc.write_u64(c.period_ticks);
                enc.write_u64(c.on_ticks);
                enc.write_i32(c.on_level_raw);
                enc.write_i32(c.off_level_raw);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_i32(self.nutrients_uniform_raw);
        match self.nutrient_patches {
            Some(p) => {
                enc.write_option_tag(true);
                enc.write_u64(p.seed);
                enc.write_u32(p.count);
                enc.write_u32(p.radius);
                enc.write_i32(p.inside_raw);
                enc.write_i32(p.outside_raw);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_i32(self.toxins_uniform_raw);
        enc.write_i32(self.temperature_uniform_raw);
        enc.write_i64(self.initial_fuel_raw_per_cell);
        enc.write_i64(self.initial_detritus_raw_per_cell);
        write_i32_vec(
            &mut enc,
            &self.chemistry.diffusion_rates_raw,
            "chemistry.diffusion",
        )?;
        write_i32_vec(&mut enc, &self.chemistry.decay_rates_raw, "chemistry.decay")?;
        enc.write_i32(self.chemistry.advection_strength_raw);
        let cadence = &self.cadence;
        enc.write_u32(cadence.base_hz);
        enc.write_u32(cadence.environment_hz);
        enc.write_u32(cadence.perception_hz);
        enc.write_u32(cadence.genevm_hz);
        enc.write_u32(cadence.metabolism_hz);
        enc.write_u32(cadence.physics_hz);
        enc.write_u32(cadence.evolution_hz);
        enc.write_u32(cadence.statistics_hz);
        let cell = &self.cell;
        enc.write_i32(cell.initial_energy_raw);
        enc.write_i32(cell.initial_biomass_raw);
        enc.write_i32(cell.initial_membrane_raw);
        enc.write_i32(cell.default_radius_raw);
        enc.write_i32(cell.maintenance_cost_raw);
        enc.write_i32(cell.replication_copy_base_cost_raw);
        enc.write_i32(cell.replication_copy_cost_per_instruction_raw);
        enc.write_i32(cell.replication_min_energy_raw);
        enc.write_i32(cell.replication_min_biomass_raw);
        enc.write_i32(cell.replication_min_membrane_raw);
        enc.write_i32(cell.replication_reserve_biomass_raw);
        enc.write_i32(cell.replication_reserve_membrane_raw);
        enc.write_u32(cell.replication_min_instructions);
        enc.write_u32(cell.replication_max_instructions);
        enc.write_u32(cell.replication_duration_instruction_divisor);
        enc.write_u32(cell.replication_duration_factor);
        enc.write_u64(cell.replication_timeout_ticks);
        enc.write_i32(cell.division_cost_raw);
        enc.write_i32(cell.min_daughter_energy_raw);
        enc.write_i32(cell.max_membrane_integrity_raw);
        enc.write_i32(cell.max_damage_raw);
        enc.write_i32(cell.repair_cost_per_unit_raw);
        let m = &self.metabolism;
        enc.write_i64(m.max_energy_raw);
        enc.write_i64(m.max_nutrients_raw);
        enc.write_i64(m.max_fuel_raw);
        enc.write_i64(m.max_biomass_raw);
        enc.write_i64(m.max_membrane_raw);
        enc.write_i64(m.max_detritus_raw);
        enc.write_i64(m.max_toxin_raw);
        enc.write_i64(m.start_energy_raw);
        enc.write_i64(m.start_nutrients_raw);
        enc.write_i64(m.start_fuel_raw);
        enc.write_i64(m.start_biomass_raw);
        enc.write_i64(m.start_membrane_raw);
        enc.write_i64(m.start_detritus_raw);
        enc.write_i64(m.start_toxin_raw);
        let vm = &self.vm;
        enc.write_u32(vm.instructions_per_tick);
        enc.write_u32(vm.max_actions_per_tick);
        enc.write_i32(vm.gene_activation_base_cost);
        enc.write_i32(vm.fault_cost);
        write_i32_vec(&mut enc, &vm.costs, "vm.costs")?;
        enc.write_u32(vm.trace_capacity);
        encode_physics_config(&mut enc, &self.physics);
        let morph = &self.morphogenesis;
        enc.write_u16(morph.version);
        encode_physics_config(&mut enc, &morph.physics);
        enc.write_i32(morph.attach_max_distance_factor_raw);
        enc.write_u64(morph.attach_intent_window_ticks);
        enc.write_i32(morph.bond_creation_energy_per_side_raw);
        enc.write_i32(morph.bond_creation_matter_per_side_raw);
        enc.write_i32(morph.bond_upkeep_energy_per_side_raw);
        enc.write_u64(morph.bond_upkeep_interval_ticks);
        enc.write_i32(morph.division_spawn_gap_raw);
        let mech = &self.mechanics;
        enc.write_i32(mech.move_base_cost_raw);
        enc.write_i32(mech.move_per_unit_cost_raw);
        enc.write_i32(mech.move_max_distance_raw);
        enc.write_i32(mech.rotate_cost_raw);
        enc.write_i32(mech.thrust_base_cost_raw);
        enc.write_i32(mech.thrust_per_force_cost_raw);
        enc.write_i32(mech.thrust_max_force_raw);
        enc.write_i32(mech.emit_base_cost_raw);
        enc.write_i32(mech.emit_per_strength_cost_raw);
        enc.write_i32(mech.emit_max_strength_raw);
        enc.write_i32(mech.transfer_cost_raw);
        enc.write_i32(mech.hgt_exchange_cost_raw);
        enc.write_i32(mech.hgt_integrate_cost_raw);
        enc.write_i32(mech.hgt_contact_factor_raw);
        enc.write_i32(mech.partner_search_radius_raw);
        enc.write_bool(self.offspring.mutation_enabled);
        enc.write_u32(self.offspring.mutation_rate_ppm);
        write_opt_u64(&mut enc, self.metrics_max_rows);
        if self.territory_side != 1 {
            enc.write_u8(TERRITORY_EXTENSION);
            enc.write_u8(self.territory_side);
        }
        if self.kin.is_some() || self.gas_cycle.is_some() {
            // v12 reuses the v11 envelope, even without kin overrides.
            encode_extended_config(self, &mut enc)?;
        } else if let Some(phenotype) = &self.phenotype {
            // Additive extension v9/v10: all existing optional sections +
            // VIT-111 offspring fidelity cost + VIT-112 conjugation + VIT-110
            // differentiation configuration + VIT-87 phenotype mechanics;
            // v10 appends the VIT-89 pigment/photodamage coefficients.
            let extended = phenotype.has_pigment_extension();
            enc.write_u8(if extended { 10 } else { 9 });
            for option in [
                self.signaling.is_some(),
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(signaling) = &self.signaling {
                signaling.encode_into(&mut enc)?;
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            match self.offspring.fidelity_cost_per_full_raw {
                Some(cost) => {
                    enc.write_u8(1);
                    enc.write_i64(cost);
                }
                None => enc.write_u8(0),
            }
            match &self.conjugation {
                Some(conjugation) => {
                    enc.write_u8(1);
                    conjugation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.differentiation {
                Some(differentiation) => {
                    enc.write_u8(1);
                    differentiation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            if extended {
                phenotype.encode_into_extended(&mut enc)?;
            } else {
                phenotype.encode_into(&mut enc)?;
            }
        } else if let Some(differentiation) = &self.differentiation {
            // Additive extension v8: all existing optional sections + VIT-111
            // offspring fidelity cost + VIT-112 conjugation + VIT-110
            // differentiation configuration.
            enc.write_u8(8);
            for option in [
                self.signaling.is_some(),
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(signaling) = &self.signaling {
                signaling.encode_into(&mut enc)?;
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            match self.offspring.fidelity_cost_per_full_raw {
                Some(cost) => {
                    enc.write_u8(1);
                    enc.write_i64(cost);
                }
                None => enc.write_u8(0),
            }
            match &self.conjugation {
                Some(conjugation) => {
                    enc.write_u8(1);
                    conjugation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            differentiation.encode_into(&mut enc)?;
        } else if let Some(conjugation) = &self.conjugation {
            // Additive extension v7: all existing optional sections + VIT-111
            // offspring fidelity cost + VIT-112 conjugation configuration.
            enc.write_u8(7);
            for option in [
                self.signaling.is_some(),
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(signaling) = &self.signaling {
                signaling.encode_into(&mut enc)?;
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            match self.offspring.fidelity_cost_per_full_raw {
                Some(cost) => {
                    enc.write_u8(1);
                    enc.write_i64(cost);
                }
                None => enc.write_u8(0),
            }
            conjugation.encode_into(&mut enc)?;
        } else if let Some(fidelity_cost) = self.offspring.fidelity_cost_per_full_raw {
            // Additive extension v6: all existing optional sections + the
            // VIT-111 offspring copy-fidelity cost coefficient.
            enc.write_u8(6);
            match &self.signaling {
                Some(signaling) => {
                    enc.write_u8(1);
                    signaling.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.combat {
                Some(combat) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.surface {
                Some(surface) => {
                    enc.write_u8(1);
                    surface.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.transmission {
                Some(transmission) => {
                    enc.write_u8(1);
                    transmission.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.abiotic {
                Some(abiotic) => {
                    enc.write_u8(1);
                    abiotic.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            enc.write_u8(1);
            enc.write_i64(fidelity_cost);
        } else if let Some(abiotic) = &self.abiotic {
            // Additive extension v5: optional signaling/combat/surface/
            // transmission + abiotic config.
            enc.write_u8(5);
            match &self.signaling {
                Some(signaling) => {
                    enc.write_u8(1);
                    signaling.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.combat {
                Some(combat) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.surface {
                Some(surface) => {
                    enc.write_u8(1);
                    surface.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.transmission {
                Some(transmission) => {
                    enc.write_u8(1);
                    transmission.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            abiotic.encode_into(&mut enc)?;
        } else {
            match (
                &self.signaling,
                &self.combat,
                &self.surface,
                &self.transmission,
            ) {
                (signaling, combat, surface, Some(transmission)) => {
                    // Additive extension v4: optional signaling/combat/surface +
                    // bond-mediated transmission config.
                    enc.write_u8(4);
                    match signaling {
                        Some(signaling) => {
                            enc.write_u8(1);
                            signaling.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    match combat {
                        Some(combat) => {
                            enc.write_u8(1);
                            combat.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    match surface {
                        Some(surface) => {
                            enc.write_u8(1);
                            surface.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    transmission.encode_into(&mut enc)?;
                }
                (Some(signaling), None, None, None) => {
                    // Additive extension v1: signaling config only. Legacy
                    // (`None`, `None`, `None`, `None`) payloads remain byte-identical to v2.
                    enc.write_u8(1);
                    signaling.encode_into(&mut enc)?;
                }
                (signaling, Some(combat), None, None) => {
                    // Additive extension v2: optional signaling + combat config.
                    enc.write_u8(2);
                    match signaling {
                        Some(signaling) => {
                            enc.write_u8(1);
                            signaling.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    combat.encode_into(&mut enc)?;
                }
                (signaling, combat, Some(surface), None) => {
                    // Additive extension v3: optional signaling + combat + surface.
                    enc.write_u8(3);
                    match signaling {
                        Some(signaling) => {
                            enc.write_u8(1);
                            signaling.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    match combat {
                        Some(combat) => {
                            enc.write_u8(1);
                            combat.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    surface.encode_into(&mut enc)?;
                }
                (None, None, None, None) => {}
            }
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let mut wb = [0u8; 16];
        wb.copy_from_slice(dec.read_bytes(16)?);
        let world_id = WorldId::from_bytes(wb);
        let isa_version = dec.read_u32()?;
        let ruleset_version = dec.read_u32()?;
        let ruleset_hash = dec.read_digest()?;
        let determinism_profile =
            dec.read_string_u32(V2_MAX_STRING_BYTES, "determinism_profile")?;
        let geometry = WorldGeometryV2 {
            width_cells: dec.read_u32()?,
            height_cells: dec.read_u32()?,
            cell_size_raw: dec.read_i32()?,
            chunk_size: dec.read_u32()?,
            boundary_toroidal: dec.read_bool()?,
            spatial_cell_size_raw: dec.read_i32()?,
        };
        let seed = dec.read_u64()?;
        let initial_cells = dec.read_u32()?;
        let max_cells = dec.read_u32()?;
        let initial_spacing_raw = dec.read_i32()?;
        let light_uniform_raw = dec.read_i32()?;
        let light_gradient_raw_per_cell = dec.read_i32()?;
        let light_gradient = if dec.read_option_tag()? {
            Some(LightGradientV2 {
                min_raw: dec.read_i32()?,
                max_raw: dec.read_i32()?,
                axis: dec.read_u8()?,
            })
        } else {
            None
        };
        let light_cycle = if dec.read_option_tag()? {
            Some(LightCycleV2 {
                period_ticks: dec.read_u64()?,
                on_ticks: dec.read_u64()?,
                on_level_raw: dec.read_i32()?,
                off_level_raw: dec.read_i32()?,
            })
        } else {
            None
        };
        let nutrients_uniform_raw = dec.read_i32()?;
        let nutrient_patches = if dec.read_option_tag()? {
            Some(NutrientPatchPatternV2 {
                seed: dec.read_u64()?,
                count: dec.read_u32()?,
                radius: dec.read_u32()?,
                inside_raw: dec.read_i32()?,
                outside_raw: dec.read_i32()?,
            })
        } else {
            None
        };
        let toxins_uniform_raw = dec.read_i32()?;
        let temperature_uniform_raw = dec.read_i32()?;
        let initial_fuel_raw_per_cell = dec.read_i64()?;
        let initial_detritus_raw_per_cell = dec.read_i64()?;
        let chemistry = ChemistryConfigV2 {
            diffusion_rates_raw: read_i32_vec(
                &mut dec,
                V2_FIELD_CHANNEL_COUNT,
                "chemistry.diffusion",
            )?,
            decay_rates_raw: read_i32_vec(&mut dec, V2_FIELD_CHANNEL_COUNT, "chemistry.decay")?,
            advection_strength_raw: dec.read_i32()?,
        };
        let cadence = CadenceConfigV2 {
            base_hz: dec.read_u32()?,
            environment_hz: dec.read_u32()?,
            perception_hz: dec.read_u32()?,
            genevm_hz: dec.read_u32()?,
            metabolism_hz: dec.read_u32()?,
            physics_hz: dec.read_u32()?,
            evolution_hz: dec.read_u32()?,
            statistics_hz: dec.read_u32()?,
        };
        let cell = CellConfigV2 {
            initial_energy_raw: dec.read_i32()?,
            initial_biomass_raw: dec.read_i32()?,
            initial_membrane_raw: dec.read_i32()?,
            default_radius_raw: dec.read_i32()?,
            maintenance_cost_raw: dec.read_i32()?,
            replication_copy_base_cost_raw: dec.read_i32()?,
            replication_copy_cost_per_instruction_raw: dec.read_i32()?,
            replication_min_energy_raw: dec.read_i32()?,
            replication_min_biomass_raw: dec.read_i32()?,
            replication_min_membrane_raw: dec.read_i32()?,
            replication_reserve_biomass_raw: dec.read_i32()?,
            replication_reserve_membrane_raw: dec.read_i32()?,
            replication_min_instructions: dec.read_u32()?,
            replication_max_instructions: dec.read_u32()?,
            replication_duration_instruction_divisor: dec.read_u32()?,
            replication_duration_factor: dec.read_u32()?,
            replication_timeout_ticks: dec.read_u64()?,
            division_cost_raw: dec.read_i32()?,
            min_daughter_energy_raw: dec.read_i32()?,
            max_membrane_integrity_raw: dec.read_i32()?,
            max_damage_raw: dec.read_i32()?,
            repair_cost_per_unit_raw: dec.read_i32()?,
        };
        let metabolism = MetabolismConfigV2 {
            max_energy_raw: dec.read_i64()?,
            max_nutrients_raw: dec.read_i64()?,
            max_fuel_raw: dec.read_i64()?,
            max_biomass_raw: dec.read_i64()?,
            max_membrane_raw: dec.read_i64()?,
            max_detritus_raw: dec.read_i64()?,
            max_toxin_raw: dec.read_i64()?,
            start_energy_raw: dec.read_i64()?,
            start_nutrients_raw: dec.read_i64()?,
            start_fuel_raw: dec.read_i64()?,
            start_biomass_raw: dec.read_i64()?,
            start_membrane_raw: dec.read_i64()?,
            start_detritus_raw: dec.read_i64()?,
            start_toxin_raw: dec.read_i64()?,
        };
        let vm = VmConfigV2 {
            instructions_per_tick: dec.read_u32()?,
            max_actions_per_tick: dec.read_u32()?,
            gene_activation_base_cost: dec.read_i32()?,
            fault_cost: dec.read_i32()?,
            costs: read_i32_vec(&mut dec, V2_VM_COST_COUNT, "vm.costs")?,
            trace_capacity: dec.read_u32()?,
        };
        let physics = decode_physics_config(&mut dec)?;
        let morphogenesis = MorphogenesisConfigV2 {
            version: dec.read_u16()?,
            physics: decode_physics_config(&mut dec)?,
            attach_max_distance_factor_raw: dec.read_i32()?,
            attach_intent_window_ticks: dec.read_u64()?,
            bond_creation_energy_per_side_raw: dec.read_i32()?,
            bond_creation_matter_per_side_raw: dec.read_i32()?,
            bond_upkeep_energy_per_side_raw: dec.read_i32()?,
            bond_upkeep_interval_ticks: dec.read_u64()?,
            division_spawn_gap_raw: dec.read_i32()?,
        };
        let mechanics = MechanicsConfigV2 {
            move_base_cost_raw: dec.read_i32()?,
            move_per_unit_cost_raw: dec.read_i32()?,
            move_max_distance_raw: dec.read_i32()?,
            rotate_cost_raw: dec.read_i32()?,
            thrust_base_cost_raw: dec.read_i32()?,
            thrust_per_force_cost_raw: dec.read_i32()?,
            thrust_max_force_raw: dec.read_i32()?,
            emit_base_cost_raw: dec.read_i32()?,
            emit_per_strength_cost_raw: dec.read_i32()?,
            emit_max_strength_raw: dec.read_i32()?,
            transfer_cost_raw: dec.read_i32()?,
            hgt_exchange_cost_raw: dec.read_i32()?,
            hgt_integrate_cost_raw: dec.read_i32()?,
            hgt_contact_factor_raw: dec.read_i32()?,
            partner_search_radius_raw: dec.read_i32()?,
        };
        let mut offspring = OffspringConfigV2 {
            mutation_enabled: dec.read_bool()?,
            mutation_rate_ppm: dec.read_u32()?,
            fidelity_cost_per_full_raw: None,
        };
        let metrics_max_rows = read_opt_u64(&mut dec)?;
        let territory_side = if bytes.get(dec.position()) == Some(&TERRITORY_EXTENSION) {
            dec.read_u8()?;
            let side = dec.read_u8()?;
            if !matches!(side, 3 | 5 | 7) {
                return Err(ProtocolError::InvalidPayload(
                    "invalid territory extension".into(),
                ));
            }
            side
        } else {
            1
        };
        let mut abiotic = None;
        let mut conjugation = None;
        let mut differentiation = None;
        let mut phenotype = None;
        let mut kin = None;
        let mut gas_cycle = None;
        let (signaling, combat, surface, transmission) = if dec.remaining() > 0 {
            let extension_version = dec.read_u8()?;
            if extension_version == 0 {
                // Preserve strict trailing-byte rejection for legacy/unknown
                // payload padding (zero is never a valid extension marker).
                return Err(ProtocolError::TrailingBytes(dec.remaining() + 1));
            }
            match extension_version {
                1 => (
                    Some(SignalingConfigV2::decode_from(&mut dec)?),
                    None,
                    None,
                    None,
                ),
                2 => {
                    let has_signaling = match dec.read_u8()? {
                        0 => false,
                        1 => true,
                        _ => {
                            return Err(ProtocolError::InvalidPayload(
                                "v2 world config extension 2 signaling flag must be 0 or 1"
                                    .to_owned(),
                            ));
                        }
                    };
                    let signaling = if has_signaling {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = Some(CombatConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, None, None)
                }
                3 => {
                    let has_signaling = match dec.read_u8()? {
                        0 => false,
                        1 => true,
                        _ => {
                            return Err(ProtocolError::InvalidPayload(
                                "v2 world config extension 3 signaling flag must be 0 or 1"
                                    .to_owned(),
                            ));
                        }
                    };
                    let signaling = if has_signaling {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let has_combat = match dec.read_u8()? {
                        0 => false,
                        1 => true,
                        _ => {
                            return Err(ProtocolError::InvalidPayload(
                                "v2 world config extension 3 combat flag must be 0 or 1".to_owned(),
                            ));
                        }
                    };
                    let combat = if has_combat {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = Some(SurfaceConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, surface, None)
                }
                4 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 world config extension 4 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    let has_signaling = read_flag(&mut dec, "signaling")?;
                    let signaling = if has_signaling {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let has_combat = read_flag(&mut dec, "combat")?;
                    let combat = if has_combat {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let has_surface = read_flag(&mut dec, "surface")?;
                    let surface = if has_surface {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = Some(TransmissionConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, surface, transmission)
                }
                5 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 world config extension 5 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    let signaling = if read_flag(&mut dec, "signaling")? {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if read_flag(&mut dec, "combat")? {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if read_flag(&mut dec, "surface")? {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if read_flag(&mut dec, "transmission")? {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, surface, transmission)
                }
                6 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 world config extension 6 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    let signaling = if read_flag(&mut dec, "signaling")? {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if read_flag(&mut dec, "combat")? {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if read_flag(&mut dec, "surface")? {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if read_flag(&mut dec, "transmission")? {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "offspring_fidelity")? {
                        offspring.fidelity_cost_per_full_raw = Some(dec.read_i64()?);
                    }
                    (signaling, combat, surface, transmission)
                }
                7 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 world config extension 7 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    let signaling = if read_flag(&mut dec, "signaling")? {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if read_flag(&mut dec, "combat")? {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if read_flag(&mut dec, "surface")? {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if read_flag(&mut dec, "transmission")? {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "offspring_fidelity")? {
                        offspring.fidelity_cost_per_full_raw = Some(dec.read_i64()?);
                    }
                    conjugation = Some(ConjugationConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, surface, transmission)
                }
                8 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 world config extension 8 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    let signaling = if read_flag(&mut dec, "signaling")? {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if read_flag(&mut dec, "combat")? {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if read_flag(&mut dec, "surface")? {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if read_flag(&mut dec, "transmission")? {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "offspring_fidelity")? {
                        offspring.fidelity_cost_per_full_raw = Some(dec.read_i64()?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(ConjugationConfigV2::decode_from(&mut dec)?);
                    }
                    differentiation = Some(DifferentiationConfigV2::decode_from(&mut dec)?);
                    (signaling, combat, surface, transmission)
                }
                version @ (11 | 12) => {
                    let read_flag = |dec: &mut Decoder<'_>,
                                     label: &str|
                     -> Result<bool, ProtocolError> {
                        match dec.read_u8()? {
                            0 => Ok(false),
                            1 => Ok(true),
                            _ => Err(ProtocolError::InvalidPayload(format!(
                                "v2 world config extension {version} {label} flag must be 0 or 1"
                            ))),
                        }
                    };
                    let has_signaling = read_flag(&mut dec, "signaling")?;
                    let has_combat = read_flag(&mut dec, "combat")?;
                    let has_surface = read_flag(&mut dec, "surface")?;
                    let has_transmission = read_flag(&mut dec, "transmission")?;
                    let has_abiotic = read_flag(&mut dec, "abiotic")?;
                    let signaling = if has_signaling {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if has_combat {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if has_surface {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if has_transmission {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    if has_abiotic {
                        abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "offspring_fidelity")? {
                        offspring.fidelity_cost_per_full_raw = Some(dec.read_i64()?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(ConjugationConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(DifferentiationConfigV2::decode_from(&mut dec)?);
                    }
                    let phenotype_kind = dec.read_u8()?;
                    phenotype = match phenotype_kind {
                        0 => None,
                        1 => Some(PhenotypeMechanicsConfigV2::decode_from(&mut dec)?),
                        2 => Some(PhenotypeMechanicsConfigV2::decode_from_extended(&mut dec)?),
                        other => {
                            return Err(ProtocolError::InvalidPayload(format!(
                                "v2 world config extension 11 phenotype flag {other} must be 0, 1 or 2"
                            )));
                        }
                    };
                    if read_flag(&mut dec, "kin")? {
                        kin = Some(KinRecognitionConfigV2::decode_from(&mut dec)?);
                    }
                    if version == 12 {
                        gas_cycle = Some(GasCycleConfigV2 {
                            oxygen_patches: AbioticConfigV2::read_patch(&mut dec)?,
                            carbon_dioxide_patches: AbioticConfigV2::read_patch(&mut dec)?,
                        });
                    }
                    (signaling, combat, surface, transmission)
                }
                version @ (9 | 10) => {
                    let read_flag = |dec: &mut Decoder<'_>,
                                     label: &str|
                     -> Result<bool, ProtocolError> {
                        match dec.read_u8()? {
                            0 => Ok(false),
                            1 => Ok(true),
                            _ => Err(ProtocolError::InvalidPayload(format!(
                                "v2 world config extension {version} {label} flag must be 0 or 1"
                            ))),
                        }
                    };
                    let has_signaling = read_flag(&mut dec, "signaling")?;
                    let has_combat = read_flag(&mut dec, "combat")?;
                    let has_surface = read_flag(&mut dec, "surface")?;
                    let has_transmission = read_flag(&mut dec, "transmission")?;
                    let has_abiotic = read_flag(&mut dec, "abiotic")?;
                    let signaling = if has_signaling {
                        Some(SignalingConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let combat = if has_combat {
                        Some(CombatConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let surface = if has_surface {
                        Some(SurfaceConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    let transmission = if has_transmission {
                        Some(TransmissionConfigV2::decode_from(&mut dec)?)
                    } else {
                        None
                    };
                    if has_abiotic {
                        abiotic = Some(AbioticConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "offspring_fidelity")? {
                        offspring.fidelity_cost_per_full_raw = Some(dec.read_i64()?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(ConjugationConfigV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(DifferentiationConfigV2::decode_from(&mut dec)?);
                    }
                    phenotype = Some(if version == 10 {
                        PhenotypeMechanicsConfigV2::decode_from_extended(&mut dec)?
                    } else {
                        PhenotypeMechanicsConfigV2::decode_from(&mut dec)?
                    });
                    (signaling, combat, surface, transmission)
                }
                other => {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "unsupported v2 world config extension version {other}"
                    )));
                }
            }
        } else {
            (None, None, None, None)
        };
        dec.finish()?;
        let value = Self {
            world_id,
            territory_side,
            isa_version,
            ruleset_version,
            ruleset_hash,
            determinism_profile,
            geometry,
            seed,
            initial_cells,
            max_cells,
            initial_spacing_raw,
            light_uniform_raw,
            light_gradient_raw_per_cell,
            light_gradient,
            light_cycle,
            nutrients_uniform_raw,
            nutrient_patches,
            toxins_uniform_raw,
            temperature_uniform_raw,
            initial_fuel_raw_per_cell,
            initial_detritus_raw_per_cell,
            chemistry,
            cadence,
            cell,
            metabolism,
            vm,
            physics,
            morphogenesis,
            mechanics,
            offspring,
            metrics_max_rows,
            signaling,
            combat,
            surface,
            transmission,
            abiotic,
            conjugation,
            differentiation,
            phenotype,
            kin,
            gas_cycle,
        };
        value.validate()?;
        Ok(value)
    }
}

fn encode_extended_config(config: &WorldConfigV2, enc: &mut Encoder) -> Result<(), ProtocolError> {
    enc.write_u8(if config.gas_cycle.is_some() { 12 } else { 11 });
    for option in [
        config.signaling.is_some(),
        config.combat.is_some(),
        config.surface.is_some(),
        config.transmission.is_some(),
        config.abiotic.is_some(),
    ] {
        enc.write_u8(u8::from(option));
    }
    if let Some(signaling) = &config.signaling {
        signaling.encode_into(enc)?;
    }
    if let Some(combat) = &config.combat {
        combat.encode_into(enc)?;
    }
    if let Some(surface) = &config.surface {
        surface.encode_into(enc)?;
    }
    if let Some(transmission) = &config.transmission {
        transmission.encode_into(enc)?;
    }
    if let Some(abiotic) = &config.abiotic {
        abiotic.encode_into(enc)?;
    }
    match config.offspring.fidelity_cost_per_full_raw {
        Some(cost) => {
            enc.write_u8(1);
            enc.write_i64(cost);
        }
        None => enc.write_u8(0),
    }
    match &config.conjugation {
        Some(conjugation) => {
            enc.write_u8(1);
            conjugation.encode_into(enc)?;
        }
        None => enc.write_u8(0),
    }
    match &config.differentiation {
        Some(differentiation) => {
            enc.write_u8(1);
            differentiation.encode_into(enc)?;
        }
        None => enc.write_u8(0),
    }
    match &config.phenotype {
        Some(phenotype) if phenotype.has_pigment_extension() => {
            enc.write_u8(2);
            phenotype.encode_into_extended(enc)?;
        }
        Some(phenotype) => {
            enc.write_u8(1);
            phenotype.encode_into(enc)?;
        }
        None => enc.write_u8(0),
    }
    enc.write_bool(config.kin.is_some());
    if let Some(kin) = &config.kin {
        kin.encode_into(enc)?;
    }
    if let Some(gas) = config.gas_cycle {
        AbioticConfigV2::write_patch(enc, gas.oxygen_patches);
        AbioticConfigV2::write_patch(enc, gas.carbon_dioxide_patches);
    }
    Ok(())
}

fn encode_physics_config(enc: &mut Encoder, p: &PhysicsConfigV2) {
    enc.write_u16(p.version);
    enc.write_u16(p.solver_version);
    enc.write_u32(p.tick_hz);
    enc.write_i32(p.base_radius_raw);
    enc.write_i32(p.base_structural_mass_raw);
    enc.write_i32(p.min_radius_raw);
    enc.write_i32(p.max_radius_raw);
    enc.write_i32(p.min_mass_raw);
    enc.write_i32(p.structural_mass_divisor_raw);
    enc.write_i32(p.contact_stiffness_raw);
    enc.write_i32(p.contact_damping_raw);
    enc.write_i32(p.bond_stiffness_raw);
    enc.write_i32(p.bond_damping_raw);
    enc.write_i32(p.drag_raw);
    enc.write_i32(p.max_speed_raw);
    enc.write_i32(p.max_acceleration_raw);
    enc.write_u8(p.max_bonds_per_cell);
    enc.write_i32(p.neighbor_search_radius_raw);
    enc.write_i32(p.bond_overstrain_ratio_raw);
    enc.write_u32(p.bond_overstrain_ticks);
    enc.write_i32(p.bond_rupture_ratio_raw);
}

fn decode_physics_config(dec: &mut Decoder<'_>) -> Result<PhysicsConfigV2, ProtocolError> {
    Ok(PhysicsConfigV2 {
        version: dec.read_u16()?,
        solver_version: dec.read_u16()?,
        tick_hz: dec.read_u32()?,
        base_radius_raw: dec.read_i32()?,
        base_structural_mass_raw: dec.read_i32()?,
        min_radius_raw: dec.read_i32()?,
        max_radius_raw: dec.read_i32()?,
        min_mass_raw: dec.read_i32()?,
        structural_mass_divisor_raw: dec.read_i32()?,
        contact_stiffness_raw: dec.read_i32()?,
        contact_damping_raw: dec.read_i32()?,
        bond_stiffness_raw: dec.read_i32()?,
        bond_damping_raw: dec.read_i32()?,
        drag_raw: dec.read_i32()?,
        max_speed_raw: dec.read_i32()?,
        max_acceleration_raw: dec.read_i32()?,
        max_bonds_per_cell: dec.read_u8()?,
        neighbor_search_radius_raw: dec.read_i32()?,
        bond_overstrain_ratio_raw: dec.read_i32()?,
        bond_overstrain_ticks: dec.read_u32()?,
        bond_rupture_ratio_raw: dec.read_i32()?,
    })
}

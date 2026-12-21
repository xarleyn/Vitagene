use super::*;

pub(super) fn snap_err(detail: impl Into<String>) -> SimError {
    SimError::Snapshot(detail.into())
}

pub(super) fn usize_from_u64(value: u64, field: &'static str) -> Result<usize, SimError> {
    usize::try_from(value).map_err(|_| snap_err(format!("{field} overflows usize: {value}")))
}

pub(super) fn u32_from_usize(value: usize, field: &'static str) -> Result<u32, SimError> {
    u32::try_from(value).map_err(|_| snap_err(format!("{field} overflows u32: {value}")))
}

pub(super) fn u64_from_usize(value: usize) -> u64 {
    value as u64
}

pub(super) fn digest_from_array(bytes: [u8; 32]) -> Digest {
    Digest::from_bytes(bytes)
}

pub(super) fn signaling_to_v2(config: &SignalingConfig) -> Option<SignalingConfigV2> {
    if config.is_legacy() {
        return None;
    }
    let channel_rates = (0..config.channel_count())
        .map(|species| {
            config.rate_overrides()[species as usize].map(|rate| SignalChannelRateV2 {
                diffusion_rate_raw: rate.diffusion_rate.raw(),
                decay_rate_raw: rate.decay_rate.raw(),
            })
        })
        .collect();
    Some(SignalingConfigV2 {
        channel_count: config.channel_count(),
        channel_rates,
        emit_routes: config.emit_routes().to_vec(),
        receive_slots: config.receive_slots().to_vec(),
    })
}

pub(super) fn signaling_from_v2(
    dto: Option<&SignalingConfigV2>,
) -> Result<SignalingConfig, SimError> {
    let Some(dto) = dto else {
        return Ok(SignalingConfig::default());
    };
    let mut rates = [None; MAX_SIGNAL_CHANNELS];
    if dto.channel_rates.len() > rates.len() {
        return Err(snap_err("snapshot signaling channel rate count overflow"));
    }
    for (index, rate) in dto.channel_rates.iter().enumerate() {
        rates[index] = rate.map(|rate| {
            SignalChannelRate::new(
                Fx::from_raw(rate.diffusion_rate_raw),
                Fx::from_raw(rate.decay_rate_raw),
            )
        });
    }
    let mut emit_routes = [V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    let mut receive_slots = [V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    if dto.emit_routes.len() != V2_SIGNAL_ID_COUNT || dto.receive_slots.len() != V2_SIGNAL_ID_COUNT
    {
        return Err(snap_err("snapshot signaling route table length mismatch"));
    }
    emit_routes.copy_from_slice(&dto.emit_routes);
    receive_slots.copy_from_slice(&dto.receive_slots);
    SignalingConfig::from_parts(dto.channel_count, &rates, &emit_routes, &receive_slots)
        .map_err(|error| snap_err(format!("invalid snapshot signaling config: {error}")))
}

pub(super) fn surface_config_to_v2(config: &SimConfig) -> Option<SurfaceConfigV2> {
    if crate::config::surface_config_is_default(config) {
        return None;
    }
    Some(SurfaceConfigV2 {
        surface_sensor_radius_raw: config.mechanics.surface_sensor_radius.raw(),
        compatibility_enabled: config.mechanics.surface_compatibility_enabled,
        attach_min_similarity_raw: config.mechanics.attach_min_surface_similarity_raw,
        exchange_min_similarity_raw: config.mechanics.exchange_min_surface_similarity_raw,
        puncture_min_similarity_raw: config.combat.puncture_min_surface_similarity_raw,
        digest_min_similarity_raw: config.combat.digest_min_surface_similarity_raw,
    })
}
pub(super) fn apply_surface_config_from_v2(
    config: &mut SimConfig,
    dto: Option<&SurfaceConfigV2>,
) -> Result<(), SimError> {
    let Some(dto) = dto else {
        return Ok(());
    };
    config.mechanics.surface_sensor_radius = Fx::from_raw(dto.surface_sensor_radius_raw);
    config.mechanics.surface_compatibility_enabled = dto.compatibility_enabled;
    config.mechanics.attach_min_surface_similarity_raw = dto.attach_min_similarity_raw;
    config.mechanics.exchange_min_surface_similarity_raw = dto.exchange_min_similarity_raw;
    config.combat.puncture_min_surface_similarity_raw = dto.puncture_min_similarity_raw;
    config.combat.digest_min_surface_similarity_raw = dto.digest_min_similarity_raw;
    Ok(())
}
pub(super) fn kin_config_to_v2(config: &SimConfig) -> Option<KinRecognitionConfigV2> {
    if crate::config::kin_config_is_default(config) {
        return None;
    }
    Some(KinRecognitionConfigV2 {
        relatedness_threshold_q16: config.mechanics.kin_relatedness_threshold_q16,
        mutation_probability_ppm: config.offspring.kin_mutation_probability_ppm,
    })
}

pub(super) fn conjugation_config_to_v2(
    config: &SimConfig,
) -> Option<vitagene_protocol::snapshot_v2::ConjugationConfigV2> {
    if crate::config::conjugation_config_is_default(config) {
        return None;
    }
    Some(vitagene_protocol::snapshot_v2::ConjugationConfigV2 {
        enabled: config.conjugation.enabled,
        crossover_cost_raw: config.conjugation.crossover_cost_raw,
    })
}

pub(super) fn conjugation_from_v2(
    dto: Option<&vitagene_protocol::snapshot_v2::ConjugationConfigV2>,
) -> crate::config::ConjugationConfig {
    match dto {
        Some(dto) => crate::config::ConjugationConfig {
            enabled: dto.enabled,
            crossover_cost_raw: dto.crossover_cost_raw,
        },
        None => crate::config::ConjugationConfig::default(),
    }
}

pub(super) fn differentiation_config_to_v2(config: &SimConfig) -> Option<DifferentiationConfigV2> {
    if crate::config::differentiation_config_is_default(config) {
        return None;
    }
    let differentiation = &config.differentiation;
    Some(DifferentiationConfigV2 {
        epigenome_inheritance: differentiation.epigenome_inheritance.as_u8(),
        oriented_division: differentiation.oriented_division,
        inheritance_cost_per_mark_raw: differentiation.inheritance_cost_per_mark_raw,
        division_energy_child_share_q16: differentiation.division_energy_child_share_q16,
        division_matter_child_share_q16: differentiation.division_matter_child_share_q16,
    })
}

pub(super) fn differentiation_from_v2(
    dto: Option<&DifferentiationConfigV2>,
) -> Result<crate::config::DifferentiationConfig, SimError> {
    let Some(dto) = dto else {
        return Ok(crate::config::DifferentiationConfig::default());
    };
    let epigenome_inheritance =
        vitagene_genevm::EpigenomeInheritanceMode::from_u8(dto.epigenome_inheritance)
            .ok_or_else(|| snap_err("snapshot epigenome inheritance mode out of range"))?;
    Ok(crate::config::DifferentiationConfig {
        epigenome_inheritance,
        oriented_division: dto.oriented_division,
        inheritance_cost_per_mark_raw: dto.inheritance_cost_per_mark_raw,
        division_energy_child_share_q16: dto.division_energy_child_share_q16,
        division_matter_child_share_q16: dto.division_matter_child_share_q16,
    })
}

pub(super) fn combat_to_v2(config: &CombatConfig) -> Option<CombatConfigV2> {
    let legacy_default = CombatConfig {
        puncture_min_surface_similarity_raw: config.puncture_min_surface_similarity_raw,
        digest_min_surface_similarity_raw: config.digest_min_surface_similarity_raw,
        ..CombatConfig::default()
    };
    (*config != legacy_default).then_some(CombatConfigV2 {
        puncture_cost_raw: config.puncture_cost_raw,
        puncture_damage_raw: config.puncture_damage_raw,
        digest_cost_raw: config.digest_cost_raw,
        digest_max_dose_raw: config.digest_max_dose_raw,
        digest_damage_raw: config.digest_damage_raw,
        digest_energy_raw: config.digest_energy_raw,
        digest_heat_divisor: config.digest_heat_divisor,
        digest_biomass_ratio: config.digest_biomass_ratio,
        reinforce_base_cost_raw: config.reinforce_base_cost_raw,
        reinforce_per_amount_cost_raw: config.reinforce_per_amount_cost_raw,
        reinforce_max_amount_raw: config.reinforce_max_amount_raw,
        reinforce_duration_ticks: config.reinforce_duration_ticks,
        toxin_excretion_base_cost_raw: config.toxin_excretion_base_cost_raw,
        toxin_excretion_per_q_cost_raw: config.toxin_excretion_per_q_cost_raw,
        toxin_excretion_max_raw: config.toxin_excretion_max_raw,
        toxin_damage_per_q_tick_raw: config.toxin_damage_per_q_tick_raw,
    })
}

pub(super) fn combat_from_v2(dto: Option<&CombatConfigV2>) -> CombatConfig {
    let Some(dto) = dto else {
        return CombatConfig::default();
    };
    CombatConfig {
        puncture_cost_raw: dto.puncture_cost_raw,
        puncture_damage_raw: dto.puncture_damage_raw,
        digest_cost_raw: dto.digest_cost_raw,
        digest_max_dose_raw: dto.digest_max_dose_raw,
        digest_damage_raw: dto.digest_damage_raw,
        digest_energy_raw: dto.digest_energy_raw,
        digest_heat_divisor: dto.digest_heat_divisor,
        digest_biomass_ratio: dto.digest_biomass_ratio,
        reinforce_base_cost_raw: dto.reinforce_base_cost_raw,
        reinforce_per_amount_cost_raw: dto.reinforce_per_amount_cost_raw,
        reinforce_max_amount_raw: dto.reinforce_max_amount_raw,
        reinforce_duration_ticks: dto.reinforce_duration_ticks,
        toxin_excretion_base_cost_raw: dto.toxin_excretion_base_cost_raw,
        toxin_excretion_per_q_cost_raw: dto.toxin_excretion_per_q_cost_raw,
        toxin_excretion_max_raw: dto.toxin_excretion_max_raw,
        toxin_damage_per_q_tick_raw: dto.toxin_damage_per_q_tick_raw,
        puncture_min_surface_similarity_raw: crate::config::DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
        digest_min_surface_similarity_raw: crate::config::DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
    }
}

pub(super) fn phenotype_config_is_neutral(phenotype: &PhenotypeMechanicsConfig) -> bool {
    phenotype.is_default()
}

pub(super) fn phenotype_config_to_v2(config: &SimConfig) -> Option<PhenotypeMechanicsConfigV2> {
    if phenotype_config_is_neutral(&config.phenotype) {
        return None;
    }
    let phenotype = &config.phenotype;
    Some(PhenotypeMechanicsConfigV2 {
        version: phenotype.version,
        envelope_full_mass_q_raw: phenotype.envelope_full_mass_q_raw,
        envelope_build_rate_q16: phenotype.envelope_build_rate_q16,
        envelope_build_energy_per_full_raw: phenotype.envelope_build_energy_per_full_raw,
        envelope_maint_linear_raw: phenotype.envelope_maint_linear_raw,
        envelope_maint_quadratic_raw: phenotype.envelope_maint_quadratic_raw,
        envelope_decay_rate_q16: phenotype.envelope_decay_rate_q16,
        envelope_protect_k_q16: phenotype.envelope_protect_k_q16,
        envelope_diffusion_penalty_k_q16: phenotype.envelope_diffusion_penalty_k_q16,
        pigment_warm_maint_raw: phenotype.pigment_warm_maint_raw,
        pigment_cool_maint_raw: phenotype.pigment_cool_maint_raw,
        pigment_dark_maint_raw: phenotype.pigment_dark_maint_raw,
        pigment_warm_antenna_gain_q16: phenotype.pigment_warm_antenna_gain_q16,
        pigment_dark_shade_q16: phenotype.pigment_dark_shade_q16,
        pigment_dark_protect_k_q16: phenotype.pigment_dark_protect_k_q16,
        pigment_cool_protect_k_q16: phenotype.pigment_cool_protect_k_q16,
        photo_safe_threshold_q16: phenotype.photo_safe_threshold_q16,
        photo_damage_per_excess_raw: phenotype.photo_damage_per_excess_raw,
    })
}

pub(super) fn phenotype_from_v2(
    dto: Option<&PhenotypeMechanicsConfigV2>,
) -> PhenotypeMechanicsConfig {
    match dto {
        Some(dto) => PhenotypeMechanicsConfig {
            version: dto.version,
            envelope_full_mass_q_raw: dto.envelope_full_mass_q_raw,
            envelope_build_rate_q16: dto.envelope_build_rate_q16,
            envelope_build_energy_per_full_raw: dto.envelope_build_energy_per_full_raw,
            envelope_maint_linear_raw: dto.envelope_maint_linear_raw,
            envelope_maint_quadratic_raw: dto.envelope_maint_quadratic_raw,
            envelope_decay_rate_q16: dto.envelope_decay_rate_q16,
            envelope_protect_k_q16: dto.envelope_protect_k_q16,
            envelope_diffusion_penalty_k_q16: dto.envelope_diffusion_penalty_k_q16,
            pigment_warm_maint_raw: dto.pigment_warm_maint_raw,
            pigment_cool_maint_raw: dto.pigment_cool_maint_raw,
            pigment_dark_maint_raw: dto.pigment_dark_maint_raw,
            pigment_warm_antenna_gain_q16: dto.pigment_warm_antenna_gain_q16,
            pigment_dark_shade_q16: dto.pigment_dark_shade_q16,
            pigment_dark_protect_k_q16: dto.pigment_dark_protect_k_q16,
            pigment_cool_protect_k_q16: dto.pigment_cool_protect_k_q16,
            photo_safe_threshold_q16: dto.photo_safe_threshold_q16,
            photo_damage_per_excess_raw: dto.photo_damage_per_excess_raw,
        },
        None => PhenotypeMechanicsConfig::default(),
    }
}

pub(super) fn abiotic_to_v2(config: &AbioticConfig) -> Option<AbioticConfigV2> {
    if *config == AbioticConfig::default() {
        return None;
    }
    let patch = |p: ToxinPatchPattern| FieldPatchPatternV2 {
        seed: p.seed,
        count: p.count,
        radius: p.radius,
        inside_raw: p.inside_raw,
        outside_raw: p.outside_raw,
    };
    let temp_patch = config.temperature_patches.map(|p| FieldPatchPatternV2 {
        seed: p.seed,
        count: p.count,
        radius: p.radius,
        inside_raw: p.inside_raw,
        outside_raw: p.outside_raw,
    });
    let temperature = &config.temperature;
    Some(AbioticConfigV2 {
        decomposition_rate_raw: config.decomposition_rate_q16.raw(),
        oxygen_uniform_raw: config.oxygen_uniform_raw,
        carbon_dioxide_uniform_raw: config.carbon_dioxide_uniform_raw,
        toxin_patches: config.toxin_patches.map(patch),
        temperature_patches: temp_patch,
        temperature_cycle: config.temperature_cycle.map(|c| TemperatureCycleV2 {
            period_ticks: c.period_ticks,
            high_ticks: c.high_ticks,
            high_level_raw: c.high_level_raw,
            low_level_raw: c.low_level_raw,
        }),
        temperature_reference_raw: temperature.reference_raw,
        temperature_safe_min_raw: temperature.safe_min_raw,
        temperature_safe_max_raw: temperature.safe_max_raw,
        temperature_reaction_min_factor_raw: temperature.reaction_min_factor_raw,
        temperature_maintenance_slope_raw: temperature.maintenance_slope_raw,
        temperature_damage_per_span_raw: temperature.thermal_damage_per_span_raw,
    })
}

pub(super) fn abiotic_from_v2(dto: Option<&AbioticConfigV2>) -> AbioticConfig {
    let Some(dto) = dto else {
        return AbioticConfig::default();
    };
    AbioticConfig {
        decomposition_rate_q16: Fx::from_raw(dto.decomposition_rate_raw),
        oxygen_uniform_raw: dto.oxygen_uniform_raw,
        carbon_dioxide_uniform_raw: dto.carbon_dioxide_uniform_raw,
        oxygen_patches: None,
        carbon_dioxide_patches: None,
        toxin_patches: dto.toxin_patches.map(|p| ToxinPatchPattern {
            seed: p.seed,
            count: p.count,
            radius: p.radius,
            inside_raw: p.inside_raw,
            outside_raw: p.outside_raw,
        }),
        temperature_patches: dto.temperature_patches.map(|p| TemperaturePatchPattern {
            seed: p.seed,
            count: p.count,
            radius: p.radius,
            inside_raw: p.inside_raw,
            outside_raw: p.outside_raw,
        }),
        temperature_cycle: dto.temperature_cycle.map(|c| TemperatureCycle {
            period_ticks: c.period_ticks,
            high_ticks: c.high_ticks,
            high_level_raw: c.high_level_raw,
            low_level_raw: c.low_level_raw,
        }),
        temperature: TemperatureConfig {
            reference_raw: dto.temperature_reference_raw,
            safe_min_raw: dto.temperature_safe_min_raw,
            safe_max_raw: dto.temperature_safe_max_raw,
            reaction_min_factor_raw: dto.temperature_reaction_min_factor_raw,
            maintenance_slope_raw: dto.temperature_maintenance_slope_raw,
            thermal_damage_per_span_raw: dto.temperature_damage_per_span_raw,
        },
    }
}

pub(super) fn transmission_config_to_v2(
    config: &TransmissionConfig,
) -> Option<TransmissionConfigV2> {
    if config.is_default() {
        return None;
    }
    Some(TransmissionConfigV2 {
        enabled: config.enabled,
        emit_channel: config.emit_channel,
        receive_slot: config.receive_slot,
        default_weight_raw: config.default_weight.raw(),
        min_weight_raw: config.min_weight.raw(),
        max_weight_raw: config.max_weight.raw(),
        threshold_raw: config.threshold.raw(),
        delay_ticks: config.delay_ticks,
        max_delay_ticks: config.max_delay_ticks,
        decay_rate_raw: config.decay_rate.raw(),
        potential_cap_raw: config.potential_cap.raw(),
        max_impulse_strength_raw: config.max_impulse_strength.raw(),
        maintenance_cost_per_side_raw: config.maintenance_cost_per_side_raw,
        transmit_cost_raw: config.transmit_cost_raw,
        plasticity_rate_raw: config.plasticity_rate.raw(),
        plasticity_cost_raw: config.plasticity_cost_raw,
        max_pending_impulses: config.max_pending_impulses,
    })
}

pub(super) fn transmission_config_from_v2(
    dto: Option<&TransmissionConfigV2>,
) -> TransmissionConfig {
    let Some(dto) = dto else {
        return TransmissionConfig::default();
    };
    TransmissionConfig {
        enabled: dto.enabled,
        emit_channel: dto.emit_channel,
        receive_slot: dto.receive_slot,
        default_weight: Fx::from_raw(dto.default_weight_raw),
        min_weight: Fx::from_raw(dto.min_weight_raw),
        max_weight: Fx::from_raw(dto.max_weight_raw),
        threshold: Fx::from_raw(dto.threshold_raw),
        delay_ticks: dto.delay_ticks,
        max_delay_ticks: dto.max_delay_ticks,
        decay_rate: Fx::from_raw(dto.decay_rate_raw),
        potential_cap: Fx::from_raw(dto.potential_cap_raw),
        max_impulse_strength: Fx::from_raw(dto.max_impulse_strength_raw),
        maintenance_cost_per_side_raw: dto.maintenance_cost_per_side_raw,
        transmit_cost_raw: dto.transmit_cost_raw,
        plasticity_rate: Fx::from_raw(dto.plasticity_rate_raw),
        plasticity_cost_raw: dto.plasticity_cost_raw,
        max_pending_impulses: dto.max_pending_impulses,
    }
}

// ---------------------------------------------------------------------------
// Config mapping
// ---------------------------------------------------------------------------

pub(super) fn physics_config_to_v2(config: &vitagene_physics::PhysicsConfig) -> PhysicsConfigV2 {
    PhysicsConfigV2 {
        version: config.version,
        solver_version: config.solver_version,
        tick_hz: config.tick_hz,
        base_radius_raw: config.base_radius.raw(),
        base_structural_mass_raw: config.base_structural_mass.raw(),
        min_radius_raw: config.min_radius.raw(),
        max_radius_raw: config.max_radius.raw(),
        min_mass_raw: config.min_mass.raw(),
        structural_mass_divisor_raw: config.structural_mass_divisor.raw(),
        contact_stiffness_raw: config.contact_stiffness.raw(),
        contact_damping_raw: config.contact_damping.raw(),
        bond_stiffness_raw: config.bond_stiffness.raw(),
        bond_damping_raw: config.bond_damping.raw(),
        drag_raw: config.drag.raw(),
        max_speed_raw: config.max_speed.raw(),
        max_acceleration_raw: config.max_acceleration.raw(),
        max_bonds_per_cell: config.max_bonds_per_cell,
        neighbor_search_radius_raw: config.neighbor_search_radius.raw(),
        bond_overstrain_ratio_raw: config.bond_overstrain_ratio.raw(),
        bond_overstrain_ticks: config.bond_overstrain_ticks,
        bond_rupture_ratio_raw: config.bond_rupture_ratio.raw(),
    }
}

pub(super) fn physics_config_from_v2(config: &PhysicsConfigV2) -> vitagene_physics::PhysicsConfig {
    vitagene_physics::PhysicsConfig {
        version: config.version,
        solver_version: config.solver_version,
        tick_hz: config.tick_hz,
        base_radius: Fx::from_raw(config.base_radius_raw),
        base_structural_mass: Fx::from_raw(config.base_structural_mass_raw),
        min_radius: Fx::from_raw(config.min_radius_raw),
        max_radius: Fx::from_raw(config.max_radius_raw),
        min_mass: Fx::from_raw(config.min_mass_raw),
        structural_mass_divisor: Fx::from_raw(config.structural_mass_divisor_raw),
        contact_stiffness: Fx::from_raw(config.contact_stiffness_raw),
        contact_damping: Fx::from_raw(config.contact_damping_raw),
        bond_stiffness: Fx::from_raw(config.bond_stiffness_raw),
        bond_damping: Fx::from_raw(config.bond_damping_raw),
        drag: Fx::from_raw(config.drag_raw),
        max_speed: Fx::from_raw(config.max_speed_raw),
        max_acceleration: Fx::from_raw(config.max_acceleration_raw),
        max_bonds_per_cell: config.max_bonds_per_cell,
        neighbor_search_radius: Fx::from_raw(config.neighbor_search_radius_raw),
        bond_overstrain_ratio: Fx::from_raw(config.bond_overstrain_ratio_raw),
        bond_overstrain_ticks: config.bond_overstrain_ticks,
        bond_rupture_ratio: Fx::from_raw(config.bond_rupture_ratio_raw),
    }
}

pub(crate) fn world_config_to_v2(
    config: &SimConfig,
    world_id: WorldId,
) -> Result<WorldConfigV2, SimError> {
    let world = &config.world;
    let geometry = WorldGeometryV2 {
        width_cells: world.width_cells,
        height_cells: world.height_cells,
        cell_size_raw: world.cell_size.raw(),
        chunk_size: world.chunk_size,
        boundary_toroidal: world.boundary.is_toroidal(),
        spatial_cell_size_raw: world.spatial_cell_size.raw(),
    };
    let cadence = &config.cadence;
    let cell = &config.cell;
    let metabolism = &config.metabolism;
    let vm = &config.vm;
    // Keep historical tuning bytes. Synchronize only the active solver
    // selector, which must agree with the physics state on restore.
    let mut morphogenesis = config.morphogenesis;
    morphogenesis.physics.solver_version = config.physics.solver_version;
    let mechanics = &config.mechanics;
    let offspring = &config.offspring;
    let mut dto = WorldConfigV2 {
        territory_side: config.territory_side,
        world_id,
        isa_version: u32::from(ISA_VERSION),
        ruleset_version: config.ruleset as u32,
        ruleset_hash: Digest::from_bytes([0; 32]),
        determinism_profile: "cpu-reference-q16.16".to_owned(),
        geometry,
        seed: config.seed,
        initial_cells: config.initial_cells,
        max_cells: config.max_cells,
        initial_spacing_raw: config.initial_spacing.raw(),
        light_uniform_raw: config.light_uniform_raw,
        light_gradient_raw_per_cell: config.light_gradient_raw_per_cell,
        light_gradient: config.light_gradient.map(|gradient| LightGradientV2 {
            min_raw: gradient.min_raw,
            max_raw: gradient.max_raw,
            axis: match gradient.axis {
                LightAxis::X => 0,
                LightAxis::Y => 1,
            },
        }),
        light_cycle: config.light_cycle.map(|cycle| LightCycleV2 {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_raw,
            off_level_raw: cycle.off_level_raw,
        }),
        nutrients_uniform_raw: config.nutrients_uniform_raw,
        nutrient_patches: config
            .nutrient_patches
            .map(|patches| NutrientPatchPatternV2 {
                seed: patches.seed,
                count: patches.count,
                radius: patches.radius,
                inside_raw: patches.inside_raw,
                outside_raw: patches.outside_raw,
            }),
        toxins_uniform_raw: config.toxins_uniform_raw,
        temperature_uniform_raw: config.temperature_uniform_raw,
        initial_fuel_raw_per_cell: config.initial_fuel_raw_per_cell,
        initial_detritus_raw_per_cell: config.initial_detritus_raw_per_cell,
        chemistry: ChemistryConfigV2 {
            diffusion_rates_raw: config
                .chemistry
                .diffusion_rates
                .iter()
                .map(|rate| rate.raw())
                .collect(),
            decay_rates_raw: config
                .chemistry
                .decay_rates
                .iter()
                .map(|rate| rate.raw())
                .collect(),
            advection_strength_raw: config.chemistry.advection_strength.raw(),
        },
        cadence: CadenceConfigV2 {
            base_hz: cadence.base_hz,
            environment_hz: cadence.environment_hz,
            perception_hz: cadence.perception_hz,
            genevm_hz: cadence.genevm_hz,
            metabolism_hz: cadence.metabolism_hz,
            physics_hz: cadence.physics_hz,
            evolution_hz: cadence.evolution_hz,
            statistics_hz: cadence.statistics_hz,
        },
        cell: CellConfigV2 {
            initial_energy_raw: cell.initial_energy_raw,
            initial_biomass_raw: cell.initial_biomass_raw,
            initial_membrane_raw: cell.initial_membrane_raw,
            default_radius_raw: cell.default_radius_raw,
            maintenance_cost_raw: cell.maintenance_cost_raw,
            replication_copy_base_cost_raw: cell.replication_copy_base_cost_raw,
            replication_copy_cost_per_instruction_raw: cell
                .replication_copy_cost_per_instruction_raw,
            replication_min_energy_raw: cell.replication_min_energy_raw,
            replication_min_biomass_raw: cell.replication_min_biomass_raw,
            replication_min_membrane_raw: cell.replication_min_membrane_raw,
            replication_reserve_biomass_raw: cell.replication_reserve_biomass_raw,
            replication_reserve_membrane_raw: cell.replication_reserve_membrane_raw,
            replication_min_instructions: cell.replication_min_instructions,
            replication_max_instructions: cell.replication_max_instructions,
            replication_duration_instruction_divisor: cell.replication_duration_instruction_divisor,
            replication_duration_factor: cell.replication_duration_factor,
            replication_timeout_ticks: cell.replication_timeout_ticks,
            division_cost_raw: cell.division_cost_raw,
            min_daughter_energy_raw: cell.min_daughter_energy_raw,
            max_membrane_integrity_raw: cell.max_membrane_integrity_raw,
            max_damage_raw: cell.max_damage_raw,
            repair_cost_per_unit_raw: cell.repair_cost_per_unit_raw,
        },
        metabolism: MetabolismConfigV2 {
            max_energy_raw: metabolism.max_energy_raw,
            max_nutrients_raw: metabolism.max_nutrients_raw,
            max_fuel_raw: metabolism.max_fuel_raw,
            max_biomass_raw: metabolism.max_biomass_raw,
            max_membrane_raw: metabolism.max_membrane_raw,
            max_detritus_raw: metabolism.max_detritus_raw,
            max_toxin_raw: metabolism.max_toxin_raw,
            start_energy_raw: metabolism.start_energy_raw,
            start_nutrients_raw: metabolism.start_nutrients_raw,
            start_fuel_raw: metabolism.start_fuel_raw,
            start_biomass_raw: metabolism.start_biomass_raw,
            start_membrane_raw: metabolism.start_membrane_raw,
            start_detritus_raw: metabolism.start_detritus_raw,
            start_toxin_raw: metabolism.start_toxin_raw,
        },
        vm: VmConfigV2 {
            instructions_per_tick: vm.instructions_per_tick,
            max_actions_per_tick: u32_from_usize(
                vm.max_actions_per_tick,
                "vm.max_actions_per_tick",
            )?,
            gene_activation_base_cost: vm.gene_activation_base_cost,
            fault_cost: vm.fault_cost,
            costs: vm.costs.to_vec(),
            trace_capacity: u32_from_usize(vm.trace_capacity, "vm.trace_capacity")?,
        },
        physics: physics_config_to_v2(&config.physics),
        morphogenesis: MorphogenesisConfigV2 {
            version: morphogenesis.version,
            physics: physics_config_to_v2(&morphogenesis.physics),
            attach_max_distance_factor_raw: morphogenesis.attach_max_distance_factor.raw(),
            attach_intent_window_ticks: morphogenesis.attach_intent_window_ticks,
            bond_creation_energy_per_side_raw: morphogenesis.bond_creation_energy_per_side.raw(),
            bond_creation_matter_per_side_raw: morphogenesis.bond_creation_matter_per_side.raw(),
            bond_upkeep_energy_per_side_raw: morphogenesis.bond_upkeep_energy_per_side.raw(),
            bond_upkeep_interval_ticks: morphogenesis.bond_upkeep_interval_ticks,
            division_spawn_gap_raw: morphogenesis.division_spawn_gap.raw(),
        },
        mechanics: MechanicsConfigV2 {
            move_base_cost_raw: mechanics.move_base_cost_raw,
            move_per_unit_cost_raw: mechanics.move_per_unit_cost_raw,
            move_max_distance_raw: mechanics.move_max_distance.raw(),
            rotate_cost_raw: mechanics.rotate_cost_raw,
            thrust_base_cost_raw: mechanics.thrust_base_cost_raw,
            thrust_per_force_cost_raw: mechanics.thrust_per_force_cost_raw,
            thrust_max_force_raw: mechanics.thrust_max_force.raw(),
            emit_base_cost_raw: mechanics.emit_base_cost_raw,
            emit_per_strength_cost_raw: mechanics.emit_per_strength_cost_raw,
            emit_max_strength_raw: mechanics.emit_max_strength.raw(),
            transfer_cost_raw: mechanics.transfer_cost_raw,
            hgt_exchange_cost_raw: mechanics.hgt_exchange_cost_raw,
            hgt_integrate_cost_raw: mechanics.hgt_integrate_cost_raw,
            hgt_contact_factor_raw: mechanics.hgt_contact_factor.raw(),
            partner_search_radius_raw: mechanics.partner_search_radius.raw(),
        },
        offspring: vitagene_protocol::snapshot_v2::OffspringConfigV2 {
            mutation_enabled: offspring.mutation_enabled,
            mutation_rate_ppm: offspring.mutation_rate_ppm,
            fidelity_cost_per_full_raw: if offspring.fidelity_cost_per_full_raw
                == vitagene_evolution::DEFAULT_FIDELITY_COST_PER_FULL_RAW
            {
                None
            } else {
                Some(i64::from(offspring.fidelity_cost_per_full_raw))
            },
        },
        metrics_max_rows: config.metrics_max_rows.map(u64_from_usize),
        signaling: signaling_to_v2(&config.signaling),
        combat: combat_to_v2(&config.combat),
        surface: surface_config_to_v2(config),
        transmission: transmission_config_to_v2(&config.transmission),
        abiotic: abiotic_to_v2(&config.abiotic),
        conjugation: conjugation_config_to_v2(config),
        differentiation: differentiation_config_to_v2(config),
        phenotype: phenotype_config_to_v2(config),
        kin: kin_config_to_v2(config),
        gas_cycle: config.ruleset.uses_gas_cycle().then(|| {
            let patch = |p: ToxinPatchPattern| FieldPatchPatternV2 {
                seed: p.seed,
                count: p.count,
                radius: p.radius,
                inside_raw: p.inside_raw,
                outside_raw: p.outside_raw,
            };
            vitagene_protocol::snapshot_v2::GasCycleConfigV2 {
                oxygen_patches: config.abiotic.oxygen_patches.map(patch),
                carbon_dioxide_patches: config.abiotic.carbon_dioxide_patches.map(patch),
            }
        }),
    };
    // Derive the manifest ruleset hash deterministically from the canonical
    // config payload (placeholder zero digest first, then final digest).
    let placeholder = dto.encode_payload().map_err(SimError::from)?;
    let ruleset_digest = *blake3::hash(&placeholder).as_bytes();
    dto.ruleset_hash = Digest::from_bytes(ruleset_digest);
    Ok(dto)
}

pub(super) fn sim_config_from_v2(dto: &WorldConfigV2) -> Result<SimConfig, SimError> {
    if dto.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || dto.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
    {
        return Err(snap_err("world config chemistry channel count mismatch"));
    }
    if dto.vm.costs.len() != V2_VM_COST_COUNT {
        return Err(snap_err("world config vm cost count mismatch"));
    }
    if let Some(gradient) = dto.light_gradient
        && gradient.axis > 1
    {
        return Err(snap_err("world config light gradient axis must be 0 or 1"));
    }
    let diffusion_rates =
        array::from_fn(|index| Fx::from_raw(dto.chemistry.diffusion_rates_raw[index]));
    let decay_rates = array::from_fn(|index| Fx::from_raw(dto.chemistry.decay_rates_raw[index]));
    let mut vm_costs = [0i32; V2_VM_COST_COUNT];
    vm_costs.copy_from_slice(&dto.vm.costs);
    let metrics_max_rows = dto
        .metrics_max_rows
        .map(|value| usize_from_u64(value, "metrics_max_rows"))
        .transpose()?;
    let mut config = SimConfig {
        territory_side: dto.territory_side,
        ruleset: crate::Ruleset::from_version(dto.ruleset_version)
            .ok_or_else(|| snap_err("unsupported simulation ruleset"))?,
        world: WorldConfig {
            width_cells: dto.geometry.width_cells,
            height_cells: dto.geometry.height_cells,
            cell_size: Fx::from_raw(dto.geometry.cell_size_raw),
            chunk_size: dto.geometry.chunk_size,
            boundary: if dto.geometry.boundary_toroidal {
                Boundary::Toroidal
            } else {
                Boundary::Walled
            },
            spatial_cell_size: Fx::from_raw(dto.geometry.spatial_cell_size_raw),
        },
        seed: dto.seed,
        initial_cells: dto.initial_cells,
        max_cells: dto.max_cells,
        initial_spacing: Fx::from_raw(dto.initial_spacing_raw),
        light_uniform_raw: dto.light_uniform_raw,
        light_gradient_raw_per_cell: dto.light_gradient_raw_per_cell,
        light_gradient: dto.light_gradient.map(|gradient| {
            let axis = match gradient.axis {
                0 => LightAxis::X,
                1 => LightAxis::Y,
                _ => LightAxis::X,
            };
            LightGradient {
                min_raw: gradient.min_raw,
                max_raw: gradient.max_raw,
                axis,
            }
        }),
        light_cycle: dto.light_cycle.map(|cycle| LightCycle {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_raw,
            off_level_raw: cycle.off_level_raw,
        }),
        nutrients_uniform_raw: dto.nutrients_uniform_raw,
        nutrient_patches: dto.nutrient_patches.map(|patches| NutrientPatchPattern {
            seed: patches.seed,
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_raw,
            outside_raw: patches.outside_raw,
        }),
        toxins_uniform_raw: dto.toxins_uniform_raw,
        temperature_uniform_raw: dto.temperature_uniform_raw,
        abiotic: abiotic_from_v2(dto.abiotic.as_ref()),
        conjugation: conjugation_from_v2(dto.conjugation.as_ref()),
        differentiation: differentiation_from_v2(dto.differentiation.as_ref())?,
        initial_fuel_raw_per_cell: dto.initial_fuel_raw_per_cell,
        initial_detritus_raw_per_cell: dto.initial_detritus_raw_per_cell,
        chemistry: ChemistryConfig {
            diffusion_rates,
            decay_rates,
            advection_strength: Fx::from_raw(dto.chemistry.advection_strength_raw),
        },
        signaling: signaling_from_v2(dto.signaling.as_ref())?,
        transmission: transmission_config_from_v2(dto.transmission.as_ref()),
        combat: combat_from_v2(dto.combat.as_ref()),
        cadence: CadenceConfig {
            base_hz: dto.cadence.base_hz,
            environment_hz: dto.cadence.environment_hz,
            perception_hz: dto.cadence.perception_hz,
            genevm_hz: dto.cadence.genevm_hz,
            metabolism_hz: dto.cadence.metabolism_hz,
            physics_hz: dto.cadence.physics_hz,
            evolution_hz: dto.cadence.evolution_hz,
            statistics_hz: dto.cadence.statistics_hz,
        },
        cell: vitagene_cell::CellConfig {
            initial_energy_raw: dto.cell.initial_energy_raw,
            initial_biomass_raw: dto.cell.initial_biomass_raw,
            initial_membrane_raw: dto.cell.initial_membrane_raw,
            default_radius_raw: dto.cell.default_radius_raw,
            maintenance_cost_raw: dto.cell.maintenance_cost_raw,
            replication_copy_base_cost_raw: dto.cell.replication_copy_base_cost_raw,
            replication_copy_cost_per_instruction_raw: dto
                .cell
                .replication_copy_cost_per_instruction_raw,
            replication_min_energy_raw: dto.cell.replication_min_energy_raw,
            replication_min_biomass_raw: dto.cell.replication_min_biomass_raw,
            replication_min_membrane_raw: dto.cell.replication_min_membrane_raw,
            replication_reserve_biomass_raw: dto.cell.replication_reserve_biomass_raw,
            replication_reserve_membrane_raw: dto.cell.replication_reserve_membrane_raw,
            replication_min_instructions: dto.cell.replication_min_instructions,
            replication_max_instructions: dto.cell.replication_max_instructions,
            replication_duration_instruction_divisor: dto
                .cell
                .replication_duration_instruction_divisor,
            replication_duration_factor: dto.cell.replication_duration_factor,
            replication_timeout_ticks: dto.cell.replication_timeout_ticks,
            division_cost_raw: dto.cell.division_cost_raw,
            min_daughter_energy_raw: dto.cell.min_daughter_energy_raw,
            max_membrane_integrity_raw: dto.cell.max_membrane_integrity_raw,
            max_damage_raw: dto.cell.max_damage_raw,
            repair_cost_per_unit_raw: dto.cell.repair_cost_per_unit_raw,
        },
        phenotype: phenotype_from_v2(dto.phenotype.as_ref()),
        metabolism: vitagene_metabolism::MetabolismConfig {
            max_energy_raw: dto.metabolism.max_energy_raw,
            max_nutrients_raw: dto.metabolism.max_nutrients_raw,
            max_fuel_raw: dto.metabolism.max_fuel_raw,
            max_biomass_raw: dto.metabolism.max_biomass_raw,
            max_membrane_raw: dto.metabolism.max_membrane_raw,
            max_detritus_raw: dto.metabolism.max_detritus_raw,
            max_toxin_raw: dto.metabolism.max_toxin_raw,
            start_energy_raw: dto.metabolism.start_energy_raw,
            start_nutrients_raw: dto.metabolism.start_nutrients_raw,
            start_fuel_raw: dto.metabolism.start_fuel_raw,
            start_biomass_raw: dto.metabolism.start_biomass_raw,
            start_membrane_raw: dto.metabolism.start_membrane_raw,
            start_detritus_raw: dto.metabolism.start_detritus_raw,
            start_toxin_raw: dto.metabolism.start_toxin_raw,
        },
        vm: vitagene_genevm::VmConfig {
            instructions_per_tick: dto.vm.instructions_per_tick,
            max_actions_per_tick: usize_from_u64(
                u64::from(dto.vm.max_actions_per_tick),
                "vm.max_actions_per_tick",
            )?,
            gene_activation_base_cost: dto.vm.gene_activation_base_cost,
            fault_cost: dto.vm.fault_cost,
            costs: vm_costs,
            trace_capacity: usize_from_u64(u64::from(dto.vm.trace_capacity), "vm.trace_capacity")?,
        },
        physics: physics_config_from_v2(&dto.physics),
        morphogenesis: vitagene_morphogenesis::MorphogenesisConfig {
            version: dto.morphogenesis.version,
            physics: physics_config_from_v2(&dto.morphogenesis.physics),
            attach_max_distance_factor: Fx::from_raw(
                dto.morphogenesis.attach_max_distance_factor_raw,
            ),
            attach_intent_window_ticks: dto.morphogenesis.attach_intent_window_ticks,
            bond_creation_energy_per_side: Fx::from_raw(
                dto.morphogenesis.bond_creation_energy_per_side_raw,
            ),
            bond_creation_matter_per_side: Fx::from_raw(
                dto.morphogenesis.bond_creation_matter_per_side_raw,
            ),
            bond_upkeep_energy_per_side: Fx::from_raw(
                dto.morphogenesis.bond_upkeep_energy_per_side_raw,
            ),
            bond_upkeep_interval_ticks: dto.morphogenesis.bond_upkeep_interval_ticks,
            division_spawn_gap: Fx::from_raw(dto.morphogenesis.division_spawn_gap_raw),
        },
        mechanics: MechanicsConfig {
            move_base_cost_raw: dto.mechanics.move_base_cost_raw,
            move_per_unit_cost_raw: dto.mechanics.move_per_unit_cost_raw,
            move_max_distance: Fx::from_raw(dto.mechanics.move_max_distance_raw),
            rotate_cost_raw: dto.mechanics.rotate_cost_raw,
            thrust_base_cost_raw: dto.mechanics.thrust_base_cost_raw,
            thrust_per_force_cost_raw: dto.mechanics.thrust_per_force_cost_raw,
            thrust_max_force: Fx::from_raw(dto.mechanics.thrust_max_force_raw),
            emit_base_cost_raw: dto.mechanics.emit_base_cost_raw,
            emit_per_strength_cost_raw: dto.mechanics.emit_per_strength_cost_raw,
            emit_max_strength: Fx::from_raw(dto.mechanics.emit_max_strength_raw),
            transfer_cost_raw: dto.mechanics.transfer_cost_raw,
            hgt_exchange_cost_raw: dto.mechanics.hgt_exchange_cost_raw,
            hgt_integrate_cost_raw: dto.mechanics.hgt_integrate_cost_raw,
            hgt_contact_factor: Fx::from_raw(dto.mechanics.hgt_contact_factor_raw),
            partner_search_radius: Fx::from_raw(dto.mechanics.partner_search_radius_raw),
            surface_sensor_radius: Fx::from_raw(crate::config::DEFAULT_SURFACE_SENSOR_RADIUS_RAW),
            surface_compatibility_enabled: false,
            attach_min_surface_similarity_raw: crate::config::DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
            exchange_min_surface_similarity_raw: crate::config::DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
            kin_relatedness_threshold_q16: dto.kin.map_or(
                crate::config::DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
                |kin| kin.relatedness_threshold_q16,
            ),
        },
        offspring: vitagene_evolution::OffspringConfig {
            mutation_enabled: dto.offspring.mutation_enabled,
            mutation_rate_ppm: dto.offspring.mutation_rate_ppm,
            fidelity_cost_per_full_raw: match dto.offspring.fidelity_cost_per_full_raw {
                Some(cost) => i32::try_from(cost)
                    .map_err(|_| snap_err("offspring fidelity cost overflows i32"))?,
                None => vitagene_evolution::DEFAULT_FIDELITY_COST_PER_FULL_RAW,
            },
            kin_mutation_probability_ppm: dto.kin.map_or(
                vitagene_evolution::DEFAULT_KIN_MUTATION_PROBABILITY_PPM,
                |kin| kin.mutation_probability_ppm,
            ),
        },
        metrics_max_rows,
    };
    apply_surface_config_from_v2(&mut config, dto.surface.as_ref())?;
    if config.ruleset.uses_gas_cycle() != dto.gas_cycle.is_some() {
        return Err(snap_err("gas cycle extension and ruleset must agree"));
    }
    if let Some(gas) = dto.gas_cycle {
        let patch = |p: FieldPatchPatternV2| ToxinPatchPattern {
            seed: p.seed,
            count: p.count,
            radius: p.radius,
            inside_raw: p.inside_raw,
            outside_raw: p.outside_raw,
        };
        config.abiotic.oxygen_patches = gas.oxygen_patches.map(patch);
        config.abiotic.carbon_dioxide_patches = gas.carbon_dioxide_patches.map(patch);
    }
    Ok(config)
}

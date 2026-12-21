//! VIT-113 stage-6 ecology foundation tests: abiotic decomposition,
//! O2/CO2 matter-audit policy, temperature response/cycle/patches, mixed
//! founder placement and exact snapshot round-trip.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::CellConfig;
use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_metabolism::{FlowSite, REACTION_DECOMPOSITION, ResourceKind};
use vitagene_world::{FieldChannel, WorldConfig};

const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";
const G0_ASM: &str = include_str!("../../../../../assets/genomes/reference/g0_phototroph.asm");
const G2_ASM: &str = include_str!("../../../../../assets/genomes/reference/g2_detritivore.asm");
const CONVERT_ONLY_ASM: &str = "GENE Init PRIORITY 20\n    LOAD R0, #1\n    SILENCE Init\nEND\nGENE Run PRIORITY 10\n    CONVERT R0, 0, 1\nEND\n";

fn abiotic_config() -> SimConfig {
    let mut config = SimConfig {
        initial_cells: 0,
        max_cells: 16,
        world: WorldConfig::new(4, 4, Fx::ONE).with_chunk_size(2),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        toxins_uniform_raw: 0,
        temperature_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        chemistry: ChemistryConfig::default(),
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = false;
    config.offspring.mutation_rate_ppm = 0;
    config
}

#[test]
fn abiotic_decomposition_without_cells_is_exact_deterministic_and_audit_closed() {
    let mut config = abiotic_config();
    config.initial_detritus_raw_per_cell = 4 * 65_536;
    config.abiotic.decomposition_rate_q16 = Fx::from_ratio(1, 2);
    config.validate().unwrap();

    let mut a = Simulation::from_asm(config.clone(), IDLE_ASM).unwrap();
    let mut b = Simulation::from_asm(config, IDLE_ASM).unwrap();
    assert!(a.cells().is_empty());
    let reaction = a
        .catalog()
        .get(REACTION_DECOMPOSITION)
        .expect("reaction 7 present");
    assert_eq!(reaction.inputs[0].resource, ResourceKind::Detritus);
    assert_eq!(reaction.inputs[0].site, FlowSite::Local);
    assert_eq!(reaction.outputs[0].resource, ResourceKind::Nutrients);
    assert_eq!(reaction.outputs[0].site, FlowSite::Local);
    assert!(!reaction.cell_executable);

    let initial_audit = a.audit();
    let initial_d: i64 = a.organic_detritus().iter().sum();
    let initial_n = a.world().field_total_raw(FieldChannel::Nutrients);
    assert!(initial_d > 0);
    let mut prev_d = initial_d;
    let mut prev_n = initial_n;
    let mut prev_potential = initial_audit.potential_raw;
    let mut prev_heat = a.heat_raw();

    for tick in 1..=60u64 {
        a.step().unwrap();
        b.step().unwrap();
        let audit = a.audit();
        assert_eq!(audit.matter_residual_raw, 0, "tick {tick}: {audit:?}");
        assert_eq!(audit.energy_residual_raw, 0, "tick {tick}: {audit:?}");
        assert!(audit.balanced);
        assert_eq!(a.state_hash(), b.state_hash(), "tick {tick} replay");

        let d: i64 = a.organic_detritus().iter().sum();
        let n = a.world().field_total_raw(FieldChannel::Nutrients);
        assert_eq!(d + n, initial_d + initial_n, "tick {tick} D+N mass");
        if tick % 3 == 0 {
            if tick == 3 {
                assert!(d < prev_d, "first environment step must decompose");
            }
            assert!(d <= prev_d, "tick {tick} decomposition is monotone");
            assert_eq!(prev_d - d, n - prev_n, "tick {tick} D->N one-to-one");
        } else {
            assert_eq!(d, prev_d, "tick {tick} no decomposition off-cadence");
            assert_eq!(n, prev_n);
        }
        assert_eq!(
            a.heat_raw() - prev_heat,
            prev_potential - audit.potential_raw,
            "tick {tick} potential drop must match exact heat ledger"
        );
        prev_d = d;
        prev_n = n;
        prev_heat = a.heat_raw();
        prev_potential = audit.potential_raw;
    }
    assert_eq!(a.counters().decomposition_processed_raw, initial_d - prev_d);
    assert!(a.counters().decomposition_processed_raw > 0);
    assert!(prev_n > initial_n);
    assert!(a.heat_raw() > 0);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.counters(), b.counters());
}

#[test]
fn o2_co2_policy_excludes_gases_from_v1_matter_audit() {
    assert!(!FieldChannel::Oxygen.is_matter());
    assert!(!FieldChannel::CarbonDioxide.is_matter());
    assert!(!FieldChannel::MATTER_CHANNELS.contains(&FieldChannel::Oxygen));
    assert!(!FieldChannel::MATTER_CHANNELS.contains(&FieldChannel::CarbonDioxide));
    assert!(FieldChannel::NON_MATTER_CHANNELS.contains(&FieldChannel::Oxygen));
    assert!(FieldChannel::NON_MATTER_CHANNELS.contains(&FieldChannel::CarbonDioxide));

    let mut base = abiotic_config();
    base.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
    base.nutrients_uniform_raw = 65_536;
    let zero = Simulation::from_asm(base.clone(), IDLE_ASM).unwrap();
    base.abiotic.oxygen_uniform_raw = 1_000_000;
    base.abiotic.carbon_dioxide_uniform_raw = 2_000_000;
    base.abiotic.decomposition_rate_q16 = Fx::ZERO;
    let mut gas = Simulation::from_asm(base, IDLE_ASM).unwrap();
    assert_eq!(
        gas.world().field_total_raw(FieldChannel::Oxygen),
        64 * 1_000_000
    );
    assert_eq!(
        gas.world().field_total_raw(FieldChannel::CarbonDioxide),
        64 * 2_000_000
    );
    assert_eq!(gas.audit().matter_total_raw, zero.audit().matter_total_raw);
    assert_eq!(
        gas.audit().matter_fields_raw,
        zero.audit().matter_fields_raw
    );
    for _ in 0..6 {
        gas.step().unwrap();
    }
    assert!(gas.audit().balanced);
    assert_eq!(gas.audit().matter_residual_raw, 0);
    assert_eq!(gas.audit().energy_residual_raw, 0);
}

#[test]
fn temperature_response_is_config_driven_and_monotone_in_safe_range() {
    let config = TemperatureConfig::default();
    assert_eq!(config.reaction_factor_q16(0), Fx::ONE_RAW);
    assert_eq!(config.maintenance_factor_q16(0), Fx::ONE_RAW);
    assert_eq!(config.thermal_damage_raw_per_tick(0), 0);
    assert_eq!(config.maintenance_cost_at(256, 0), 256);

    let temperatures = [
        -65_536, -49_152, -32_768, -16_384, 0, 16_384, 32_768, 49_152, 65_536,
    ];
    let mut prev_reaction = -1i32;
    let mut prev_maintenance = -1i32;
    let mut prev_damage = -1i32;
    for temp in temperatures {
        let reaction = config.reaction_factor_q16(temp);
        let maintenance = config.maintenance_factor_q16(temp);
        let damage = config.thermal_damage_raw_per_tick(temp);
        assert!((0..=Fx::ONE_RAW).contains(&reaction));
        assert!(reaction >= prev_reaction, "reaction factor at {temp}");
        assert!(
            maintenance >= prev_maintenance,
            "maintenance factor at {temp}"
        );
        assert!(damage >= prev_damage, "damage at {temp}");
        prev_reaction = reaction;
        prev_maintenance = maintenance;
        prev_damage = damage;
    }
    assert!(config.reaction_factor_q16(-65_536) < config.reaction_factor_q16(-32_768));
    assert!(config.reaction_factor_q16(-32_768) < config.reaction_factor_q16(0));
    assert!(config.maintenance_factor_q16(-65_536) < Fx::ONE_RAW);
    assert!(config.maintenance_factor_q16(65_536) > Fx::ONE_RAW);
    assert_eq!(config.thermal_damage_raw_per_tick(-65_536), 0);
    assert!(config.thermal_damage_raw_per_tick(32_768) > 0);
    assert!(
        config.thermal_damage_raw_per_tick(65_536) > config.thermal_damage_raw_per_tick(32_768)
    );
    assert_eq!(
        config.thermal_damage_raw_per_tick(65_536),
        DEFAULT_THERMAL_DAMAGE_PER_SPAN_RAW
    );
    assert_eq!(
        config.reaction_factor_q16(i32::MIN),
        config.reaction_factor_q16(config.safe_min_raw)
    );
    assert_eq!(
        config.maintenance_factor_q16(i32::MAX),
        config.maintenance_factor_q16(config.safe_max_raw)
    );
    assert!(config.maintenance_cost_at(256, 65_536) > 256);
    assert!(config.maintenance_cost_at(256, -65_536) < 256);

    let invalid = TemperatureConfig {
        safe_min_raw: 0,
        ..config
    };
    assert!(invalid.validate().is_err());

    let mut config = abiotic_config();
    config.abiotic.temperature.maintenance_slope_raw = 65_536;
    config.validate().unwrap();
    config.abiotic.temperature.maintenance_slope_raw = 65_537;
    assert!(config.validate().is_err());
}

#[test]
fn temperature_gate_slows_reactions_monotonically_and_default_is_neutral() {
    let make = |temperature_raw: i32| {
        let mut config = abiotic_config();
        config.initial_cells = 1;
        config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
        config.light_uniform_raw = 65_536;
        config.nutrients_uniform_raw = 24 * 65_536;
        config.temperature_uniform_raw = temperature_raw;
        config.cell = CellConfig {
            initial_energy_raw: 512 * 256,
            ..CellConfig::default()
        };
        Simulation::from_asm(config, CONVERT_ONLY_ASM).unwrap()
    };
    let mut counts = Vec::new();
    for temp in [-65_536, -32_768, 0] {
        let mut sim = make(temp);
        for _ in 0..60 {
            sim.step().unwrap();
            let audit = sim.audit();
            assert!(audit.balanced, "temp {temp}: {audit:?}");
        }
        let quanta = sim.audit().external_energy_input_raw / (176 * 256);
        counts.push(quanta);
        assert!(sim.cells().len() == 1);
    }
    assert!(
        counts[0] < counts[1] && counts[1] < counts[2],
        "reaction quanta must increase monotonically with temperature: {counts:?}"
    );
    assert_eq!(
        counts[2], 10,
        "neutral temperature runs every metabolic tick"
    );
    assert!(counts[0] > 0);
}

#[test]
fn uniform_temperature_respects_a_nonzero_reference_and_current_buffer_edits() {
    let mut config = abiotic_config();
    config.initial_cells = 1;
    config.abiotic.temperature.reference_raw = -Fx::HALF.raw();
    let temp = config.abiotic.temperature;
    let cost = i64::from(config.cell.maintenance_cost_raw);
    let start = Vec2::new(Fx::from_ratio(7, 2), Fx::from_ratio(7, 2));
    let genome = assemble(IDLE_ASM).unwrap();
    let mut sim = Simulation::new_with_founders_at(config, &[genome], Some(&[start])).unwrap();
    let mut baseline = 0;
    let mut damage = 0;
    for (tick, raw) in [0, Fx::ONE_RAW, -Fx::ONE_RAW, 0, 0, 0]
        .into_iter()
        .enumerate()
    {
        // Tick 2 changes only the last sample. Tick 3 chemistry sees a
        // uniform cold field, and the final pass returns to uniform zero.
        if tick == 1 {
            sim.world
                .set_field(FieldChannel::Temperature, 3, 3, Fx::from_raw(raw));
        } else {
            sim.world
                .fill_field(FieldChannel::Temperature, Fx::from_raw(raw));
        }
        sim.step().unwrap();
        let actual = sim
            .world
            .sample_field(FieldChannel::Temperature, start)
            .raw();
        if tick < 2 {
            assert_eq!(actual, raw);
            assert!(temp.thermal_damage_raw_per_tick(raw) > 0);
        }
        baseline += temp.maintenance_cost_at(cost, actual);
        damage += i64::from(temp.thermal_damage_raw_per_tick(actual));
        assert_eq!(sim.counters().maintenance_paid_raw, baseline);
        assert_eq!(sim.counters().thermal_damage_raw, damage);
        assert!(sim.audit().balanced);
        if tick == 2 {
            sim =
                Simulation::from_snapshot_v2(&sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap())
                    .unwrap();
        }
    }
}

#[test]
fn temperature_monotonically_affects_maintenance_and_thermal_damage() {
    let mut maintenance = Vec::new();
    let mut integrity = Vec::new();
    for temp in [0, 32_768, 65_536] {
        let mut config = abiotic_config();
        config.initial_cells = 1;
        config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
        config.temperature_uniform_raw = temp;
        let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
        for _ in 0..10 {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
        }
        maintenance.push(sim.counters().maintenance_paid_raw);
        integrity.push(sim.cells().iter().next().unwrap().membrane_integrity_raw);
        if temp == 0 {
            assert_eq!(sim.counters().thermal_damage_raw, 0);
        } else {
            assert!(sim.counters().thermal_damage_raw > 0);
        }
        assert_eq!(
            sim.counters().thermal_damage_raw,
            i64::from(Fx::ONE_RAW - integrity[integrity.len() - 1])
        );
    }
    assert!(maintenance[0] < maintenance[1] && maintenance[1] < maintenance[2]);
    assert!(integrity[0] > integrity[1] && integrity[1] > integrity[2]);
}

#[test]
fn temperature_cycle_and_patches_are_deterministic_and_audit_closed() {
    let cycle = TemperatureCycle {
        period_ticks: 12,
        high_ticks: 8,
        high_level_raw: 65_536,
        low_level_raw: 0,
    };
    let mut config = abiotic_config();
    config.initial_cells = 1;
    config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
    config.abiotic.temperature_cycle = Some(cycle);
    config.validate().unwrap();
    let mut a = Simulation::from_asm(config.clone(), IDLE_ASM).unwrap();
    let mut b = Simulation::from_asm(config, IDLE_ASM).unwrap();
    for _ in 0..30 {
        a.step().unwrap();
        b.step().unwrap();
        let expected = cycle.level_raw_at(a.tick());
        assert_eq!(
            a.world().get_field(FieldChannel::Temperature, 0, 0).raw(),
            expected
        );
        assert!(a.audit().balanced);
        assert_eq!(a.state_hash(), b.state_hash());
    }

    let mut patch_config = abiotic_config();
    patch_config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
    patch_config.abiotic.temperature_patches = Some(TemperaturePatchPattern {
        seed: 77,
        count: 2,
        radius: 2,
        inside_raw: 32_768,
        outside_raw: -16_384,
    });
    patch_config.abiotic.toxin_patches = Some(ToxinPatchPattern {
        seed: 78,
        count: 2,
        radius: 1,
        inside_raw: 65_536,
        outside_raw: 0,
    });
    patch_config.validate().unwrap();
    let sim = Simulation::from_asm(patch_config.clone(), IDLE_ASM).unwrap();
    let temp_centers = temperature_patch_centers(
        patch_config.abiotic.temperature_patches.as_ref().unwrap(),
        8,
        8,
    );
    let toxin_centers =
        toxin_patch_centers(patch_config.abiotic.toxin_patches.as_ref().unwrap(), 8, 8);
    assert_eq!(
        sim.world()
            .get_field(
                FieldChannel::Temperature,
                temp_centers[0].0,
                temp_centers[0].1
            )
            .raw(),
        32_768
    );
    assert_eq!(
        sim.world()
            .get_field(FieldChannel::Toxins, toxin_centers[0].0, toxin_centers[0].1)
            .raw(),
        65_536
    );
    assert!(sim.audit().balanced);

    let mut conflict = patch_config;
    conflict.abiotic.temperature_cycle = Some(cycle);
    assert!(matches!(
        conflict.validate(),
        Err(SimConfigError::ConflictingTemperaturePatterns)
    ));
}

#[test]
fn new_with_founders_at_places_mixed_genomes_exactly_and_digest_covers_all() {
    let g0 = assemble(G0_ASM).unwrap();
    let g2 = assemble(G2_ASM).unwrap();
    let config = SimConfig {
        initial_cells: 3,
        max_cells: 8,
        world: WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(8),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };
    let positions = [
        Vec2::from_ints(2, 2),
        Vec2::from_ints(4, 4),
        Vec2::from_ints(6, 6),
    ];
    let sim = Simulation::new_with_founders_at(
        config.clone(),
        &[g0.clone(), g2.clone()],
        Some(&positions),
    )
    .unwrap();
    assert_eq!(sim.cells().len(), 3);
    let cells: Vec<_> = sim.cells().iter().collect();
    for (cell, expected) in cells.iter().zip(positions) {
        assert_eq!(cell.position, expected);
    }
    assert_eq!(cells[0].genome, cells[2].genome);
    assert_ne!(cells[0].genome, cells[1].genome);
    assert_eq!(sim.genomes().len(), 2);
    assert!(sim.audit().balanced);

    let mut moved = positions;
    moved[0] = Vec2::from_ints(3, 3);
    let moved_sim =
        Simulation::new_with_founders_at(config.clone(), &[g0.clone(), g2.clone()], Some(&moved))
            .unwrap();
    assert_ne!(sim.genesis_digest(), moved_sim.genesis_digest());
    assert_ne!(sim.state_hash(), moved_sim.state_hash());

    let only_g0 = Simulation::new_with_founders_at(
        config.clone(),
        &[g0.clone(), g0.clone()],
        Some(&positions),
    )
    .unwrap();
    assert_ne!(sim.genesis_digest(), only_g0.genesis_digest());
    assert_eq!(only_g0.genomes().len(), 1);

    assert!(
        Simulation::new_with_founders_at(
            config.clone(),
            std::slice::from_ref(&g0),
            Some(&positions[..2]),
        )
        .is_err()
    );

    let lattice = Simulation::new_with_founders(
        SimConfig {
            initial_cells: 2,
            ..SimConfig::default()
        },
        &[g0, g2],
    )
    .unwrap();
    let expected = founder_positions(2, lattice.world(), lattice.config().initial_spacing);
    let actual: Vec<_> = lattice.cells().iter().map(|cell| cell.position).collect();
    assert_eq!(actual, expected);
}

#[test]
fn abiotic_config_and_counters_survive_exact_snapshot_roundtrip() {
    let mut config = abiotic_config();
    config.initial_cells = 1;
    config.initial_detritus_raw_per_cell = 4 * 65_536;
    config.abiotic.decomposition_rate_q16 = Fx::from_ratio(1, 2);
    config.abiotic.temperature_cycle = Some(TemperatureCycle {
        period_ticks: 24,
        high_ticks: 12,
        high_level_raw: 65_536,
        low_level_raw: 0,
    });
    config.abiotic.oxygen_uniform_raw = 12_345;
    config.abiotic.carbon_dioxide_uniform_raw = 23_456;
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    for _ in 0..14 {
        sim.step().unwrap();
    }
    assert!(sim.counters().decomposition_processed_raw > 0);
    assert!(sim.counters().thermal_damage_raw > 0);
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(snapshot.world_config.abiotic.is_some());
    assert!(snapshot.scheduler.abiotic.is_some());
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.config().abiotic, sim.config().abiotic);
    assert_eq!(restored.counters(), sim.counters());
    assert_eq!(restored.audit(), sim.audit());
    for _ in 0..12 {
        sim.step().unwrap();
        restored.step().unwrap();
        assert_eq!(restored.state_hash(), sim.state_hash());
        assert!(restored.audit().balanced);
    }
}

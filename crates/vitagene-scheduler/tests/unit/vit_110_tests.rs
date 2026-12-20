//! VIT-110 scheduler tests: heritable epigenome, differentiation,
//! oriented/asymmetric division, cost/audit and snapshot/replay compatibility.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_analytics::differentiation_marker;
use vitagene_cell::{CellConfig, LifecycleState};
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_genevm::{Epigenome, EpigenomeInheritanceMode};
use vitagene_genome::assemble;
use vitagene_morphogenesis::{direction_from_vector, heading_for_direction_index};
use vitagene_protocol::snapshot_v2::{DifferentiationConfigV2, SchedulerDifferentiationV2};
use vitagene_world::{Boundary, FieldChannel, WorldConfig};

const DIFF_ASM: &str = "\
GENE Init PRIORITY 200
    LOAD R0, #1
    SILENCE Init
    HALT
END
GENE LightMaster PRIORITY 100 WHEN LIGHT >= 0.5
    EXPRESS LightWorker
    SILENCE DarkWorker
    SILENCE DarkMaster
    HALT
END
GENE DarkMaster PRIORITY 90 WHEN LIGHT < 0.5
    EXPRESS DarkWorker
    SILENCE LightWorker
    SILENCE LightMaster
    HALT
END
GENE LightWorker PRIORITY 10
    HALT
END
GENE DarkWorker PRIORITY 5
    HALT
END
";

const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

const MULTI_IDLE_ASM: &str = "\
GENE A
    HALT
END
GENE B
    HALT
END
GENE C
    HALT
END
GENE D
    HALT
END
";

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "unbalanced at tick {}: matter={} energy={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
}

fn rich_cell_config() -> CellConfig {
    CellConfig {
        initial_energy_raw: 6_000 * 256,
        initial_biomass_raw: 16 * 65_536,
        initial_membrane_raw: 8 * 65_536,
        ..CellConfig::default()
    }
}

fn force_ready(sim: &mut Simulation, id: CellId) {
    let cell = sim.cells.get_mut(id).expect("cell present");
    cell.lifecycle = LifecycleState::ReadyToDivide {
        started_tick: Tick(0),
        ready_tick: Tick(0),
        expires_tick: Tick(100_000),
        genome_len_instructions: 2,
        duration_ticks: 1,
        reserved_b_raw: 8 * 65_536,
        reserved_m_raw: 4 * 65_536,
    };
}

fn step_until_new_birth(sim: &mut Simulation, known: &[CellId]) -> CellId {
    let births = sim.counters().births;
    for _ in 0..6 {
        step_checked(sim);
        if sim.counters().births > births {
            return sim
                .cells()
                .iter()
                .map(|cell| cell.id)
                .find(|id| !known.contains(id))
                .expect("new child cell");
        }
    }
    panic!("no division within six ticks");
}

fn divide_once(
    mut config: SimConfig,
    asm: &str,
    parent_mask: Option<&[bool]>,
    heading_raw: i32,
) -> (Simulation, CellId, CellId) {
    config.initial_cells = 1;
    config.max_cells = 16;
    config.cell = rich_cell_config();
    let mut sim = Simulation::from_asm(config, asm).expect("simulation builds");
    let parent = sim.cells().iter().next().unwrap().id;
    if let Some(mask) = parent_mask {
        let mut epigenome = Epigenome::new(mask.len());
        for (index, active) in mask.iter().copied().enumerate() {
            let _ = epigenome.set_active(index, active);
        }
        sim.vm_states.get_mut(&parent).unwrap().epigenome = epigenome;
    }
    sim.headings.insert(parent, heading_raw);
    force_ready(&mut sim, parent);
    sim.divide_requests.insert(parent);
    let child = step_until_new_birth(&mut sim, &[parent]);
    (sim, parent, child)
}

#[test]
fn same_genome_in_light_gradient_gives_two_stable_differentiated_masks() {
    for mode in [
        EpigenomeInheritanceMode::Reset,
        EpigenomeInheritanceMode::Symmetric,
        EpigenomeInheritanceMode::Asymmetric,
    ] {
        let mut config = SimConfig {
            initial_cells: 2,
            max_cells: 16,
            seed: 110,
            ..SimConfig::default()
        };
        config.world = WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4);
        config.light_gradient = Some(LightGradient {
            min_raw: 0,
            max_raw: LIGHT_FULL_RAW,
            axis: LightAxis::X,
        });
        config.cell = rich_cell_config();
        config.differentiation = DifferentiationConfig {
            epigenome_inheritance: mode,
            ..DifferentiationConfig::default()
        };
        let genome = assemble(DIFF_ASM).expect("diff asm assembles");
        let positions = [
            Vec2::new(Fx::from_int(1), Fx::from_int(4)),
            Vec2::new(Fx::from_int(6), Fx::from_int(4)),
        ];
        let mut sim =
            Simulation::new_with_founders_at(config, &[genome], Some(&positions)).unwrap();
        let dark = sim.cells().iter().next().unwrap().id;
        let bright = sim.cells().iter().nth(1).unwrap().id;

        // Two ticks: first VM tick is tick 2.
        step_checked(&mut sim);
        step_checked(&mut sim);
        let dark_mask = sim.vm_state(dark).unwrap().epigenome.mask().to_vec();
        let bright_mask = sim.vm_state(bright).unwrap().epigenome.mask().to_vec();
        assert_eq!(
            dark_mask,
            vec![false, false, true, false, true],
            "mode={mode:?}"
        );
        assert_eq!(
            bright_mask,
            vec![false, true, false, true, false],
            "mode={mode:?}"
        );
        assert_ne!(dark_mask, bright_mask);
        let dark_marker = sim.differentiation_state(dark).unwrap();
        let bright_marker = sim.differentiation_state(bright).unwrap();
        assert_ne!(dark_marker.mask_digest, bright_marker.mask_digest);
        assert_eq!(dark_marker.active_genes, 2);
        assert_eq!(bright_marker.active_genes, 2);
        assert_eq!(differentiation_marker(&dark_mask), dark_marker);
        assert_eq!(
            dark_marker.kind_tag(),
            (dark_marker.mask_digest & 0xFFFF) as u16
        );

        // Remove the gradient: uniform 0.5 light makes both master promoters
        // inactive/different from their initial niche, yet the latched masks
        // persist because the opposite master was silenced epigenetically.
        sim.world
            .fill_field(FieldChannel::Light, Fx::from_raw(LIGHT_FULL_RAW / 2));
        for _ in 0..10 {
            step_checked(&mut sim);
        }
        assert_eq!(
            sim.vm_state(dark).unwrap().epigenome.mask(),
            dark_mask.as_slice(),
            "dark state must persist after gradient removal mode={mode:?}"
        );
        assert_eq!(
            sim.vm_state(bright).unwrap().epigenome.mask(),
            bright_mask.as_slice(),
            "bright state must persist after gradient removal mode={mode:?}"
        );
    }
}

#[test]
fn symmetric_division_inherits_marks_and_polarity_and_charges_cost() {
    let mask = [true, false, true, true];
    let reset_config = SimConfig {
        differentiation: DifferentiationConfig {
            epigenome_inheritance: EpigenomeInheritanceMode::Reset,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    let sym_config = SimConfig {
        differentiation: DifferentiationConfig {
            epigenome_inheritance: EpigenomeInheritanceMode::Symmetric,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    let heading = heading_for_direction_index(7);
    let (reset_sim, reset_parent, reset_child) =
        divide_once(reset_config, MULTI_IDLE_ASM, Some(&mask), heading);
    let (sym_sim, sym_parent, sym_child) =
        divide_once(sym_config, MULTI_IDLE_ASM, Some(&mask), heading);

    // Reset keeps legacy fresh VmState before its first VM tick.
    assert!(
        reset_sim
            .vm_state(reset_child)
            .unwrap()
            .epigenome
            .mask()
            .is_empty()
    );
    assert_eq!(
        reset_sim.vm_state(reset_parent).unwrap().epigenome.mask(),
        &mask
    );
    assert_eq!(reset_sim.counters().epigenome_inheritance_events, 0);
    assert_eq!(reset_sim.counters().epigenome_inheritance_marks, 0);
    assert_eq!(
        reset_sim.counters().epigenome_inheritance_energy_spent_raw,
        0
    );

    // Symmetric daughter inherits the configured marks and polarity; parent
    // mask is preserved.
    assert_eq!(
        sym_sim.vm_state(sym_parent).unwrap().epigenome.mask(),
        &mask
    );
    assert_eq!(sym_sim.vm_state(sym_child).unwrap().epigenome.mask(), &mask);
    assert_eq!(sym_sim.cell_heading_raw(sym_child), Some(heading));
    assert_eq!(sym_sim.cell_polarity(sym_child).unwrap().direction_index, 7);
    let expected_cost = 4 * i64::from(DEFAULT_EPIGENOME_INHERITANCE_COST_PER_MARK_RAW);
    assert_eq!(sym_sim.counters().epigenome_inheritance_events, 1);
    assert_eq!(sym_sim.counters().epigenome_inheritance_marks, 4);
    assert_eq!(
        sym_sim.counters().epigenome_inheritance_energy_spent_raw,
        expected_cost
    );
    assert_eq!(
        sym_sim.heat_raw() - reset_sim.heat_raw(),
        expected_cost,
        "inheritance cost must be charged exactly into heat"
    );
    assert_eq!(
        i64::from(reset_sim.cells().get(reset_parent).unwrap().energy_raw)
            - i64::from(sym_sim.cells().get(sym_parent).unwrap().energy_raw),
        expected_cost,
        "inheritance cost is paid by the parent cell"
    );
    assert!(sym_sim.audit().balanced);
    assert_eq!(sym_sim.audit().energy_residual_raw, 0);
    assert_eq!(sym_sim.audit().matter_residual_raw, 0);
}

#[test]
fn asymmetric_division_gives_two_daughters_different_complementary_marks() {
    let mask = [true, false, true, true];
    let config = SimConfig {
        differentiation: DifferentiationConfig {
            epigenome_inheritance: EpigenomeInheritanceMode::Asymmetric,
            oriented_division: true,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    let heading = heading_for_direction_index(3);
    let (sim, parent, child) = divide_once(config.clone(), MULTI_IDLE_ASM, Some(&mask), heading);
    let parent_mask = sim.vm_state(parent).unwrap().epigenome.mask().to_vec();
    let child_mask = sim.vm_state(child).unwrap().epigenome.mask().to_vec();
    assert_ne!(parent_mask, child_mask);
    assert_eq!(parent_mask.len(), 4);
    assert_eq!(child_mask.len(), 4);
    for (a, b) in parent_mask.iter().zip(&child_mask) {
        assert_ne!(a, b, "asymmetric poles must be complementary");
    }
    // Axis direction index 3 (odd parity): pole 0 keeps even/odd mapping.
    assert_eq!(parent_mask, vec![false, false, false, true]);
    assert_eq!(child_mask, vec![true, true, true, false]);
    assert_eq!(sim.cell_heading_raw(child), Some(heading));
    assert_eq!(sim.counters().epigenome_inheritance_events, 1);
    assert_eq!(sim.counters().epigenome_inheritance_marks, 4);
    assert_eq!(sim.counters().oriented_divisions, 1);
    assert!(sim.audit().balanced);

    // Repeating the same scenario is deterministic.
    let (again, again_parent, again_child) =
        divide_once(config.clone(), MULTI_IDLE_ASM, Some(&mask), heading);
    assert_eq!(again.state_hash(), sim.state_hash());
    assert_eq!(
        again.vm_state(again_parent).unwrap().epigenome.mask(),
        parent_mask
    );
    assert_eq!(
        again.vm_state(again_child).unwrap().epigenome.mask(),
        child_mask
    );

    // Changing the axis parity swaps which loci are retained on the parent.
    let (even_sim, even_parent, even_child) = divide_once(
        config,
        MULTI_IDLE_ASM,
        Some(&mask),
        heading_for_direction_index(2),
    );
    assert_eq!(
        even_sim.vm_state(even_parent).unwrap().epigenome.mask(),
        &[true, true, true, false]
    );
    assert_eq!(
        even_sim.vm_state(even_child).unwrap().epigenome.mask(),
        &[false, false, false, true]
    );
}

#[test]
fn asymmetric_reserve_shares_are_configurable_and_audit_balanced() {
    let mut config = SimConfig {
        differentiation: DifferentiationConfig {
            division_energy_child_share_q16: 49_152, // 0.75 to child
            division_matter_child_share_q16: 16_384, // 0.25 to child
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    config.initial_cells = 1;
    config.max_cells = 16;
    config.cell = rich_cell_config();
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let parent = sim.cells().iter().next().unwrap().id;
    force_ready(&mut sim, parent);
    let energy_before_divide = i64::from(sim.cells().get(parent).unwrap().energy_raw);
    sim.divide_requests.insert(parent);
    let child = step_until_new_birth(&mut sim, &[parent]);
    let parent_cell = sim.cells().get(parent).unwrap();
    let child_cell = sim.cells().get(child).unwrap();
    let remaining_after_split =
        i64::from(parent_cell.energy_raw) + i64::from(child_cell.energy_raw);
    assert!(
        remaining_after_split
            <= energy_before_divide - i64::from(sim.config().cell.division_cost_raw)
    );
    assert_eq!(
        i64::from(child_cell.energy_raw),
        (remaining_after_split * 49_152) / 65_536
    );
    assert_eq!(
        i64::from(parent_cell.energy_raw),
        remaining_after_split - i64::from(child_cell.energy_raw)
    );
    assert!(child_cell.energy_raw != parent_cell.energy_raw);
    assert_eq!(child_cell.b_raw, 8 * 65_536);
    assert_eq!(parent_cell.b_raw, 8 * 65_536);
    assert!(sim.audit().balanced);
}

#[test]
fn division_geometry_uses_the_smaller_parent_for_later_births_in_the_same_tick() {
    let config = SimConfig {
        ruleset: Ruleset::EcologyV3,
        initial_cells: 2,
        max_cells: 4,
        cell: rich_cell_config(),
        differentiation: DifferentiationConfig {
            oriented_division: true,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    // Along +X the second daughter would sit 2.2 units from the first
    // parent. It fits after that parent's radius drops from sqrt(2) to 1.
    let positions = [
        Vec2::new(Fx::from_ratio(49, 4), Fx::from_int(8)),
        Vec2::from_ints(8, 8),
    ];
    let mut sim =
        Simulation::new_with_founders_at(config, &[assemble(IDLE_ASM).unwrap()], Some(&positions))
            .unwrap();
    let parents = [CellId(1), CellId(2)];
    for parent in parents {
        sim.headings.insert(parent, heading_for_direction_index(0));
        force_ready(&mut sim, parent);
        sim.divide_requests.insert(parent);
    }
    step_until_new_birth(&mut sim, &parents);
    assert_eq!(sim.counters().births, 2);
    let second = sim.cells().get(parents[1]).unwrap();
    let birth = sim
        .tick_capture()
        .divisions
        .iter()
        .find(|birth| birth.parent_cell_id == second.id.raw())
        .unwrap();
    let daughter = sim.cells().get(CellId(birth.child_cell_id)).unwrap();
    let physics = &sim.config().physics;
    let distance = cell_radius(second, physics)
        .saturating_add(cell_radius(daughter, physics))
        .saturating_add(sim.config().morphogenesis_config().division_spawn_gap);
    assert_eq!(
        sim.world()
            .min_image_delta(second.position, daughter.position),
        Vec2::new(distance, Fx::ZERO)
    );
}

#[test]
fn division_geometry_checks_parent_clearance_after_wrapping_on_a_narrow_torus() {
    let config = SimConfig {
        ruleset: Ruleset::EcologyV3,
        world: WorldConfig::new(3, 8, Fx::ONE)
            .with_chunk_size(1)
            .with_boundary(Boundary::Toroidal),
        differentiation: DifferentiationConfig {
            oriented_division: true,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    let (sim, parent, child) = divide_once(config, IDLE_ASM, None, heading_for_direction_index(0));
    let parent = sim.cells().get(parent).unwrap();
    let child = sim.cells().get(child).unwrap();
    let delta = sim.world().min_image_delta(parent.position, child.position);
    let dx = i128::from(delta.x.raw());
    let dy = i128::from(delta.y.raw());
    let physics = &sim.config().physics;
    let min_distance = cell_radius(parent, physics).saturating_add(cell_radius(child, physics));
    assert!(
        dx * dx + dy * dy >= i128::from(min_distance.raw()).pow(2),
        "daughter overlaps its parent across the seam: {delta:?} < {min_distance:?}"
    );
}

#[test]
fn division_geometry_keeps_previous_rules_explicit_on_the_same_narrow_torus() {
    for ruleset in [Ruleset::Legacy, Ruleset::Ecology] {
        let config = SimConfig {
            ruleset,
            world: WorldConfig::new(3, 8, Fx::ONE)
                .with_chunk_size(1)
                .with_boundary(Boundary::Toroidal),
            differentiation: DifferentiationConfig {
                oriented_division: true,
                ..DifferentiationConfig::default()
            },
            ..SimConfig::default()
        };
        let (sim, parent, child) =
            divide_once(config, IDLE_ASM, None, heading_for_direction_index(0));
        let parent = sim.cells().get(parent).unwrap();
        let child = sim.cells().get(child).unwrap();
        let offset = sim.world().min_image_delta(parent.position, child.position);
        assert_eq!(offset.y, Fx::ZERO);
        assert_eq!(
            offset.x,
            sim.config()
                .morphogenesis_config()
                .division_spawn_gap
                .saturating_sub(Fx::ONE)
        );
        let body = sim
            .bodies()
            .iter()
            .find(|body| body.id == parent.id)
            .unwrap();
        assert!(body.radius > parent.radius);
        let snapshot = sim.to_snapshot_v2_complete(crate::HOST_WORLD_ID).unwrap();
        assert_eq!(snapshot.world_config.ruleset_version, ruleset as u32);
        let loaded = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(loaded.state_hash(), sim.state_hash());
        assert_eq!(loaded.bodies(), sim.bodies());
    }
}

#[test]
fn division_geometry_refuses_a_tiny_torus_before_mutation_and_preserves_reserves() {
    let config = SimConfig {
        ruleset: Ruleset::EcologyV3,
        initial_cells: 1,
        max_cells: 2,
        cell: rich_cell_config(),
        world: WorldConfig::new(2, 2, Fx::ONE)
            .with_chunk_size(1)
            .with_boundary(Boundary::Toroidal),
        offspring: vitagene_evolution::OffspringConfig::with_mutation(1_000_000),
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let parent = sim.cells().iter().next().unwrap().id;
    force_ready(&mut sim, parent);
    let lifecycle = sim.cells().get(parent).unwrap().lifecycle.clone();
    let rng = sim.rng_mutation;
    sim.divide_requests.insert(parent);
    for _ in 0..6 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.counters().division_attempts, 1);
    assert_eq!(sim.counters().division_rejections, 1);
    assert_eq!(sim.counters().births, 0);
    assert_eq!(sim.counters().division_energy_spent_raw, 0);
    assert_eq!(sim.cells().get(parent).unwrap().lifecycle, lifecycle);
    assert_eq!(sim.rng_mutation, rng);
    assert_eq!(sim.genomes().len(), 1);
    assert_eq!(sim.bodies().len(), 1);
    assert!(sim.divide_requests.is_empty());
}

#[test]
fn division_geometry_matches_cell_pools_on_the_tick_of_an_asymmetric_split() {
    let config = SimConfig {
        ruleset: Ruleset::EcologyV3,
        initial_cells: 1,
        max_cells: 2,
        cell: rich_cell_config(),
        differentiation: DifferentiationConfig {
            division_energy_child_share_q16: 49_152,
            division_matter_child_share_q16: 16_384,
            ..DifferentiationConfig::default()
        },
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
    let parent = sim.cells().iter().next().unwrap().id;
    // Transfer 4 q from the field so the free pools split 3:1 while
    // structural biomass and membrane split evenly by reservation.
    let amount = Fx::from_int(4);
    let channel = FieldChannel::Nutrients;
    let available = sim.world().get_field(channel, 0, 0);
    sim.world
        .set_field(channel, 0, 0, available.saturating_sub(amount));
    sim.cells.get_mut(parent).unwrap().n_raw = amount.raw();
    force_ready(&mut sim, parent);
    sim.divide_requests.insert(parent);
    let child = step_until_new_birth(&mut sim, &[parent]);
    let physics = &sim.config().physics;
    for (id, nutrients) in [(child, 1), (parent, 3)] {
        let cell = sim.cells().get(id).unwrap();
        let body = sim.bodies().iter().find(|body| body.id == id).unwrap();
        assert_eq!(cell.n_raw, Fx::from_int(nutrients).raw());
        assert_eq!(
            (body.mass, body.radius),
            (cell_mass(cell, physics), cell_radius(cell, physics)),
            "body out of sync immediately after division for {id:?}"
        );
    }
}

#[test]
fn oriented_division_builds_reproducible_chain_of_four_along_heading_on_torus_and_walled() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let run = || {
            let mut config = SimConfig {
                initial_cells: 1,
                max_cells: 32,
                seed: 110,
                light_uniform_raw: 0,
                nutrients_uniform_raw: 0,
                initial_fuel_raw_per_cell: 0,
                initial_detritus_raw_per_cell: 0,
                ..SimConfig::default()
            };
            config.world = WorldConfig::new(64, 64, Fx::ONE)
                .with_chunk_size(8)
                .with_boundary(boundary);
            config.cell = rich_cell_config();
            config.differentiation = DifferentiationConfig {
                oriented_division: true,
                ..DifferentiationConfig::default()
            };
            let mut sim = Simulation::from_asm(config, IDLE_ASM).unwrap();
            let founder = sim.cells().iter().next().unwrap().id;
            let heading = heading_for_direction_index(4); // +Y
            sim.headings.insert(founder, heading);
            let mut chain = vec![founder];
            for _ in 0..3 {
                let tip = *chain.last().unwrap();
                let known = chain.clone();
                force_ready(&mut sim, tip);
                sim.divide_requests.insert(tip);
                let child = step_until_new_birth(&mut sim, &known);
                assert_eq!(sim.cell_heading_raw(child), Some(heading));
                let tip_pos = sim.cells().get(tip).unwrap().position;
                let child_pos = sim.cells().get(child).unwrap().position;
                let delta = sim.world().min_image_delta(tip_pos, child_pos);
                assert_eq!(delta.x.raw(), 0, "chain must stay on heading axis");
                assert!(delta.y.raw() > 0, "daughter must be placed along +Y");
                chain.push(child);
                // Walls/torus/non-overlap invariant across all live cells.
                for (index, &a) in chain.iter().enumerate() {
                    for &b in &chain[index + 1..] {
                        let ca = sim.cells().get(a).unwrap();
                        let cb = sim.cells().get(b).unwrap();
                        let d = sim.world().min_image_delta(ca.position, cb.position);
                        let dx = i128::from(d.x.raw());
                        let dy = i128::from(d.y.raw());
                        let min_r = i128::from(
                            cell_radius(ca, &sim.config().physics)
                                .saturating_add(cell_radius(cb, &sim.config().physics))
                                .raw(),
                        );
                        assert!(
                            dx * dx + dy * dy >= min_r * min_r,
                            "cells overlap boundary={boundary:?}"
                        );
                        if boundary == Boundary::Walled {
                            let extent = sim.world().world_size();
                            for c in [ca, cb] {
                                assert!(c.position.x.raw() >= 0);
                                assert!(c.position.y.raw() >= 0);
                                assert!(c.position.x.raw() < extent.x.raw());
                                assert!(c.position.y.raw() < extent.y.raw());
                            }
                        }
                    }
                }
            }
            assert_eq!(sim.cells().len(), 4);
            assert_eq!(sim.counters().oriented_divisions, 3);
            // Strictly increasing Y in birth order, identical X.
            let xs: Vec<i32> = chain
                .iter()
                .map(|&id| sim.cells().get(id).unwrap().position.x.raw())
                .collect();
            let ys: Vec<i32> = chain
                .iter()
                .map(|&id| sim.cells().get(id).unwrap().position.y.raw())
                .collect();
            assert!(xs.windows(2).all(|pair| pair[0] == pair[1]));
            assert!(ys.windows(2).all(|pair| pair[0] < pair[1]));
            sim.state_hash()
        };
        let hash_a = run();
        let hash_b = run();
        assert_eq!(
            hash_a, hash_b,
            "boundary={boundary:?} must be deterministic"
        );
    }
}

#[test]
fn differentiation_snapshot_v2_restore_replay_and_legacy_fields() {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        seed: 110,
        differentiation: DifferentiationConfig {
            epigenome_inheritance: EpigenomeInheritanceMode::Symmetric,
            oriented_division: true,
            inheritance_cost_per_mark_raw: 512,
            division_energy_child_share_q16: 40_960,
            division_matter_child_share_q16: 24_576,
        },
        ..SimConfig::default()
    };
    config.cell = rich_cell_config();
    let mut sim = Simulation::from_asm(config, MULTI_IDLE_ASM).unwrap();
    let parent = sim.cells().iter().next().unwrap().id;
    let mut epistem = Epigenome::new(4);
    epistem.silence(1);
    sim.vm_states.get_mut(&parent).unwrap().epigenome = epistem;
    sim.headings.insert(parent, heading_for_direction_index(5));
    force_ready(&mut sim, parent);
    sim.divide_requests.insert(parent);
    let child = step_until_new_birth(&mut sim, &[parent]);
    for _ in 0..8 {
        step_checked(&mut sim);
    }
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert_eq!(
        snapshot.world_config.differentiation,
        Some(DifferentiationConfigV2 {
            epigenome_inheritance: 1,
            oriented_division: true,
            inheritance_cost_per_mark_raw: 512,
            division_energy_child_share_q16: 40_960,
            division_matter_child_share_q16: 24_576,
        })
    );
    assert!(matches!(
        snapshot.scheduler.differentiation,
        Some(SchedulerDifferentiationV2 {
            epigenome_inheritance_events: 1,
            epigenome_inheritance_marks: 4,
            epigenome_inheritance_energy_spent_raw: 2048,
            oriented_divisions: 1,
        })
    ));
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.audit(), sim.audit());
    assert_eq!(
        restored.replay_log().snapshot(),
        sim.replay_log().snapshot()
    );
    assert_eq!(
        restored.vm_state(child).unwrap().epigenome.mask(),
        sim.vm_state(child).unwrap().epigenome.mask()
    );
    assert_eq!(
        restored.cell_heading_raw(child),
        sim.cell_heading_raw(child)
    );
    assert_eq!(
        restored.counters().epigenome_inheritance_energy_spent_raw,
        2048
    );
    assert_eq!(restored.counters().oriented_divisions, 1);

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..12 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }

    // Legacy default config keeps the additive snapshot fields absent.
    let mut legacy = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        seed: 110,
        ..SimConfig::default()
    };
    legacy.cell = rich_cell_config();
    let legacy_sim = Simulation::from_asm(legacy, IDLE_ASM).unwrap();
    let legacy_snapshot = legacy_sim
        .to_snapshot_v2(crate::host::HOST_WORLD_ID)
        .unwrap();
    assert!(legacy_snapshot.world_config.differentiation.is_none());
    assert!(legacy_snapshot.scheduler.differentiation.is_none());
    assert_eq!(
        legacy_sim.state_hash(),
        Simulation::from_snapshot_v2(&legacy_snapshot)
            .unwrap()
            .state_hash()
    );
}

#[test]
fn direction_helpers_and_empty_mask_asymmetry_do_not_panic() {
    assert_eq!(direction_from_vector(0, 0), 0);
    let empty = Epigenome::default();
    let poles = (
        empty.asymmetric_pole(0, 0, 0),
        empty.asymmetric_pole(0, 0, 1),
    );
    assert!(poles.0.mask().is_empty() && poles.1.mask().is_empty());
    let long = empty.asymmetric_pole(64, 255, 17);
    assert_eq!(long.mask().len(), 64);
}

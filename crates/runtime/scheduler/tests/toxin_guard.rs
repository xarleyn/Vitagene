//! VIT-223. Exercise the same founder with and without its paid response to X.
//! Isolated, mutation-free trials. The two 64-unit pilots remain regression cases.
//! The 192-unit trial uses the field settings of filter_bay without its full roster.
use vitagene_cell::{
    DeathCause,
    units::{q_raw, u_raw},
};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genevm::{ActionIntent, CellActions, GeneVm, SenseInputs, VmConfig};
use vitagene_genome::{Channel, ScanChannel, assemble};
use vitagene_metabolism::{REACTION_DETOXIFICATION, ResourceKind};
use vitagene_scheduler::{
    LightCycle, Ruleset, SimConfig, Simulation, ToxinPatchPattern, toxin_patch_centers,
};
use vitagene_world::{FieldChannel, WorldConfig};

const MANTLE: &str = include_str!("../../../../assets/genomes/defense/mantle.asm");
const FIRST: CellId = CellId(1);
const DAY: u64 = 300;
const PATCH_X: i32 = q_raw(4);

#[derive(Clone, Copy)]
enum Grid {
    Pilot16,
    Pilot32,
    FilterBay32,
}

const GRIDS: [Grid; 3] = [Grid::Pilot16, Grid::Pilot32, Grid::FilterBay32];

fn control() -> String {
    assert!(!MANTLE.contains("R14"));
    MANTLE
        .replace("REINFORCE R0", "LOAD R14, #0")
        .replace("REPAIR R0", "LOAD R14, #0")
}

fn bay(grid: Grid, x: i32) -> (SimConfig, Vec2) {
    // Centre the founder on the first patch of each grid and keep the same
    // position in the clean-water arm.
    let (side, width, stock, seed, radius, centers) = match grid {
        Grid::Pilot16 => (16, 4, 24, 46_972, 3, [(5, 5), (10, 10)]),
        Grid::Pilot32 => (32, 2, 48, 4_551_958, 4, [(11, 11), (21, 21)]),
        Grid::FilterBay32 => (32, 6, 48, 4_551_958, 4, [(11, 11), (21, 21)]),
    };
    let mut cfg = SimConfig {
        world: WorldConfig::new(side, side, Fx::from_int(width)).with_chunk_size(16),
        initial_cells: 1,
        nutrients_uniform_raw: q_raw(stock),
        light_cycle: Some(LightCycle {
            period_ticks: DAY,
            on_ticks: 240,
            on_level_raw: Fx::ONE_RAW,
            off_level_raw: 0,
        }),
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    cfg.offspring.mutation_enabled = false;
    cfg.abiotic.oxygen_uniform_raw = q_raw(4);
    cfg.abiotic.carbon_dioxide_uniform_raw = q_raw(stock);
    cfg.abiotic.decomposition_rate_q16 = Fx::from_ratio(1, 512);
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(FieldChannel::Oxygen, Fx::from_ratio(1, 16))
        .with_diffusion_rate(FieldChannel::CarbonDioxide, Fx::from_ratio(1, 16));
    let patch = ToxinPatchPattern {
        seed,
        count: 2,
        radius,
        inside_raw: x,
        outside_raw: 0,
    };
    assert_eq!(toxin_patch_centers(&patch, side, side), centers);
    cfg.abiotic.toxin_patches = Some(patch);
    let center = |axis: u32| axis as i32 * width + width / 2;
    (
        cfg,
        Vec2::from_ints(center(centers[0].0), center(centers[0].1)),
    )
}

fn start(grid: Grid, source: &str, x: i32) -> Simulation {
    let (cfg, pos) = bay(grid, x);
    let sim =
        Simulation::new_with_founders_at(cfg, &[assemble(source).unwrap()], Some(&[pos])).unwrap();
    assert_eq!(sim.cells().get(FIRST).unwrap().energy_raw, u_raw(512));
    sim
}

#[test]
fn shared_marker_lets_ink_sail_track_needle_without_shielding_mantle_from_bites() {
    let ink = include_str!("../../../../assets/genomes/defense/ink_sail.asm");
    let needle = include_str!("../../../../assets/genomes/reference/g19_needle.asm");
    let marker = "NONCODING 4B494E310100014F024F034F044F054F064F074F084F";
    for (source, range) in [(MANTLE.replace(marker, ""), 2), (MANTLE.to_string(), 4)] {
        let (mut cfg, _) = bay(Grid::Pilot16, PATCH_X);
        cfg.initial_cells = 3;
        let programs = [
            assemble(ink).unwrap(),
            assemble(&source).unwrap(),
            assemble(needle).unwrap(),
        ];
        let positions = [
            Vec2::from_ints(22, 22),
            Vec2::from_ints(24, 22),
            Vec2::from_ints(22, 26),
        ];
        let mut sim = Simulation::new_with_founders_at(cfg, &programs, Some(&positions)).unwrap();
        let sense = sim.sense_inputs(FIRST).unwrap();
        assert_eq!(
            sense.scan_value(ScanChannel::NonKinNearestDist),
            q_raw(range)
        );
        let sums = sim.gas_inventory().unwrap().closed_sums();
        let mut discharge = 0;
        let mut bites = 0;
        for _ in 0..24 {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
            for event in &sim.tick_capture().excretions {
                assert_eq!(event.cell_id, FIRST);
                discharge += event.amount_raw;
            }
            for contact in &sim.tick_capture().contacts {
                assert_eq!((contact.source, contact.target), (CellId(3), CellId(2)));
                assert!(contact.digest && contact.energy_received_raw > 0);
                assert!(contact.mitigated_raw > 0);
                bites += 1;
            }
        }
        assert_eq!(discharge, q_raw(1));
        assert_eq!(bites, 4);
    }
}

fn step(sim: &mut Simulation) {
    let before = sim.audit().matter_by_resource[ResourceKind::Toxin.index()];
    let sums = sim.gas_inventory().unwrap().closed_sums();
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(audit.balanced);
    assert_eq!(
        audit.matter_by_resource[ResourceKind::Toxin.index()],
        before
    );
    assert_eq!(sim.world().field_total_raw(FieldChannel::Toxins), before);
    let activity = sim.gas_activity();
    assert_eq!(activity.toxin_absorbed_raw, 0);
    assert!(
        activity
            .flows
            .iter()
            .all(|flow| flow.reaction_id != REACTION_DETOXIFICATION)
    );
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
    assert!(sim.cells().iter().all(|cell| cell.x_raw == 0));
    assert_eq!(sim.counters().vm_faults, 0);
}

#[test]
fn both_local_x_and_existing_damage_are_required() {
    let active = assemble(MANTLE).unwrap();
    let inactive = assemble(&control()).unwrap();
    for x in [0, PATCH_X] {
        for damage in [0, q_raw(1) / 32] {
            let input = SenseInputs::new()
                .with_channel(Channel::Age, q_raw(2))
                .with_channel(Channel::Light, Fx::ONE_RAW)
                .with_channel(Channel::Damage, damage)
                .with_channel(Channel::Toxins, x);
            let mut guards = CellActions::new();
            let mut baseline = CellActions::new();
            let mut vm = GeneVm::with_fuel(VmConfig::default(), u_raw(512));
            let mut other = GeneVm::with_fuel(VmConfig::default(), u_raw(512));
            let run = vm.run_tick(&active, &input, &mut guards);
            let reference = other.run_tick(&inactive, &input, &mut baseline);
            assert_eq!(run.total_fuel_spent, reference.total_fuel_spent);
            assert_eq!(run.executed_instructions, reference.executed_instructions);
            assert_eq!(vm.state.registers, other.state.registers);
            let mut expected = Vec::new();
            if x > 0 && damage > 0 {
                expected.push(ActionIntent::Reinforce { amount: q_raw(1) });
                expected.push(ActionIntent::Repair { amount: q_raw(1) });
            }
            expected.extend_from_slice(baseline.as_slice());
            assert_eq!(guards.as_slice(), expected);
        }
    }
}

#[test]
fn first_hit_precedes_a_paid_repair_and_the_next_hit_spends_the_layer() {
    for grid in GRIDS {
        let mut active = start(grid, MANTLE, PATCH_X);
        let mut inactive = start(grid, &control(), PATCH_X);
        step(&mut active);
        step(&mut inactive);
        let wound = active.cells().get(FIRST).unwrap().damage_raw;
        assert_eq!(wound, q_raw(1) / 32);
        assert_eq!(active.audit(), inactive.audit());
        assert_eq!(active.counters().reinforces, 0);

        step(&mut active);
        step(&mut inactive);
        assert_eq!(active.cells().get(FIRST).unwrap().damage_raw, 0);
        assert_eq!(inactive.cells().get(FIRST).unwrap().damage_raw, 2 * wound);
        let dose = active.tick_capture().toxin_damage[0];
        assert_eq!((dose.applied_raw, dose.mitigated_raw), (0, wound));
        let ward = active.tick_capture().reinforcements[0];
        assert_eq!(ward.energy_spent_raw, i64::from(u_raw(4)));
        let cost = active.config().cell.repair_cost_raw(wound);
        assert_eq!(active.counters().repair_energy_spent_raw, cost);
        let extra = ward.energy_spent_raw + cost;
        assert_eq!(active.audit().heat_raw - inactive.audit().heat_raw, extra);
        assert_eq!(
            inactive.audit().cell_free_energy_raw - active.audit().cell_free_energy_raw,
            extra
        );
    }
}

#[test]
fn clean_water_does_not_trigger_defence_or_change_the_economy() {
    for grid in GRIDS {
        let mut active = start(grid, MANTLE, 0);
        let mut inactive = start(grid, &control(), 0);
        for _ in 0..DAY {
            step(&mut active);
            step(&mut inactive);
            assert_eq!(active.audit(), inactive.audit());
            assert_eq!(
                active.counters().vm_instructions,
                inactive.counters().vm_instructions
            );
            assert_eq!(active.counters().births, inactive.counters().births);
        }
        assert_eq!(active.counters().reinforces, 0);
        assert_eq!(active.counters().repairs, 0);
        assert_eq!(active.cells().len(), 4);
    }
}

#[test]
fn protected_founder_survives_and_daughters_build_their_own_layers() {
    compare_exposed_lines(Grid::Pilot16, 160, 158, 3351);
    compare_exposed_lines(Grid::Pilot32, 158, 162, 3454);
}

#[test]
fn isolated_filter_bay_line_survives_a_full_day_and_night() {
    compare_exposed_lines(Grid::FilterBay32, 158, 163, 3461);
}

fn compare_exposed_lines(grid: Grid, death_tick: u64, repair_raw: u64, damage_raw: u64) {
    let mut active = start(grid, MANTLE, PATCH_X);
    let mut inactive = start(grid, &control(), PATCH_X);
    // A hurt control keeps paying to evaluate its response. Separately test a
    // dormant promoter so that repeated dispatch cannot explain the death.
    let mut dormant = start(grid, &MANTLE.replace("TOXINS > 0", "TOXINS < 0"), PATCH_X);
    let mut death = None;
    let mut dormant_death = None;
    for tick in 1..=DAY {
        step(&mut active);
        step(&mut inactive);
        step(&mut dormant);
        for birth in &active.tick_capture().divisions {
            assert_eq!(birth.parent_genome_id, birth.child_genome_id);
            assert!(
                active
                    .reinforcement_of(CellId(birth.child_cell_id))
                    .is_none()
            );
        }
        for (arm, outcome) in [(&inactive, &mut death), (&dormant, &mut dormant_death)] {
            for event in &arm.tick_capture().deaths {
                if event.cell_id == FIRST.0 {
                    *outcome = Some((tick, event.cause));
                }
            }
        }
    }
    assert!(
        matches!(dormant_death, Some((_, DeathCause::ToxinDamage))),
        "{dormant_death:?}"
    );
    assert_eq!(death, Some((death_tick, DeathCause::ToxinDamage)));
    if matches!(grid, Grid::Pilot32 | Grid::FilterBay32) {
        assert_eq!(dormant_death, death);
        assert_eq!(dormant.cells().len(), 1);
    }
    assert_eq!(active.cells().len(), 4);
    assert_eq!(inactive.cells().len(), 2);
    assert_eq!(active.counters().deaths, 0);
    assert_eq!(inactive.counters().reinforces, 0);
    assert_eq!(inactive.counters().repairs, 0);
    let founder = &active.career(FIRST).unwrap().counts;
    assert_eq!(founder.reinforce_raw, u_raw(12) as u64);
    assert_eq!(founder.repair_raw, repair_raw);
    assert_eq!(founder.damage_taken_raw, damage_raw);
    for id in active.cells().ids() {
        let counts = &active.career(id).unwrap().counts;
        assert!(counts.reinforce_raw > 0 && counts.repair_raw > 0);
        assert!(counts.damage_taken_raw < inactive.career(FIRST).unwrap().counts.damage_taken_raw);
        assert_eq!(counts.healed_raw, counts.damage_taken_raw);
    }
}

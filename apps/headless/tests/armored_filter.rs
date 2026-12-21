//! VIT-228. Paired starts, no intervention after genesis.
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{
    FounderLoad, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use std::{collections::BTreeSet, path::PathBuf};
use vitagene_cell::{
    DeathCause,
    units::{Q_RAW, q_raw},
};
use vitagene_core::{CellId, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{DamageKind, Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::Toxins;

const ARMOR: &str = include_str!("../../../assets/genomes/defense/armored_filter.asm");
const FILTER: &str = include_str!("../../../assets/genomes/defense/filter.asm");
const FIRST: CellId = CellId(1);
const DAY: u64 = 300;
const SOLO_DAYS: u64 = 4;
const BAY_DAYS: u64 = 12;
const CLEAN: i32 = 0;
const PATCH: i32 = 4;
const STRESS: i32 = 16;
const CALIBRATION: [u64; 3] = [42, 43, 44];
const HOLDOUT: [u64; 3] = [101, 202, 303];
// Centre of one of the two original patches on the 32x32 grid with pitch 6.
const START: Vec2 = Vec2::from_ints(69, 69);
const DETOX: u8 = 6; // ADR-0034, X + O2 => N + CO2.
const X: usize = 5; // ADR-0009 matter ledger.

fn setup() -> (FounderLoad, SimConfig) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join("scenarios/filter_bay.json").to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, Ruleset::EcologyV4);
    assert_eq!(cfg.light_cycle.unwrap().period_ticks, DAY);
    (
        load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &cfg).unwrap(),
        cfg,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Variant {
    Original,
    Armored,
    NoWall,
    NoPigment,
    Passive,
    NoDispatch,
    RepairOnly,
    CoverOnly,
    Store,
    LaterDivision,
}

impl Variant {
    fn source(self) -> String {
        let mut source = ARMOR.to_owned();
        let mut replace = |from: &str, to: &str| {
            assert_eq!(source.matches(from).count(), 1);
            source = source.replace(from, to);
        };
        assert!(!ARMOR.contains("R15"));
        // LOAD costs the same two VM units as each disabled instruction.
        match self {
            Self::Original => return FILTER.to_owned(),
            Self::Armored => {}
            Self::NoWall => replace("WALL 0.0625", "WALL 0"),
            Self::NoPigment => replace("COOL 1 DARK 0.5", "COOL 0 DARK 0"),
            Self::Passive | Self::RepairOnly | Self::CoverOnly => {
                if self != Self::CoverOnly {
                    replace("REINFORCE R0", "LOAD R15, #0");
                }
                if self != Self::RepairOnly {
                    replace("REPAIR R0", "LOAD R15, #0");
                }
            }
            // A second control avoids the cost of repeatedly dispatching an
            // ineffective response while damage stays above the threshold.
            Self::NoDispatch => replace("DAMAGE >= 0.125", "DAMAGE > 1"),
            Self::Store => replace("CONVERT R0, 5, 0", "LOAD R15, #0"),
            Self::LaterDivision => replace("ENERGY >= 1280", "ENERGY >= 1350"),
        }
        assert_eq!(
            assemble(&source).unwrap().instruction_count(),
            assemble(ARMOR).unwrap().instruction_count()
        );
        source
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
struct Solo {
    death: Option<(u64, DeathCause)>,
    extinct: Option<u64>,
    first_birth: Option<u64>,
    births: u64,
    live: usize,
    uptake: i64,
    cleaned: i64,
    child_cleaned: i64,
    wall: i64,
    pigment: i64,
    cover: i64,
    wound: i64,
    child_cover: u64,
    envelope_cost: u64,
    repair_cost: u64,
    reinforce_cost: u64,
    vm_cost: u64,
    hash: String,
}

fn solo(variant: Variant, x: i32) -> Solo {
    let (_, mut cfg) = setup();
    cfg.initial_cells = 1;
    cfg.offspring.mutation_enabled = false;
    cfg.abiotic.toxin_patches = None;
    cfg.toxins_uniform_raw = q_raw(x);
    let genome = assemble(&variant.source()).unwrap();
    let mut sim = Simulation::new_with_founders_at(cfg, &[genome], Some(&[START])).unwrap();
    let initial = sim.world().field_total_raw(Toxins);
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut result = Solo::default();
    for t in 1..=DAY * SOLO_DAYS {
        sim.step().unwrap();
        let audit = sim.audit();
        assert!(audit.balanced);
        assert_eq!(closed, sim.gas_inventory().unwrap().closed_sums());
        let capture = sim.tick_capture();
        for d in &capture.deaths {
            if CellId(d.cell_id) == FIRST {
                result.death = Some((t, d.cause));
            }
        }
        if sim.cells().is_empty() {
            result.extinct.get_or_insert(t);
        }
        for b in &capture.divisions {
            result.births += 1;
            result.first_birth.get_or_insert(t);
            assert_eq!(
                sim.career(CellId(b.child_cell_id)).unwrap().genome,
                sim.career(FIRST).unwrap().genome
            );
        }
        for d in &capture.damage {
            if d.kind == DamageKind::Toxin && d.cell_id == FIRST {
                result.wall += i64::from(d.envelope_mitigated_raw);
                result.pigment += i64::from(d.pigment_mitigated_raw);
                result.cover += i64::from(d.reinforcement_mitigated_raw);
                result.wound += i64::from(d.applied_raw);
            }
        }
        result.child_cover += capture
            .reinforcements
            .iter()
            .filter(|r| r.cell_id != FIRST)
            .count() as u64;
        result.uptake += sim.gas_activity().toxin_absorbed_raw;
        for f in &sim.gas_activity().flows {
            if f.reaction_id == DETOX && f.failure.is_none() {
                assert_eq!(f.amount_raw, Q_RAW);
                result.cleaned += f.amount_raw;
                if f.cell_id.unwrap() != FIRST {
                    result.child_cleaned += f.amount_raw;
                }
            }
        }
        // No synthesis, mutation or external source in the isolated culture.
        assert_eq!(audit.matter_by_resource[X] + result.cleaned, initial);
        if t % DAY == 0 {
            result.live = sim.cells().len();
            let c = &sim.career(FIRST).unwrap().counts;
            result.envelope_cost = c.envelope_raw;
            result.repair_cost = c.repair_raw;
            result.reinforce_cost = c.reinforce_raw;
            result.vm_cost = c.vm_raw;
            result.hash = sim.state_hash_hex();
            println!("solo {variant:?} X={x} t={t} {result:?}");
        }
    }
    assert_eq!(sim.counters().vm_faults, 0);
    result
}

#[test]
fn protection_costs_energy_and_only_successful_conversion_removes_x() {
    use Variant::*;
    for x in [CLEAN, PATCH, STRESS] {
        let [
            original,
            armored,
            thin,
            pale,
            passive,
            silent,
            repair,
            cover,
            store,
            later,
        ] = [
            Original,
            Armored,
            NoWall,
            NoPigment,
            Passive,
            NoDispatch,
            RepairOnly,
            CoverOnly,
            Store,
            LaterDivision,
        ]
        .map(|v| solo(v, x));
        assert!(armored.death.is_none());
        assert!(armored.first_birth.is_some() && armored.live > 1);
        assert_eq!(thin.wall, 0);
        assert_eq!(pale.pigment, 0);
        assert_eq!(passive.repair_cost + passive.reinforce_cost, 0);
        assert_eq!(silent.repair_cost + silent.reinforce_cost, 0);
        assert_eq!(cover.repair_cost, 0);
        assert_eq!(repair.reinforce_cost, 0);
        assert_eq!(store.cleaned, 0);
        if x == CLEAN {
            assert_eq!(armored.uptake + armored.cleaned + armored.wound, 0);
            assert_eq!(armored.repair_cost + armored.reinforce_cost, 0);
            assert_eq!(armored.vm_cost, passive.vm_cost);
            assert_eq!(armored.births, passive.births);
            assert!(armored.envelope_cost > thin.envelope_cost);
            assert!(armored.envelope_cost > pale.envelope_cost);
        } else {
            assert!(store.uptake > 0);
            assert!(
                armored.uptake >= armored.cleaned
                    && armored.cleaned > armored.child_cleaned
                    && armored.child_cleaned > 0
            );
            assert!(armored.wall > 0 && armored.pigment > 0);
            assert!(armored.repair_cost > 0 && armored.reinforce_cost > 0);
            assert!(armored.wound < original.wound);
        }
        if x == STRESS {
            assert_eq!(armored, solo(Armored, STRESS));
            assert!(armored.cover > 0 && armored.child_cover > 0);
            assert!(armored.wound < repair.wound);
            assert!(armored.cleaned > original.cleaned && armored.live > original.live);
            assert!(armored.live >= later.live);
            assert!(matches!(passive.death, Some((_, DeathCause::ToxinDamage))));
            assert!(matches!(pale.death, Some((_, DeathCause::ToxinDamage))));
            assert_eq!(passive.live, 0);
        }
    }
}

fn bay(seed: u64, variant: Variant) -> (Simulation, BTreeSet<CellId>) {
    let (founders, mut cfg) = setup();
    cfg.seed = seed;
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(path, src)| {
            if path.ends_with("filter.asm") {
                assemble(&variant.source()).unwrap()
            } else {
                assemble(src).unwrap()
            }
        })
        .collect();
    let sim =
        Simulation::new_with_founders_at(cfg, &genomes, founders.positions.as_deref()).unwrap();
    let family = sim
        .cells()
        .iter()
        .zip(founders.roster.iter().cycle())
        .filter_map(|(c, (path, _))| path.ends_with("filter.asm").then_some(c.id))
        .collect();
    (sim, family)
}

fn follow(seed: u64, v: Variant, mut sim: Simulation, mut family: BTreeSet<CellId>) -> String {
    let founders = family.clone();
    assert_eq!(founders.len(), 16);
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut cleaned = 0;
    let mut kids_cleaned = 0;
    let mut toxin_deaths = 0;
    let mut unpaid = 0;
    let mut other = 0;
    for t in 1..=DAY * BAY_DAYS {
        sim.step().unwrap();
        for b in &sim.tick_capture().divisions {
            if family.contains(&CellId(b.parent_cell_id)) {
                family.insert(CellId(b.child_cell_id));
            }
        }
        for d in &sim.tick_capture().deaths {
            if family.contains(&CellId(d.cell_id)) {
                match d.cause {
                    DeathCause::ToxinDamage => toxin_deaths += 1,
                    DeathCause::MaintenanceUnpaid => unpaid += 1,
                    _ => other += 1,
                }
            }
        }
        for f in &sim.gas_activity().flows {
            if f.reaction_id == DETOX
                && f.failure.is_none()
                && let Some(id) = f.cell_id
                && family.contains(&id)
            {
                assert_eq!(f.amount_raw, Q_RAW);
                cleaned += 1;
                if !founders.contains(&id) {
                    kids_cleaned += 1;
                }
            }
        }
        if t % DAY == 0 {
            assert!(sim.audit().balanced);
            assert_eq!(closed, sim.gas_inventory().unwrap().closed_sums());
            let live = sim.cells().ids().filter(|id| family.contains(id)).count();
            let kids = sim
                .cells()
                .ids()
                .filter(|id| family.contains(id) && !founders.contains(id))
                .count();
            assert_eq!(live + toxin_deaths + unpaid + other, family.len());
            println!(
                "bay {seed} {v:?} t={t} live={live} kids={kids} births={} toxin={toxin_deaths} unpaid={unpaid} other={other} cleaned={cleaned} kids_cleaned={kids_cleaned} total={} water={} hash={}",
                family.len() - founders.len(),
                sim.cells().len(),
                sim.world().field_total_raw(Toxins),
                sim.state_hash_hex()
            );
        }
    }
    assert!(cleaned > kids_cleaned && kids_cleaned > 0);
    sim.state_hash_hex()
}

#[test]
#[ignore = "paired 12-day trials in the full bay"]
fn mixed() {
    for seed in CALIBRATION.into_iter().chain(HOLDOUT) {
        let (control, base) = bay(seed, Variant::Original);
        let (candidate, family) = bay(seed, Variant::Armored);
        assert_eq!(base, family);
        assert!(
            control
                .cells()
                .iter()
                .map(|c| (c.id, c.position))
                .eq(candidate.cells().iter().map(|c| (c.id, c.position)))
        );
        assert_eq!(
            control.world().field_total_raw(Toxins),
            candidate.world().field_total_raw(Toxins)
        );
        follow(seed, Variant::Original, control, base);
        let hash = follow(seed, Variant::Armored, candidate, family);
        if seed == HOLDOUT[0] {
            let (replay, family) = bay(seed, Variant::Armored);
            assert_eq!(hash, follow(seed, Variant::Armored, replay, family));
        }
    }
}

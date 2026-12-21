//! VIT-226. Replay the uninterrupted Filter Bay until the reported pause.
//! cargo test --release -p vitagene-headless --test azure_extinction -- --ignored --nocapture
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[path = "azure_extinction/pulse.rs"]
mod pulse;
#[path = "../src/scenario_json.rs"]
#[allow(dead_code)]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
#[allow(dead_code)]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use vitagene_cell::units::Q_RAW;
use vitagene_cell::{DeathCause, LifecycleState};
use vitagene_core::CellId;
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::Toxins;

const PAUSE: u64 = 130_006;
const EXTINCTION: u64 = 82_351;
const NO_HUNTERS: u64 = 75_056;
const LAST: CellId = CellId(20_124);
// Simulation hashes read after restoring three autosaves and from the paused world.
const CHECKPOINTS: [(u64, &str); 4] = [
    (
        70_010,
        "1a7fcaa992939eda640cdcb342340f45651d3b06a1cd7a14e61778659e36f874",
    ),
    (
        80_010,
        "600d1327feb928699605d4cca5b1f8b73645620091b063c90f9b79caaa55aabf",
    ),
    (
        90_010,
        "2498e57d04ec473eef7e72db5f658e815c4129ecc858d15024ce8785bca288ee",
    ),
    (
        PAUSE,
        "f3529b0fd918f4082bb772793d8644e0dd28c89969bcb7cdc1b728e441490c76",
    ),
];
const END_WINDOW: [u64; 8] = [
    72_696, 72_720, 75_002, 80_532, 82_112, 82_295, 82_350, 82_369,
];
const PHOTO: u8 = 0; // ADR-0034
const RESPIRATION: u8 = 1;
const DETOX: u8 = 6;
const X: usize = 5; // ADR-0009

fn launch() -> (Simulation, Vec<String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join("scenarios/filter_bay.json").to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &file);
    assert_eq!(config.ruleset, Ruleset::EcologyV4);
    assert_eq!(config.seed, 42);
    let founders =
        load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &config).unwrap();
    let (programs, names): (Vec<_>, Vec<_>) = founders
        .roster
        .iter()
        .map(|(path, src)| {
            let family = Path::new(path).file_stem().unwrap().to_str().unwrap();
            (assemble(src).unwrap(), family.to_owned())
        })
        .unzip();
    let sim =
        Simulation::new_with_founders_at(config, &programs, founders.positions.as_deref()).unwrap();
    (sim, names)
}

#[derive(Default, Serialize)]
struct Family {
    founders: u64,
    alive: u64,
    births: u64,
    deaths: u64,
    causes: BTreeMap<&'static str, u64>,
    bitten_same_tick: BTreeMap<&'static str, u64>,
    last_birth: Option<u64>,
    extinct: Option<u64>,
    photos: u64,
    last_photo: Option<u64>,
    converted: u64,
    last_conversion: Option<u64>,
    meals: u64,
    last_meal: Option<u64>,
    food_raw: i64,
    energy_raw: i64,
    last_energy: Option<u64>,
    emitted_raw: i64,
}

#[derive(Serialize)]
struct History<'a> {
    family: &'a str,
    founder: u64,
    born: u64,
    last_bite: Option<(u64, u64)>,
    last_meal: Option<(u64, u64)>,
    last_photo: Option<u64>,
    last_conversion: Option<u64>,
}

impl<'a> History<'a> {
    fn new(family: &'a str, founder: u64, born: u64) -> Self {
        Self {
            family,
            founder,
            born,
            last_bite: None,
            last_meal: None,
            last_photo: None,
            last_conversion: None,
        }
    }
}

// All external matter inputs are disabled in this scenario. Only a successful
// reaction 6 removes X. Synthesis increases the whole stock, whereas release
// by EMIT or death only moves it back into the water (ADR-0034 and ADR-0036).
#[derive(Default)]
struct ToxinBudget {
    initial: i64,
    absorbed: i64,
    emitted: i64,
    converted: i64,
    synthesized: i64,
    returned: i64,
}

impl ToxinBudget {
    fn observe(&mut self, sim: &Simulation) -> (i64, i64) {
        let water = sim.world().field_total_raw(Toxins);
        let body = sim.cells().iter().map(|c| i64::from(c.x_raw)).sum::<i64>();
        let synthesized = water + body + self.converted - self.initial;
        let returned = water + self.absorbed - self.initial - self.emitted;
        assert!(synthesized >= self.synthesized);
        assert_eq!(synthesized % Q_RAW, 0);
        assert!(returned >= self.returned);
        if sim.tick_capture().deaths.is_empty() {
            assert_eq!(returned, self.returned);
        }
        self.synthesized = synthesized;
        self.returned = returned;
        (water, body)
    }
}

// Reconcile the final two metabolic pulses, shell damage and pending copy
// against the same base tick events as the population history.
fn check_last_cell(sim: &Simulation, tick: u64) {
    let events = sim.tick_capture();
    if tick == EXTINCTION {
        assert_eq!(events.deaths.len(), 1);
        assert_eq!(events.deaths[0].cell_id, LAST.raw());
        assert_eq!(events.deaths[0].cause, DeathCause::ToxinDamage);
        let hit = events.damage.iter().find(|h| h.cell_id == LAST).unwrap();
        assert_eq!(
            (
                hit.requested_raw,
                hit.pigment_mitigated_raw,
                hit.applied_raw
            ),
            (2338, 1762, 174)
        );
        return;
    }
    let cell = sim.cells().get(LAST).unwrap();
    assert!(!events.contacts.iter().any(|h| h.target == LAST && h.digest));
    match tick {
        82_112 => assert_eq!(cell.x_raw, 105_420),
        82_116 => assert_eq!(cell.x_raw, 170_956),
        82_122 => assert_eq!(cell.x_raw, 236_492),
        82_350 => {
            assert_eq!(cell.membrane_integrity_raw, 174);
            assert_eq!(cell.energy_raw, 393_018);
            assert_eq!(cell.x_raw, 236_492);
            assert_eq!(cell.envelope_integrity_q16, 0);
            for reaction in [PHOTO, RESPIRATION] {
                assert!(
                    sim.gas_activity()
                        .flows
                        .iter()
                        .any(|f| f.cell_id == Some(LAST)
                            && f.reaction_id == reaction
                            && f.amount_raw == Q_RAW)
                );
            }
            let LifecycleState::Replicating {
                started_tick,
                duration_ticks,
                ..
            } = cell.lifecycle
            else {
                panic!("expected an unfinished genome copy");
            };
            assert_eq!(
                started_tick.get() + u64::from(duration_ticks),
                EXTINCTION + 1
            );
        }
        _ => {}
    }
}

#[test]
#[ignore = "VIT-226: 130006 ticks with event accounting"]
fn azure_extinction() {
    let (mut sim, names) = launch();
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut families = BTreeMap::<&str, Family>::new();
    let mut living = BTreeMap::new();
    for (cell, name) in sim.cells().iter().zip(names.iter().cycle()) {
        let family = families.entry(name).or_default();
        family.founders += 1;
        family.alive += 1;
        let id = cell.id.raw();
        living.insert(id, History::new(name, id, 0));
    }
    let mut x = ToxinBudget {
        initial: sim.world().field_total_raw(Toxins),
        ..Default::default()
    };
    let mut empty = None;
    let mut last_birth = None;
    let mut last_photo = None;
    let mut last_conversion = None;
    let mut last_meal = None;
    let mut last_energy = None;
    let mut last_emit = None;
    let mut last_absorb = None;
    let mut last_rupture = None;
    let mut late_deaths = BTreeMap::new();
    let mut late_release = None;
    let day = sim.config().light_cycle.unwrap().period_ticks;
    for tick in 0..=PAUSE {
        if tick > 0 {
            sim.step().unwrap();
        }
        if (82_112..=EXTINCTION).contains(&tick) {
            check_last_cell(&sim, tick);
        }
        let events = sim.tick_capture();
        let gas = sim.gas_activity();
        for b in &events.divisions {
            let parent = &living[&b.parent_cell_id];
            let family = families.get_mut(parent.family).unwrap();
            family.births += 1;
            family.alive += 1;
            family.last_birth = Some(tick);
            last_birth = Some((tick, b.parent_cell_id, b.child_cell_id));
            let child = History::new(parent.family, parent.founder, tick);
            assert!(living.insert(b.child_cell_id, child).is_none());
        }
        for flow in &gas.flows {
            if flow.amount_raw <= 0 || !matches!(flow.reaction_id, PHOTO | DETOX) {
                continue;
            }
            assert_eq!(flow.amount_raw, Q_RAW);
            let id = flow.cell_id.unwrap().raw();
            let cell = living.get_mut(&id).unwrap();
            let family = families.get_mut(cell.family).unwrap();
            if flow.reaction_id == PHOTO {
                family.photos += 1;
                family.last_photo = Some(tick);
                cell.last_photo = Some(tick);
                last_photo = Some((tick, id));
            } else {
                x.converted += flow.amount_raw;
                family.converted += 1;
                family.last_conversion = Some(tick);
                cell.last_conversion = Some(tick);
                last_conversion = Some((tick, id));
            }
        }
        if gas.toxin_absorbed_raw > 0 {
            x.absorbed += gas.toxin_absorbed_raw;
            last_absorb = Some(tick);
        }
        for e in &events.excretions {
            x.emitted += i64::from(e.amount_raw);
            let source = living[&e.cell_id.raw()].family;
            families.get_mut(source).unwrap().emitted_raw += i64::from(e.amount_raw);
            last_emit = Some((tick, e.cell_id.raw()));
        }
        for hit in events.contacts.iter().filter(|h| h.digest) {
            let eater = hit.source.raw();
            let donor = hit.target.raw();
            assert!(tick <= NO_HUNTERS);
            if tick == 72_724 && donor == 16_574 {
                assert_eq!(living[&eater].family, "g19_needle");
                println!("last filter contact {hit:?}");
            }
            living.get_mut(&donor).unwrap().last_bite = Some((tick, eater));
            if hit.ruptured {
                last_rupture = Some((tick, eater, donor));
            }
            if hit.energy_received_raw > 0 {
                let family = families.get_mut(living[&eater].family).unwrap();
                family.energy_raw += i64::from(hit.energy_received_raw);
                family.last_energy = Some(tick);
                last_energy = Some((tick, eater, donor));
            }
        }
        // Count actual food delivery separately from energy transfer and hits.
        for bite in &gas.bites {
            let food = bite.fuel_raw + bite.biomass_raw + bite.membrane_raw;
            if food <= 0 {
                continue;
            }
            let eater = bite.eater.raw();
            let donor = bite.donor.raw();
            let cell = living.get_mut(&eater).unwrap();
            let family = families.get_mut(cell.family).unwrap();
            family.food_raw += food;
            family.meals += 1;
            family.last_meal = Some(tick);
            cell.last_meal = Some((tick, donor));
            last_meal = Some((tick, eater, donor));
        }
        let mut lost = false;
        for death in &events.deaths {
            let cell = living.remove(&death.cell_id).unwrap();
            let family = families.get_mut(cell.family).unwrap();
            family.deaths += 1;
            family.alive -= 1;
            let cause = death.cause.name();
            if death.cell_id == 16_574 {
                assert_eq!(cell.last_bite, Some((72_724, 17_474)));
                assert_eq!(death.cause, DeathCause::MaintenanceUnpaid);
            }
            if tick > NO_HUNTERS {
                *late_deaths.entry(cause).or_insert(0_u64) += 1;
            }
            *family.causes.entry(cause).or_default() += 1;
            // Same-tick contact is a correlation. Never replace the engine's cause.
            if cell.last_bite.is_some_and(|(t, _)| t == tick) {
                *family.bitten_same_tick.entry(cause).or_default() += 1;
            }
            if family.alive == 0 {
                family.extinct = Some(tick);
                lost = true;
            }
            if family.alive < 4 || tick >= 80_000 {
                println!(
                    "{}",
                    json!({"death":tick,"id":death.cell_id,"genome":death.genome_id.0,
                        "cause":cause,"remaining":family.alive,"history":cell})
                );
            }
        }
        if living.is_empty() && empty.is_none() {
            empty = Some(tick);
        }
        let (water, body) = x.observe(&sim);
        if tick == NO_HUNTERS {
            assert_eq!(living.len(), 66);
            assert!(
                living
                    .values()
                    .all(|c| c.founder == 20 && c.family == "ink_sail")
            );
            late_release = Some((x.emitted, x.returned));
        }
        let hash = CHECKPOINTS.iter().find(|(t, _)| *t == tick);
        if lost
            || hash.is_some()
            || END_WINDOW.contains(&tick)
            || (empty.is_none()
                && (tick.is_multiple_of(day) || (tick >= 78_000 && tick.is_multiple_of(30))))
        {
            let audit = sim.audit();
            assert!(audit.balanced);
            assert_eq!(audit.external_matter_input_raw, 0);
            assert_eq!(audit.matter_decay_sink_raw, 0);
            assert_eq!(sim.counters().toxin_excreted_raw, x.emitted);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
            assert_eq!(water + body, audit.matter_by_resource[X]);
            assert_eq!(living.len(), sim.cells().len());
            let mut origins = BTreeMap::<u64, usize>::new();
            for h in living.values() {
                *origins.entry(h.founder).or_default() += 1;
            }
            for f in families.values() {
                assert_eq!(f.founders + f.births, f.deaths + f.alive);
            }
            let actual = sim.state_hash_hex();
            println!(
                "{}",
                json!({
                    "tick":tick, "alive":living.len(), "families":families, "origins":origins,
                    "water_raw":water, "body_raw":body, "absorbed_raw":x.absorbed,
                    "emitted_raw":x.emitted, "converted_raw":x.converted,
                    "returned_at_death_raw":x.returned, "synthesized_raw":x.synthesized,
                    "last_birth":last_birth, "last_photo":last_photo, "last_conversion":last_conversion,
                    "last_meal":last_meal, "last_energy":last_energy, "last_emit":last_emit,
                    "last_absorb":last_absorb, "last_rupture":last_rupture, "empty":empty, "hash":actual
                })
            );
            if let Some((_, expected)) = hash {
                assert_eq!(actual, *expected, "tick {tick}");
            }
            if tick == pulse::FORK {
                pulse::compare(&sim);
            }
        }
    }
    assert_eq!(families.values().map(|f| f.births).sum::<u64>(), 20_060);
    assert_eq!(families.values().map(|f| f.deaths).sum::<u64>(), 20_124);
    assert_eq!(families["filter"].extinct, Some(72_724));
    assert_eq!(families["g19_needle"].extinct, Some(NO_HUNTERS));
    assert_eq!(late_deaths["toxin_damage"], 1_995);
    assert_eq!(late_deaths["maintenance_unpaid"], 305);
    assert_eq!(late_deaths.len(), 2);
    let (emitted, returned) = late_release.unwrap();
    assert_eq!(x.emitted - emitted, 5 * Q_RAW);
    assert_eq!(x.returned - returned, 228_469_794);
    assert_eq!(last_conversion, Some((72_696, 16_574)));
    assert_eq!(last_meal, Some((75_002, 17_800, 17_858)));
    assert_eq!(last_birth, Some((82_112, 20_123, 20_124)));
    assert_eq!(last_photo, Some((82_350, 20_124)));
    assert_eq!(empty, Some(EXTINCTION));
    assert_eq!(x.initial, 392 * Q_RAW);
    assert_eq!(x.converted, 8_362 * Q_RAW);
    assert_eq!(x.synthesized, 13_031 * Q_RAW);
    assert_eq!(sim.world().field_total_raw(Toxins), 5_061 * Q_RAW);
}

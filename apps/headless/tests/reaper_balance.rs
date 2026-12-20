//! VIT-152. Replay the five original Reaper experiments through the CLI
//! scenario loader. The last lattice slot belongs to Reaper, not the centre.

#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use std::path::Path;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use vitagene_cell::{
    DeathCause,
    units::{q_raw, u_raw, u_to_raw},
};
use vitagene_genome::assemble;
use vitagene_scheduler::{G0_PHOTOTROPH_ASM, LIGHT_FULL_RAW, SimConfig, Simulation};

const REAPER: &str = include_str!("fixtures/reaper/reaper.asm");
const REAPER_DIGEST: &str = "73e4d45f136aeec27b244948a42d9a4e8744e0fd74aec88de95e145a382586c1";
const SCENARIO: &str = include_str!("fixtures/reaper/scenario_reaper.json");
const PROBE: u64 = 130;
const DARK_END: u64 = 300;
const END: u64 = 600;

#[derive(Clone, Copy, Debug)]
enum Case {
    Lit,
    Dark,
    Dark49,
    Alone,
    PreyOnly,
}

fn launch(case: Case) -> Simulation {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reaper");
    let resolver = AssetResolver::new(None, None, None, dir.clone());
    let mut scenario = parse_scenario_str(SCENARIO).unwrap();
    validate_scenario(&scenario).unwrap();
    assert_eq!(scenario.ticks, Some(END));
    assert_eq!(scenario.light_q16, Some(LIGHT_FULL_RAW));
    let specs = scenario.founders.as_mut().unwrap();
    assert_eq!((specs[0].count, specs[1].count), (Some(24), Some(1)));
    // The archived files differ only in metadata, light and founder counts.
    match case {
        Case::Lit => {}
        Case::Dark | Case::Dark49 => {
            scenario.light_q16 = Some(0);
            if matches!(case, Case::Dark49) {
                specs[0].count = Some(48);
            }
        }
        Case::Alone => {
            specs.remove(0);
        }
        Case::PreyOnly => specs.truncate(1),
    }
    scenario.initial_cells = Some(specs.iter().map(|s| s.count.unwrap()).sum());
    validate_scenario(&scenario).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    config.validate().unwrap();
    let founders = load_founders(
        &resolver,
        None,
        Some(&scenario),
        Some(&dir),
        config.initial_cells,
    )
    .unwrap();
    assert!(founders.positions.is_none());
    let mut genomes = Vec::new();
    for (index, (_, source)) in founders.roster.iter().enumerate() {
        let is_reaper = !matches!(case, Case::PreyOnly) && index + 1 == founders.roster.len();
        assert_eq!(source, if is_reaper { REAPER } else { G0_PHOTOTROPH_ASM });
        let genome = assemble(source).unwrap();
        if is_reaper {
            let required = config
                .cell
                .replication_required_energy_raw(genome.instruction_count() as u32);
            assert_eq!(required, u_to_raw(1536));
        }
        genomes.push(genome);
    }
    Simulation::new_with_founders(config, &genomes).unwrap()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Observations {
    alive: usize,
    births: u64,
    deaths: u64,
    moves: u64,
    bites: u64,
    same_line_bites: u64,
    received_raw: u64,
    last_bite: Option<u64>,
    peak_tick: u64,
    peak_raw: i32,
    peak_b_raw: i32,
    peak_m_raw: i32,
    founder_death: Option<(u64, DeathCause)>,
    last_prey_death: Option<u64>,
    first_child: Option<u64>,
    line_births: usize,
    line_alive: usize,
    live_line_depth: Option<u32>,
    external_raw: i64,
}

fn check_dark_probe(sim: &Simulation, out: &Observations) {
    assert_eq!((out.alive, out.line_alive, out.line_births), (1, 1, 0));
    let survivor = sim.cells().iter().next().unwrap();
    let digest = sim.genomes().get_digest(survivor.genome).unwrap();
    assert_eq!(blake3::Hash::from(digest).to_hex().as_str(), REAPER_DIGEST);
    println!(
        "probe cell={} position=({}, {}) genome_digest={}",
        survivor.id.raw(),
        survivor.position.x.raw(),
        survivor.position.y.raw(),
        blake3::Hash::from(digest).to_hex()
    );
    let costs = &sim.career(survivor.id).unwrap().counts;
    let start = sim.config().cell.initial_energy_raw;
    assert_eq!(start, u_raw(512));
    assert_eq!(out.received_raw, 354_790);
    assert_eq!(costs.spent_raw(), u_to_raw(1247) as u64);
    assert_eq!(
        [
            costs.vm_raw,
            costs.maintenance_raw,
            costs.movement_raw,
            costs.actions_raw,
        ],
        [1019, 130, 42, 56].map(|u| u_to_raw(u) as u64)
    );
    assert_eq!(
        start as u64 + out.received_raw,
        costs.spent_raw() + survivor.energy_raw as u64
    );
    assert_eq!(survivor.energy_raw, 166_630);
    println!(
        "probe expenses: vm={} upkeep={} movement={} actions={}",
        costs.vm_raw, costs.maintenance_raw, costs.movement_raw, costs.actions_raw
    );
}

fn check_dark_end(out: &Observations, initial: usize) {
    assert_eq!((out.alive, out.births, out.deaths), (0, 0, initial as u64));
    assert_eq!((out.moves, out.bites, out.same_line_bites), (94, 14, 0));
    assert_eq!((out.peak_tick, out.peak_raw), (58, 295_035));
    assert_eq!((out.peak_b_raw, out.peak_m_raw), (q_raw(16), q_raw(8)));
    assert_eq!((out.last_bite, out.last_prey_death), (Some(90), Some(103)));
    assert_eq!(
        out.founder_death,
        Some((208, DeathCause::MaintenanceUnpaid))
    );
}

fn run(case: Case) -> Observations {
    let mut sim = launch(case);
    let initial = sim.cells().len();
    let founder = (!matches!(case, Case::PreyOnly)).then(|| sim.cells().ids().last().unwrap());
    let line = founder.map(|id| sim.career(id).unwrap().lineage_id);
    let mut out = Observations::default();
    for tick in 0..=END {
        if tick > 0 {
            sim.step().unwrap();
        }
        let audit = sim.audit();
        assert_eq!(audit.tick.get(), tick);
        assert!(audit.balanced, "{case:?} {audit:?}");
        assert_eq!(audit.external_matter_input_raw, 0);
        if matches!(case, Case::Dark | Case::Dark49 | Case::Alone) {
            assert_eq!(audit.external_energy_input_raw, 0);
        }
        let capture = sim.tick_capture();
        for hit in &capture.contacts {
            assert!(hit.digest);
            assert_eq!(Some(sim.career(hit.source).unwrap().lineage_id), line);
            out.bites += 1;
            out.same_line_bites +=
                u64::from(Some(sim.career(hit.target).unwrap().lineage_id) == line);
            out.received_raw += u64::try_from(hit.energy_received_raw).unwrap();
            out.last_bite = Some(tick);
        }
        for death in &capture.deaths {
            if Some(death.cell_id) == founder.map(|id| id.0) {
                out.founder_death = Some((tick, death.cause));
            }
        }
        let cell = founder.and_then(|id| sim.cells().get(id));
        if let Some(cell) = cell
            && cell.energy_raw > out.peak_raw
        {
            out.peak_tick = tick;
            out.peak_raw = cell.energy_raw;
            out.peak_b_raw = cell.b_raw;
            out.peak_m_raw = cell.m_raw;
        }
        if matches!(case, Case::Dark | Case::Dark49)
            && out.last_prey_death.is_none()
            && sim.cells().len() == usize::from(cell.is_some())
        {
            out.last_prey_death = Some(tick);
        }
        let counts = sim.counters();
        assert_eq!(
            initial as u64 + counts.births,
            sim.cells().len() as u64 + counts.deaths
        );
        assert_eq!(counts.digests, out.bites);
        if matches!(tick, PROBE | DARK_END | END) {
            let energy = cell.map(|c| c.energy_raw);
            let family: Vec<_> = sim
                .careers()
                .filter(|life| Some(life.lineage_id) == line)
                .collect();
            let live = family.iter().filter(|life| life.death.is_none());
            out.line_alive = live.clone().count();
            out.live_line_depth = live.map(|life| life.birth_depth).max();
            let children = family.iter().filter(|life| life.parent.is_some());
            out.line_births = children.clone().count();
            out.first_child = children.map(|life| life.birth_tick).min();
            let received = family
                .iter()
                .map(|life| {
                    assert_eq!(life.counts.external_raw, 0);
                    life.counts.prey_energy_raw
                })
                .sum::<u64>();
            assert_eq!(received, out.received_raw);
            out.alive = sim.cells().len();
            out.births = counts.births;
            out.deaths = counts.deaths;
            out.moves = counts.moves;
            out.external_raw = sim.external_energy_input_raw();
            println!(
                "{case:?} tick={tick} founder_energy_raw={energy:?} {out:?} hash={}",
                sim.state_hash_hex()
            );
            if matches!(case, Case::Dark | Case::Dark49) {
                if tick == PROBE {
                    check_dark_probe(&sim, &out);
                } else {
                    check_dark_end(&out, initial);
                }
            }
        }
    }
    assert_eq!(sim.careers_evicted(), 0);
    assert_eq!(sim.counters().vm_faults, 0);
    assert_eq!(
        sim.counters().digest_energy_spent_raw,
        out.bites as i64 * sim.config().combat.digest_cost_raw
    );
    if matches!(case, Case::Dark | Case::Dark49) {
        assert_eq!(sim.counters().replication_starts, 0);
        assert_eq!(sim.counters().replication_rejections, 0);
    }
    out
}

#[test]
fn reaper_balance() {
    let lit = run(Case::Lit);
    let dark = run(Case::Dark);
    let large = run(Case::Dark49);
    let solo = run(Case::Alone);
    let prey = run(Case::PreyOnly);

    assert_eq!((dark.deaths, large.deaths), (25, 49));
    assert_eq!((lit.alive, lit.births, lit.deaths), (140, 142, 27));
    assert_eq!((lit.bites, lit.same_line_bites), (203, 54));
    assert_eq!(lit.first_child, Some(48));
    assert_eq!(lit.founder_death, Some((96, DeathCause::MembraneRuptured)));
    assert_eq!(
        (lit.line_births, lit.line_alive, lit.live_line_depth),
        (13, 1, Some(11))
    );
    assert_eq!(lit.external_raw, u_to_raw(989_824));
    assert_eq!(
        (prey.alive, prey.births, prey.deaths, prey.bites),
        (135, 111, 0, 0)
    );
    assert_eq!(prey.external_raw, u_to_raw(910_800));
    assert_eq!(
        (solo.alive, solo.births, solo.moves, solo.bites),
        (0, 0, 29, 0)
    );
    assert_eq!(
        solo.founder_death,
        Some((60, DeathCause::MaintenanceUnpaid))
    );
}

//! VIT-152. Compare the same G0/G10 lattice in darkness and full light.
//! Keep the reference program, physics, combat prices and lifecycle intact.

use vitagene_cell::DeathCause;
use vitagene_core::CellId;
use vitagene_genome::{Genome, PHN1_CASSETTE_LEN, PHN1_MAGIC, assemble};
use vitagene_scheduler::{
    G0_PHOTOTROPH_ASM, LIGHT_FULL_RAW, Ruleset, SimConfig, Simulation, founder_positions,
};
use vitagene_world::World;

const G10_ASM: &str = include_str!("../../../../assets/genomes/reference/g10_stalker.asm");
const DARK: i32 = 0;
const OBSERVE_AT: u64 = 130;
const DARK_TICKS: u64 = 300;
const LIT_TICKS: u64 = 600;
const SMALL: u32 = 5;
const LARGE: u32 = 7;
const ALONE: u32 = 1;

#[derive(Debug, Default, PartialEq, Eq)]
struct Outcome {
    bites: u64,
    same_line_bites: u64,
    received_raw: i64,
    last_bite: Option<u64>,
    peak_tick: u64,
    peak_energy_raw: i32,
    peak_b_raw: i32,
    peak_m_raw: i32,
    energy_at_probe: Option<i32>,
    prey_extinct: Option<u64>,
    prey_maintenance_deaths: u64,
    founder_death: Option<(u64, DeathCause)>,
    first_child: Option<u64>,
    line_births: usize,
    line_alive: usize,
    live_line_depth: Option<u32>,
    live: usize,
    births: u64,
    deaths: u64,
    moves: u64,
    external_raw: i64,
    state_hash: String,
}

fn run(side: u32, light: i32, stalker: Option<&Genome>) -> Outcome {
    let mut config = SimConfig {
        ruleset: Ruleset::Ecology,
        light_uniform_raw: light,
        ..SimConfig::default()
    };
    assert!(!config.offspring.mutation_enabled);
    // Leave the centre empty in the prey-only control. The other founders
    // keep both their coordinates and their IDs across paired runs.
    let world = World::new(config.world).unwrap();
    let mut positions = founder_positions(side * side, &world, config.initial_spacing);
    let centre = positions.remove(positions.len() / 2);
    let mut founders = vec![assemble(G0_PHOTOTROPH_ASM).unwrap(); positions.len()];
    if let Some(genome) = stalker {
        founders.push(genome.clone());
        positions.push(centre);
    }
    config.initial_cells = founders.len() as u32;
    let mut sim = Simulation::new_with_founders_at(config, &founders, Some(&positions)).unwrap();
    let founder = stalker.map(|_| {
        sim.cells()
            .iter()
            .find(|c| c.position == centre)
            .unwrap()
            .id
    });
    let line = founder.map(|id| sim.career(id).unwrap().lineage_id);
    let mut out = Outcome::default();
    let ticks = if light == DARK { DARK_TICKS } else { LIT_TICKS };
    for tick in 0..=ticks {
        if tick > 0 {
            sim.step().unwrap();
        }
        let audit = sim.audit();
        assert_eq!(audit.tick.get(), tick);
        assert!(audit.balanced, "{audit:?}");
        assert_eq!(audit.external_matter_input_raw, 0);
        if light == DARK || side == ALONE {
            assert_eq!(audit.external_energy_input_raw, 0);
        }
        let capture = sim.tick_capture();
        for hit in &capture.contacts {
            assert!(hit.digest);
            assert_eq!(Some(sim.career(hit.source).unwrap().lineage_id), line);
            out.bites += 1;
            out.same_line_bites +=
                u64::from(Some(sim.career(hit.target).unwrap().lineage_id) == line);
            out.received_raw += i64::from(hit.energy_received_raw);
            out.last_bite = Some(tick);
        }
        for death in &capture.deaths {
            let id = CellId(death.cell_id);
            if Some(id) == founder {
                out.founder_death = Some((tick, death.cause));
            }
            if death.cause == DeathCause::MaintenanceUnpaid
                && Some(sim.career(id).unwrap().lineage_id) != line
            {
                out.prey_maintenance_deaths += 1;
            }
        }
        if let Some(cell) = founder.and_then(|id| sim.cells().get(id)) {
            if cell.energy_raw > out.peak_energy_raw {
                out.peak_tick = tick;
                out.peak_energy_raw = cell.energy_raw;
                out.peak_b_raw = cell.b_raw;
                out.peak_m_raw = cell.m_raw;
            }
            if tick == OBSERVE_AT {
                out.energy_at_probe = Some(cell.energy_raw);
            }
        }
        if side != ALONE
            && out.prey_extinct.is_none()
            && sim
                .cells()
                .ids()
                .all(|id| Some(sim.career(id).unwrap().lineage_id) == line)
        {
            out.prey_extinct = Some(tick);
        }
    }
    assert_eq!(sim.careers_evicted(), 0);
    let mut received = 0;
    for life in sim.careers().filter(|life| Some(life.lineage_id) == line) {
        received += life.counts.prey_energy_raw;
        assert_eq!(life.counts.external_raw, 0);
        if life.parent.is_some() {
            out.line_births += 1;
            out.first_child = Some(out.first_child.unwrap_or(u64::MAX).min(life.birth_tick));
        }
        if life.death.is_none() {
            out.line_alive += 1;
            out.live_line_depth = Some(out.live_line_depth.unwrap_or(0).max(life.birth_depth));
        }
    }
    let counts = sim.counters();
    assert_eq!(counts.vm_faults, 0);
    if light == DARK {
        assert_eq!(counts.replication_starts, 0);
    }
    assert_eq!(counts.digests, out.bites);
    assert_eq!(
        counts.digest_energy_spent_raw,
        out.bites as i64 * sim.config().combat.digest_cost_raw
    );
    assert_eq!(received, out.received_raw as u64);
    out.live = sim.cells().len();
    out.births = counts.births;
    out.deaths = counts.deaths;
    out.moves = counts.moves;
    out.external_raw = sim.external_energy_input_raw();
    out.state_hash = sim.state_hash_hex();
    assert_eq!(
        founders.len() as u64 + out.births,
        out.live as u64 + out.deaths
    );
    let g10 = match stalker {
        None => "absent",
        Some(g) if g.noncoding.starts_with(&PHN1_MAGIC) => "PHN1",
        Some(_) => "baseline",
    };
    println!("side={side} light={light} G10={g10} ticks={ticks} {out:?}");
    out
}

#[test]
fn dark_predator_prey() {
    let catalog = assemble(G10_ASM).unwrap();
    let mut baseline = catalog.clone();
    // Freeze the original G10 without later pigment/wall costs. Also run
    // the unmodified catalog below when a PHN1 cassette is present.
    if baseline.noncoding.starts_with(&PHN1_MAGIC) {
        baseline.noncoding.drain(..PHN1_CASSETTE_LEN);
    }
    let cell = SimConfig::default().cell;
    let required = cell.replication_required_energy_raw(baseline.instruction_count() as u32);
    println!(
        "replication_raw={required} B={} M={}",
        cell.replication_min_biomass_raw, cell.replication_min_membrane_raw
    );
    let dark = run(SMALL, DARK, Some(&baseline));
    let large = run(LARGE, DARK, Some(&baseline));
    let dark_prey = run(SMALL, DARK, None);
    let lit = run(SMALL, LIGHT_FULL_RAW, Some(&baseline));
    let lit_prey = run(SMALL, LIGHT_FULL_RAW, None);
    let solo = run(ALONE, LIGHT_FULL_RAW, Some(&baseline));
    if baseline != catalog {
        let current = run(SMALL, DARK, Some(&catalog));
        assert_eq!((current.live, current.line_births), (0, 0));
    }
    assert_eq!(dark, run(SMALL, DARK, Some(&baseline)));
    assert_eq!(dark.bites, large.bites);
    assert_eq!(dark.received_raw, large.received_raw);
    for outcome in [dark, large] {
        assert!(outcome.bites > 0 && outcome.received_raw > 0);
        assert_eq!(outcome.same_line_bites, 0);
        assert!(outcome.peak_b_raw >= cell.replication_min_biomass_raw);
        assert!(outcome.peak_m_raw >= cell.replication_min_membrane_raw);
        // Even a zero-cost upper bound misses replication. Count the
        // actual intake after dissipation, not a full dose per contact.
        assert!(i64::from(cell.initial_energy_raw) + outcome.received_raw < required);
        assert!(i64::from(outcome.peak_energy_raw) < required);
        assert_eq!(
            (outcome.births, outcome.line_births, outcome.live),
            (0, 0, 0)
        );
        let (death, cause) = outcome.founder_death.unwrap();
        assert_eq!(cause, DeathCause::MaintenanceUnpaid);
        assert_eq!(outcome.prey_extinct, dark_prey.prey_extinct);
        assert!(outcome.last_bite.unwrap() <= outcome.prey_extinct.unwrap());
        assert!(outcome.prey_extinct.unwrap() < death);
        assert_eq!(outcome.prey_maintenance_deaths + 1, outcome.deaths);
    }
    assert_eq!(
        (dark_prey.live, dark_prey.births, dark_prey.bites),
        (0, 0, 0)
    );
    assert_eq!(dark_prey.prey_maintenance_deaths, dark_prey.deaths);
    assert_eq!((solo.live, solo.births, solo.bites), (0, 0, 0));
    assert_eq!(solo.founder_death.unwrap().1, DeathCause::MaintenanceUnpaid);
    assert!(lit_prey.births > 0 && lit_prey.bites == 0);
    assert!(lit.external_raw > 0 && lit.line_births > 0);
    assert!(lit.founder_death.is_some() && lit.line_alive > 0);
    assert!(lit.live_line_depth.unwrap() > 0);
    assert!(lit.bites > lit.same_line_bites);
}

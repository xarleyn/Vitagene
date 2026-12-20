//! Follow the acquisition of DIGEST in a continuous, unmodified game.
use std::collections::{BTreeMap, BTreeSet};
use vitagene_core::GenomeId;
use vitagene_genome::{Opcode, disassemble};
use vitagene_scheduler::Simulation;

const END: u64 = 19_200;
const SAIL: u64 = 7_449;
const HASH: &str = "7abf8d937647d418a27bb738b70b329d71ecb8bf28dd04255fd5bfe12862af55";

fn has_digest(sim: &Simulation, genome: GenomeId) -> bool {
    sim.genomes().get(genome).unwrap().genes.iter().any(|gene| {
        gene.instructions
            .iter()
            .any(|op| op.opcode() == Some(Opcode::Digest))
    })
}

#[derive(Clone)]
struct Member<'a> {
    family: &'a str,
    founder: u64,
    genome: GenomeId,
    carrier: bool,
    gains: Vec<u64>,
}

#[derive(Default, Debug)]
struct Meals<'a> {
    bites: u64,
    first: Option<(u64, u64, u64)>,
    last: Option<(u64, u64, u64)>,
    raw: [i64; 3],
    donors: BTreeMap<&'a str, u64>,
    eaters: BTreeSet<u64>,
}

impl<'a> Meals<'a> {
    fn add(&mut self, event: (u64, u64, u64), donor: &'a str, raw: [i64; 3]) {
        self.bites += 1;
        self.first.get_or_insert(event);
        self.last = Some(event);
        for (total, amount) in self.raw.iter_mut().zip(raw) {
            *total += amount;
        }
        *self.donors.entry(donor).or_default() += 1;
        self.eaters.insert(event.1);
    }

    fn report(&self, label: &str) {
        println!(
            "{label} bites={} first={:?} last={:?} raw={:?} donors={:?} eaters={}",
            self.bites,
            self.first,
            self.last,
            self.raw,
            self.donors,
            self.eaters.len()
        );
    }
}

#[derive(Default)]
struct Branch<'a> {
    live: usize,
    carriers: usize,
    peak: usize,
    peak_tick: u64,
    births: usize,
    first_child: Option<(u64, u64)>,
    meals: Meals<'a>,
}

#[test]
#[ignore = "four seasonal years, seed 43"]
fn track_acquired_predation() {
    let (mut sim, names) = super::launch(43, |_| {});
    let closed = sim.gas_inventory().unwrap().closed_sums();
    let mut living = BTreeMap::new();
    let mut families = BTreeMap::new();
    let mut gains = BTreeMap::new();
    for (cell, name) in sim.cells().iter().zip(names.iter().cycle()) {
        let carrier = has_digest(&sim, cell.genome);
        assert_eq!(
            carrier,
            matches!(name.as_str(), "g19_needle" | "g25_grazer")
        );
        let id = cell.id.raw();
        living.insert(
            id,
            Member {
                family: name,
                founder: id,
                genome: cell.genome,
                carrier,
                gains: Vec::new(),
            },
        );
        families.entry(name.as_str()).or_insert_with(Meals::default);
    }
    let mut last_losses = BTreeMap::new();
    let mut transferred = 0;
    let mut parent_bites = 0;
    let mut first_raw = None;
    let mut sail_fed = 0;
    let mut original_carriers = 0;
    for tick in 1..=END {
        sim.step().unwrap();
        let events = sim.tick_capture();
        // Actions precede deaths, which precede daughter births.
        for bite in &sim.gas_activity().bites {
            let raw = [bite.fuel_raw, bite.biomass_raw, bite.membrane_raw];
            // A paid contact can deal damage without yielding any matter.
            if raw.iter().sum::<i64>() == 0 {
                continue;
            }
            let event = (tick, bite.eater.raw(), bite.donor.raw());
            transferred += raw.iter().sum::<i64>();
            if event.1 == SAIL && event.2 == 4_792 {
                parent_bites += 1;
                first_raw.get_or_insert(raw);
            }
            let eater = &living[&event.1];
            let donor = &living[&event.2];
            assert!(eater.carrier);
            families
                .get_mut(eater.family)
                .unwrap()
                .add(event, donor.family, raw);
            for id in &eater.gains {
                let branch: &mut Branch = gains.get_mut(id).unwrap();
                branch.meals.add(event, donor.family, raw);
            }
        }
        for death in &events.deaths {
            let m = living.remove(&death.cell_id).unwrap();
            assert_eq!(m.genome, death.genome_id);
            last_losses.insert(m.family, tick);
            if death.cell_id == 4_792 {
                println!("original parent died at t={tick}, cause={:?}", death.cause);
            }
            for id in &m.gains {
                let branch = gains.get_mut(id).unwrap();
                branch.live -= 1;
                branch.carriers -= usize::from(m.carrier);
                if *id == death.cell_id || branch.live == 0 {
                    println!(
                        "death tick={tick} gain={id} cell={} cause={:?} remaining={}",
                        death.cell_id, death.cause, branch.live
                    );
                }
            }
        }
        for birth in &events.divisions {
            let mut child = living[&birth.parent_cell_id].clone();
            assert_eq!(child.genome, birth.parent_genome_id);
            if birth.child_genome_id != child.genome {
                child.genome = birth.child_genome_id;
                let carrier = has_digest(&sim, child.genome);
                if carrier && !child.carrier {
                    let id = birth.child_cell_id;
                    println!(
                        "gain tick={tick} family={} founder={} parent={} child={id} genomes={} -> {}",
                        child.family,
                        child.founder,
                        birth.parent_cell_id,
                        birth.parent_genome_id.raw(),
                        child.genome.raw()
                    );
                    let genome = sim.genomes().get(child.genome).unwrap();
                    let asm = disassemble(genome);
                    for line in asm
                        .lines()
                        .filter(|line| line.trim_start().starts_with("DIGEST "))
                    {
                        println!("{line}");
                    }
                    if id == SAIL {
                        assert_eq!(
                            (tick, child.founder, birth.parent_cell_id),
                            (6_414, 84, 4_792)
                        );
                        assert_eq!((birth.parent_genome_id.raw(), child.genome.raw()), (4, 109));
                        assert!(asm.contains("DIGEST R15, R3"));
                        // Removing one insertion must recover the entire parent program.
                        let mut prior = genome.clone();
                        let gene = prior
                            .genes
                            .iter_mut()
                            .find(|g| g.name == "HoldFast")
                            .unwrap();
                        assert_eq!(gene.instructions.remove(1).opcode(), Some(Opcode::Digest));
                        assert_eq!(&prior, sim.genomes().get(birth.parent_genome_id).unwrap());
                    }
                    gains.insert(id, Branch::default());
                    child.gains.push(id);
                }
                child.carrier = carrier;
            }
            for id in &child.gains {
                let branch = gains.get_mut(id).unwrap();
                if *id != birth.child_cell_id {
                    branch
                        .first_child
                        .get_or_insert((tick, birth.child_cell_id));
                }
                branch.live += 1;
                branch.births += 1;
                branch.carriers += usize::from(child.carrier);
                if branch.live > branch.peak {
                    branch.peak = branch.live;
                    branch.peak_tick = tick;
                }
            }
            assert!(living.insert(birth.child_cell_id, child).is_none());
        }
        assert_eq!(sim.cells().len(), living.len());
        if [300, 1200, 2400, 4800, 9600, 14400, 19200].contains(&tick) {
            let mut composition = BTreeMap::new();
            for m in living.values() {
                let counts = composition.entry(m.family).or_insert([0; 2]);
                counts[0] += 1;
                counts[1] += usize::from(m.carrier);
            }
            println!("tick={tick} population={composition:?}");
            for (id, b) in &gains {
                if *id != SAIL && tick != END {
                    continue;
                }
                let fed = living
                    .iter()
                    .filter(|(cell, m)| m.gains.contains(id) && b.meals.eaters.contains(cell))
                    .count();
                println!(
                    "gain={id} t={tick} live={} with_digest={} fed={fed} peak={} at={} births={}",
                    b.live, b.carriers, b.peak, b.peak_tick, b.births
                );
                if *id == SAIL && tick == END {
                    sail_fed = fed;
                    original_carriers = living
                        .values()
                        .filter(|m| m.gains.contains(&SAIL) && m.genome.raw() == 109)
                        .count();
                    println!(
                        "sail first daughter={:?} first transfer={first_raw:?} parent bites={parent_bites} genome 109 alive in branch={original_carriers}",
                        b.first_child
                    );
                }
                b.meals.report(&id.to_string());
            }
            assert!(sim.audit().balanced);
            assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
        }
    }
    for (name, m) in &families {
        m.report(name);
    }
    println!("last losses: {last_losses:?} hash={}", sim.state_hash_hex());
    let mut founders = BTreeMap::new();
    for cell in living.values() {
        *founders.entry(cell.founder).or_insert(0_u32) += 1;
    }
    println!("founders={founders:?}");
    assert_eq!(
        founders,
        BTreeMap::from([(8, 1), (21, 1_865), (60, 153), (84, 798)])
    );
    assert_eq!(last_losses["g19_needle"], 5_768);
    assert_eq!(last_losses["g25_grazer"], 1_054);
    assert_eq!(gains.len(), 8);
    assert!(
        gains
            .iter()
            .filter(|(id, _)| **id != SAIL)
            .all(|(_, b)| b.live == 0 && b.births == 1)
    );
    let branch = &gains[&SAIL];
    assert_eq!(branch.meals.first, Some((6_426, SAIL, 4_792)));
    assert_eq!(branch.meals.last, Some((END, 85_702, 85_591)));
    assert_eq!(branch.meals.bites, 121_137);
    assert_eq!((branch.peak, branch.peak_tick), (859, 17_856));
    assert_eq!((branch.live, branch.carriers, sail_fed), (603, 603, 346));
    assert!(original_carriers <= branch.carriers);
    assert_eq!(
        families["g22_skimmer"].first,
        Some((13_436, 45_525, 39_198))
    );
    assert_eq!(families["g22_skimmer"].bites, 1);
    assert_eq!(transferred, 9_317_870_559);
    assert_eq!(sim.counters().hgt_integrations, 0);
    assert_eq!(sim.counters().conjugation_crossovers, 0);
    assert_eq!(families.values().map(|m| m.bites).sum::<u64>(), 122_927);
    assert_eq!(sim.state_hash_hex(), HASH);
}

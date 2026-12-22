//! Desktop-only observation of committed ticks (ADR-0068).
use crate::{GasActivity, Simulation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vitagene_metabolism::{REACTION_DIGESTION, REACTION_PHOTOSYNTHESIS};

const THRESHOLDS: [u64; 3] = [100, 10, 1];
const LEADERS: usize = 3;
const RECENT_LINES: usize = 8;
const MAX_PERIODS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedingPeriod {
    pub first: u64,
    pub last: u64,
    pub photosynthesis: u64,
    pub digestion: u64,
    pub bites: u64,
}

impl FeedingPeriod {
    fn include(&mut self, next: &Self) {
        self.last = next.last;
        self.photosynthesis = self.photosynthesis.saturating_add(next.photosynthesis);
        self.digestion = self.digestion.saturating_add(next.digestion);
        self.bites = self.bites.saturating_add(next.bites);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenomePeak {
    pub genome: u64,
    pub carriers: u64,
    pub tick: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopulationRecord {
    pub tick: u64,
    pub living: u64,
    pub checkpoint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtinctionReport {
    pub since: u64,
    pub tick: u64,
    pub peak: u64,
    pub peak_tick: u64,
    pub leaders: Vec<GenomePeak>,
    pub lost_lines: u64,
    /// Vertical lineage id and the tick of its last observed death.
    pub last_lines: Vec<(u64, u64)>,
    pub deaths: BTreeMap<String, u64>,
    /// Only present when a single cell died on the final tick.
    pub last_cell: Option<(u64, u64, String)>,
    pub feeding: Vec<FeedingPeriod>,
    pub records: Vec<PopulationRecord>,
    #[serde(skip)]
    pub archive_failed: bool,
}

#[derive(Default)]
pub(crate) struct ExtinctionWatch {
    previous: u64,
    seen: [bool; THRESHOLDS.len()],
    // Only live cells and live genomes occupy slots.
    cell_lines: BTreeMap<u64, u64>,
    lines: BTreeMap<u64, u64>,
    carriers: BTreeMap<u64, u64>,
    integrations: u64,
    period_width: u64,
    pub report: ExtinctionReport,
}

fn remove_one(map: &mut BTreeMap<u64, u64>, id: u64) -> bool {
    let Some(count) = map.get_mut(&id) else {
        return false;
    };
    *count -= 1;
    if *count > 0 {
        return false;
    }
    map.remove(&id);
    true
}

impl ExtinctionWatch {
    pub fn new(sim: &Simulation) -> Self {
        let tick = sim.tick().get();
        let population = sim.cells().len() as u64;
        let mut watch = Self {
            previous: population,
            integrations: sim.counters().hgt_integrations,
            period_width: 1,
            report: ExtinctionReport {
                since: tick,
                peak: population,
                peak_tick: tick,
                ..Default::default()
            },
            ..Default::default()
        };
        for cell in sim.cells().iter() {
            if let Some(row) = sim.career(cell.id) {
                watch.cell_lines.insert(cell.id.raw(), row.lineage_id);
                *watch.lines.entry(row.lineage_id).or_default() += 1;
            }
        }
        watch.recount_genomes(sim);
        watch
    }

    pub fn population(&self) -> u64 {
        self.previous
    }

    pub(crate) fn after_intervention(&mut self, sim: &Simulation) {
        let current = Self::new(sim);
        self.previous = current.previous;
        self.cell_lines = current.cell_lines;
        self.lines = current.lines;
        self.carriers = current.carriers;
        self.integrations = current.integrations;
        if self.previous > self.report.peak {
            self.report.peak = self.previous;
            self.report.peak_tick = sim.tick().get();
        }
        for peak in current.report.leaders {
            self.report
                .observe_peak(peak.genome, peak.carriers, peak.tick);
        }
    }

    fn recount_genomes(&mut self, sim: &Simulation) {
        self.carriers.clear();
        for cell in sim.cells().iter() {
            *self.carriers.entry(cell.genome.raw()).or_default() += 1;
        }
        for (&genome, &count) in &self.carriers {
            self.report.observe_peak(genome, count, sim.tick().get());
        }
    }

    /// The first downward crossing of each level is recorded once per run.
    fn crossing(&mut self, current: u64) -> bool {
        let previous = std::mem::replace(&mut self.previous, current);
        if current == 0 {
            return previous > 0;
        }
        let mut crossed = false;
        for (limit, seen) in THRESHOLDS.into_iter().zip(&mut self.seen) {
            if !*seen && previous > limit && current <= limit {
                *seen = true;
                crossed = true;
            }
        }
        crossed
    }

    /// Merge adjacent completed periods in pairs. Partial tails keep their own bounds.
    fn feeding(&mut self, tick: u64, activity: &GasActivity) {
        let mut period = FeedingPeriod {
            first: tick,
            last: tick,
            ..Default::default()
        };
        for flow in &activity.flows {
            if flow.cell_id.is_some() && flow.amount_raw > 0 && flow.failure.is_none() {
                match flow.reaction_id {
                    REACTION_PHOTOSYNTHESIS => period.photosynthesis += 1,
                    REACTION_DIGESTION => period.digestion += 1,
                    _ => {}
                }
            }
        }
        period.bites = activity
            .bites
            .iter()
            .filter(|bite| bite.fuel_raw > 0 || bite.biomass_raw > 0 || bite.membrane_raw > 0)
            .count() as u64;
        let history = &mut self.report.feeding;
        if let Some(last) = history.last_mut()
            && tick - last.first < self.period_width
        {
            last.include(&period);
            return;
        }
        if history.len() == MAX_PERIODS {
            for i in 0..MAX_PERIODS / 2 {
                let mut merged = history[i * 2].clone();
                merged.include(&history[i * 2 + 1]);
                history[i] = merged;
            }
            history.truncate(MAX_PERIODS / 2);
            self.period_width *= 2;
        }
        history.push(period);
    }

    pub fn observe(&mut self, sim: &Simulation) -> bool {
        let tick = sim.tick().get();
        let population = sim.cells().len() as u64;
        if population > self.report.peak {
            self.report.peak = population;
            self.report.peak_tick = tick;
        }
        if sim.config().ruleset.uses_gas_cycle() {
            self.feeding(tick, sim.gas_activity());
        }
        let events = sim.tick_capture();
        if population == 0
            && let [death] = events.deaths.as_slice()
        {
            self.report.last_cell = Some((
                death.cell_id,
                death.genome_id.raw(),
                death.cause.name().into(),
            ));
        }
        for birth in &events.divisions {
            if let Some(&line) = self.cell_lines.get(&birth.parent_cell_id) {
                self.cell_lines.insert(birth.child_cell_id, line);
                *self.lines.entry(line).or_default() += 1;
            }
            *self
                .carriers
                .entry(birth.child_genome_id.raw())
                .or_default() += 1;
        }
        for death in &events.deaths {
            *self
                .report
                .deaths
                .entry(death.cause.name().into())
                .or_default() += 1;
            remove_one(&mut self.carriers, death.genome_id.raw());
            if let Some(line) = self.cell_lines.remove(&death.cell_id)
                && remove_one(&mut self.lines, line)
            {
                self.report.lost_lines += 1;
                self.report.last_lines.push((line, tick));
                if self.report.last_lines.len() > RECENT_LINES {
                    self.report.last_lines.remove(0);
                }
            }
        }
        // Both accessory conjugation and ordinary integration increment this counter.
        let integrations = sim.counters().hgt_integrations;
        if self.integrations == integrations {
            // Only births can increase a carrier count on a transfer-free tick.
            for birth in &events.divisions {
                let genome = birth.child_genome_id.raw();
                if let Some(&count) = self.carriers.get(&genome) {
                    self.report.observe_peak(genome, count, tick);
                }
            }
        } else {
            self.integrations = integrations;
            self.recount_genomes(sim);
        }
        self.crossing(population)
    }
}

impl ExtinctionReport {
    pub(crate) fn bounded(&self) -> bool {
        self.leaders.len() <= LEADERS
            && self.last_lines.len() <= RECENT_LINES
            && self.feeding.len() <= MAX_PERIODS
            && self.records.len() <= THRESHOLDS.len() + 1
            && self.deaths.len() <= 7
    }

    fn observe_peak(&mut self, genome: u64, carriers: u64, tick: u64) {
        if let Some(old) = self.leaders.iter_mut().find(|row| row.genome == genome) {
            if old.carriers >= carriers {
                return;
            }
            old.carriers = carriers;
            old.tick = tick;
        } else {
            self.leaders.push(GenomePeak {
                genome,
                carriers,
                tick,
            });
        }
        self.leaders
            .sort_by_key(|row| (std::cmp::Reverse(row.carriers), row.tick, row.genome));
        self.leaders.truncate(LEADERS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GasBite, GasFailure, GasFlow};
    use vitagene_core::CellId;

    #[test]
    fn extinction_crossings_skip_growth_and_coalesce_a_cliff() {
        let mut watch = ExtinctionWatch::default();
        assert!(!watch.crossing(0));
        assert!(!watch.crossing(5));
        assert!(!watch.crossing(110));
        assert!(watch.crossing(7));
        assert!(!watch.crossing(101));
        assert!(!watch.crossing(10));
        assert!(watch.crossing(1));
        assert!(watch.crossing(0));
        assert!(!watch.crossing(0));
        let mut cliff = ExtinctionWatch::default();
        assert!(!cliff.crossing(200));
        assert!(cliff.crossing(0));
        assert!(!cliff.crossing(0));
    }

    #[test]
    fn extinction_feeding_preserves_complete_periods_and_omits_failed_actions() {
        let mut watch = ExtinctionWatch {
            period_width: 1,
            ..Default::default()
        };
        let flow = GasFlow {
            cell_id: Some(CellId::new(1)),
            x: 0,
            y: 0,
            reaction_id: REACTION_PHOTOSYNTHESIS,
            amount_raw: 1,
            failure: None,
        };
        let bite = GasBite {
            eater: CellId::new(1),
            donor: CellId::new(2),
            fuel_raw: 1,
            biomass_raw: 0,
            membrane_raw: 0,
            x: 0,
            y: 0,
        };
        let mut activity = GasActivity {
            flows: vec![
                flow,
                GasFlow {
                    failure: Some(GasFailure::Oxygen),
                    ..flow
                },
                GasFlow {
                    cell_id: None,
                    ..flow
                },
            ],
            bites: vec![GasBite {
                fuel_raw: 0,
                ..bite
            }],
            ..Default::default()
        };
        for tick in 1..=1025 {
            if tick == 513 {
                activity.flows[0].reaction_id = REACTION_DIGESTION;
                activity.bites.push(bite);
            }
            watch.feeding(tick, &activity);
        }
        let periods = &watch.report.feeding;
        assert!(watch.report.bounded());
        assert_eq!(periods.first().unwrap().first, 1);
        assert_eq!(periods.last().unwrap().last, 1025);
        assert!(
            periods
                .windows(2)
                .all(|pair| pair[0].last + 1 == pair[1].first)
        );
        assert_eq!(periods.iter().map(|p| p.photosynthesis).sum::<u64>(), 512);
        assert_eq!(periods.iter().map(|p| p.digestion).sum::<u64>(), 513);
        assert_eq!(periods.iter().map(|p| p.bites).sum::<u64>(), 513);
        assert_eq!(periods[0].bites, 0);
        assert_eq!(periods.last().unwrap().photosynthesis, 0);
    }
}

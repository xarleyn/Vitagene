//! Derived, bounded history of vertical mutation families (ADR-0041).
//! Nothing in this module is read by the simulation or enters its state hash.
use crate::Simulation;
use std::collections::BTreeMap;
use std::sync::Arc;
use vitagene_core::GenomeId;
use vitagene_genome::{Genome, Opcode, disassemble};
use vitagene_lineage::LineageEventId;

/// One representative edit, never a claim about executed instructions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramChange {
    /// Exactly one instruction moved between two otherwise unchanged genes.
    Moved {
        command: String,
        from: String,
        to: String,
    },
    /// A changed, inserted or removed assembly line, including its gene.
    Edit {
        gene: String,
        before: String,
        after: String,
    },
    /// The program could not be decoded or has no printable difference.
    Unavailable,
}

/// Descendants include further mutations, but not unrelated carriers of identical bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutationFamily {
    pub birth_tick: u64,
    pub parent: u64,
    pub founder: u64,
    pub parent_genome: u64,
    pub genome: u64,
    pub change: Arc<ProgramChange>,
    /// Current size, including the founding mutant while it lives.
    pub living: u64,
    /// Number of offspring born anywhere in this family since its founding.
    pub descendants: u64,
    pub peak: u64,
    pub peak_tick: u64,
    pub majority_tick: Option<u64>,
    pub extinct_tick: Option<u64>,
    /// Parent had no DIGEST opcode and child acquired at least one.
    pub gained_digest: bool,
    /// A positive transfer of material, not damage or a VM attempt.
    pub first_bite_tick: Option<u64>,
    pub first_eater: Option<u64>,
    pub first_donor: Option<u64>,
    pub successful_bites: u64,
    pub transferred_raw: i64,
}

/// A small selection of the strongest and most recent stories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvolutionChronicle {
    pub since_tick: u64,
    pub population: u64,
    pub lost_careers: u64,
    /// Tick before the first sampled bite. Only available in gas profiles.
    pub bite_baseline: Option<u64>,
    pub skipped_births: u64,
    pub forgotten_families: u64,
    pub active: usize,
    pub archived: usize,
    pub stories: Vec<MutationFamily>,
}

const MAX_ACTIVE: usize = 4096;
const MAX_NESTING: usize = 64;
const MAX_ARCHIVED: usize = 32;
const MAX_STORIES: usize = 8;
const MAX_RESTORE_CAREERS: usize = 8192;
const MAX_RESTORE_EVENTS: u64 = 4096;
const MAX_EDIT_CHARS: usize = 140;

/// A non-authoritative observer for one simulation. Call observe after each
/// committed step, before capture is drained. Recreate it when switching worlds.
#[derive(Default)]
pub struct Chronicle {
    /// Unmutated offspring share a path. A slot remains occupied until all of
    /// its live family members are gone, even after further mutations.
    members: BTreeMap<u64, Arc<[u16]>>,
    active: Vec<Option<MutationFamily>>,
    archived: Vec<MutationFamily>,
    since_tick: u64,
    lost_careers: u64,
    skipped_births: u64,
    forgotten_families: u64,
    last_population: u64,
    last_tick: u64,
    bite_baseline: Option<u64>,
}

#[derive(Default)]
struct Boundary {
    births: Vec<(u64, Option<u64>)>,
    deaths: Vec<u64>,
}

impl Chronicle {
    /// Recover the recent, complete suffix of the career archive, if available.
    pub fn new(sim: &Simulation) -> Self {
        let now = sim.tick().get();
        let mut book = Self {
            since_tick: now,
            lost_careers: sim.careers_evicted(),
            last_population: sim.cells().len() as u64,
            last_tick: now,
            bite_baseline: sim.config().ruleset.uses_gas_cycle().then_some(now),
            ..Self::default()
        };
        if now == 0 {
            return book;
        }
        // Recreate only complete boundaries. When the dead archive wraps, a
        // parent missing before the cut must never be treated as a founder.
        let rows: Vec<_> = sim.careers().take(MAX_RESTORE_CAREERS + 1).collect();
        if rows.len() > MAX_RESTORE_CAREERS
            || rows.iter().any(|r| r.observed_from != r.birth_tick)
            || rows.iter().filter(|r| r.death.is_none()).count() != sim.cells().len()
        {
            return book;
        }
        let mut cut = if book.lost_careers == 0 {
            0
        } else {
            rows.iter()
                .filter_map(|r| r.death.map(|(t, _)| t))
                .min()
                .unwrap_or(now)
        };
        let graph = sim.lineage();
        let next = graph.next_event_id().raw();
        let start = next.saturating_sub(MAX_RESTORE_EVENTS).max(1);
        if start > 1 {
            let Some(first) = graph.record_by_event(LineageEventId(start)) else {
                return book;
            };
            cut = cut.max(first.tick.get());
        }
        let mut edits = BTreeMap::new();
        for index in start..next {
            let Some(r) = graph.record_by_event(LineageEventId(index)) else {
                continue;
            };
            if r.tick.get() > cut {
                match r.vertical_parent_ids() {
                    [parent] if *parent != r.genome_id => {
                        edits.insert((r.tick.get(), r.cell_id.raw()), (*parent, r.genome_id));
                    }
                    [_, _, ..] => book.skipped_births += 1,
                    _ => {}
                }
            }
        }
        // A two-parent crossover does not identify which genome belonged
        // to the dividing cell after a restore. Do not invent a comparison.
        let mut by_tick = BTreeMap::<u64, Boundary>::new();
        let mut population = 0_u64;
        for row in rows {
            if row.birth_tick > cut {
                by_tick
                    .entry(row.birth_tick)
                    .or_default()
                    .births
                    .push((row.cell_id, row.parent));
            } else if row.death.is_none_or(|(t, _)| t > cut) {
                population += 1;
            }
            if let Some((t, _)) = row.death
                && t > cut
            {
                by_tick.entry(t).or_default().deaths.push(row.cell_id);
            }
        }
        book.since_tick = cut;
        for (tick, mut events) in by_tick {
            events.births.sort_unstable();
            population += events.births.len() as u64;
            population -= events.deaths.len() as u64;
            for (id, parent) in events.births {
                if let Some(parent) = parent {
                    book.birth(sim, tick, parent, id, edits.get(&(tick, id)).copied());
                }
            }
            for id in events.deaths {
                book.death(id);
            }
            book.finish(tick, population);
        }
        book
    }

    /// Consume this tick's completed events without modifying the simulation.
    pub fn observe(&mut self, sim: &Simulation) {
        let tick = sim.tick().get();
        if tick == self.last_tick {
            return;
        }
        if self.last_tick.checked_add(1) != Some(tick) {
            *self = Self::new(sim);
            return;
        }
        self.last_tick = tick;
        for bite in &sim.gas_activity().bites {
            self.bite(tick, bite);
        }
        let capture = sim.tick_capture();
        let population = sim.cells().len() as u64;
        if capture.divisions.is_empty()
            && capture.deaths.is_empty()
            && self.last_population == population
        {
            return;
        }
        for d in &capture.divisions {
            let edit = (d.parent_genome_id != d.child_genome_id)
                .then_some((d.parent_genome_id, d.child_genome_id));
            self.birth(sim, d.tick, d.parent_cell_id, d.child_cell_id, edit);
        }
        for d in &capture.deaths {
            self.death(d.cell_id);
        }
        self.finish(sim.tick().get(), population);
    }

    /// Injection adds an independent founder. Editing a genome or a field
    /// creates no birth and must not erase the existing observation window.
    pub(crate) fn after_intervention(&mut self, sim: &Simulation) {
        self.last_population = sim.cells().len() as u64;
    }

    fn birth(
        &mut self,
        sim: &Simulation,
        tick: u64,
        parent: u64,
        child: u64,
        edit: Option<(GenomeId, GenomeId)>,
    ) {
        let mut path = self.members.get(&parent).cloned();
        self.for_members(path.as_deref().unwrap_or_default(), |f| {
            f.living += 1;
            f.descendants += 1;
        });
        if let Some((from, to)) = edit {
            let index = self
                .active
                .iter()
                .position(Option::is_none)
                .unwrap_or(self.active.len());
            if index < MAX_ACTIVE && path.as_deref().unwrap_or_default().len() < MAX_NESTING {
                if index == self.active.len() {
                    self.active.push(None);
                }
                let mut next = path.as_deref().unwrap_or_default().to_vec();
                next.push(index as u16);
                path = Some(next.into());
                let (change, gained_digest) = compare(sim, from, to);
                self.active[index] = Some(MutationFamily {
                    birth_tick: tick,
                    parent,
                    founder: child,
                    parent_genome: from.raw(),
                    genome: to.raw(),
                    change: Arc::new(change),
                    gained_digest,
                    first_bite_tick: None,
                    first_eater: None,
                    first_donor: None,
                    successful_bites: 0,
                    transferred_raw: 0,
                    living: 1,
                    descendants: 0,
                    peak: 0,
                    peak_tick: tick,
                    majority_tick: None,
                    extinct_tick: None,
                });
            } else {
                self.skipped_births += 1;
            }
        }
        if let Some(path) = path {
            self.members.insert(child, path);
        }
    }

    fn for_members(&mut self, path: &[u16], mut f: impl FnMut(&mut MutationFamily)) {
        for &index in path {
            if let Some(family) = &mut self.active[index as usize] {
                f(family);
            }
        }
    }

    fn bite(&mut self, tick: u64, bite: &crate::GasBite) {
        let amount = bite
            .fuel_raw
            .saturating_add(bite.biomass_raw)
            .saturating_add(bite.membrane_raw);
        if amount <= 0 {
            return;
        }
        let id = bite.eater.raw();
        if let Some(path) = self.members.get(&id).cloned() {
            self.for_members(&path, |f| {
                f.first_bite_tick.get_or_insert(tick);
                f.first_eater.get_or_insert(id);
                f.first_donor.get_or_insert(bite.donor.raw());
                f.successful_bites = f.successful_bites.saturating_add(1);
                f.transferred_raw = f.transferred_raw.saturating_add(amount);
            });
        }
    }

    fn death(&mut self, id: u64) {
        if let Some(path) = self.members.remove(&id) {
            self.for_members(&path, |f| f.living -= 1);
        }
    }

    /// Count only committed populations, never transient counts mid-step.
    fn finish(&mut self, tick: u64, population: u64) {
        self.last_population = population;
        for slot in &mut self.active {
            let Some(f) = slot.as_mut() else {
                continue;
            };
            if f.living == 0 {
                f.extinct_tick = Some(tick);
                self.archived.push(slot.take().unwrap());
                if self.archived.len() > MAX_ARCHIVED {
                    let least = self
                        .archived
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, f)| {
                            (
                                f.gained_digest && f.successful_bites > 0,
                                f.peak,
                                f.extinct_tick,
                                f.founder,
                            )
                        })
                        .unwrap()
                        .0;
                    self.archived.swap_remove(least);
                    self.forgotten_families += 1;
                }
            } else {
                if f.living > f.peak {
                    f.peak = f.living;
                    f.peak_tick = tick;
                }
                if f.living > population / 2 {
                    f.majority_tick.get_or_insert(tick);
                }
            }
        }
    }

    /// Return a bounded, immutable selection with explicit observation limits.
    pub fn report(&self) -> EvolutionChronicle {
        use std::cmp::Reverse;
        let mut rows: Vec<_> = self.active.iter().flatten().collect();
        let active = rows.len();
        rows.extend(&self.archived);
        rows.sort_unstable_by_key(|f| {
            Reverse((f.peak, f.living, f.descendants, f.birth_tick, f.founder))
        });
        // Surface a demonstrated new feeding ability, a recent birth and a
        // completed story even when several older branches dominate by size.
        let mut stories: Vec<_> = rows.iter().take(MAX_STORIES - 3).copied().collect();
        for choice in [
            rows.iter()
                .filter(|f| f.gained_digest && f.successful_bites > 0)
                .max_by_key(|f| (f.successful_bites, f.peak))
                .copied(),
            rows.iter().find(|f| f.extinct_tick.is_some()).copied(),
            rows.iter()
                .max_by_key(|f| (f.birth_tick, f.founder))
                .copied(),
        ]
        .into_iter()
        .flatten()
        {
            if !stories.iter().any(|f| f.founder == choice.founder) {
                stories.push(choice);
            }
        }
        for row in rows {
            if stories.len() >= MAX_STORIES {
                break;
            }
            if !stories.iter().any(|f| f.founder == row.founder) {
                stories.push(row);
            }
        }
        stories.sort_by_key(|f| Reverse((f.gained_digest && f.successful_bites > 0, f.peak)));
        EvolutionChronicle {
            since_tick: self.since_tick,
            population: self.last_population,
            lost_careers: self.lost_careers,
            bite_baseline: self.bite_baseline,
            skipped_births: self.skipped_births,
            forgotten_families: self.forgotten_families,
            active,
            archived: self.archived.len(),
            stories: stories.into_iter().cloned().collect(),
        }
    }
}

fn compare(sim: &Simulation, from: GenomeId, to: GenomeId) -> (ProgramChange, bool) {
    let decode = |id| Genome::decode(sim.genomes().get_bytes(id)?).ok();
    match (decode(from), decode(to)) {
        (Some(a), Some(b)) => (program_change(&a, &b), gained_digest(&a, &b)),
        _ => (ProgramChange::Unavailable, false),
    }
}

fn gained_digest(parent: &Genome, child: &Genome) -> bool {
    let has = |genome: &Genome| {
        genome.genes.iter().any(|g| {
            g.instructions
                .iter()
                .any(|i| i.opcode() == Some(Opcode::Digest))
        })
    };
    !has(parent) && has(child)
}

fn short(value: &str) -> String {
    let mut chars = value.chars();
    let mut s: String = chars.by_ref().take(MAX_EDIT_CHARS).collect();
    if chars.next().is_some() {
        s.push('…');
    }
    s
}

fn program_change(a: &Genome, b: &Genome) -> ProgramChange {
    let (left, right) = (disassemble(a), disassemble(b));
    let lines = |s: &str| {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (before, after) = (lines(&left), lines(&right));
    let first = before
        .iter()
        .zip(&after)
        .take_while(|(l, r)| l == r)
        .count();
    let (old, new) = (&before[first..], &after[first..]);
    if old.is_empty() && new.is_empty() {
        return ProgramChange::Unavailable;
    }
    let header = |src: &[String], index: usize| {
        src.iter()
            .take(index + 1)
            .rev()
            .find(|l| l.starts_with("GENE "))
            .map_or(String::new(), |l| short(l))
    };
    if old.len() == new.len() && old.len() > 1 {
        let last = old.iter().zip(new).rposition(|(x, y)| x != y).unwrap();
        let moved = if old[0] == new[last] && old[1..=last] == new[..last] {
            Some((0, last))
        } else if new[0] == old[last] && new[1..=last] == old[..last] {
            Some((last, 0))
        } else {
            None
        };
        if let Some((i, j)) = moved {
            let from = header(&before, first + i);
            let to = header(&after, first + j);
            let command = &old[i];
            if from != to
                && !command.starts_with("GENE ")
                && command != "END"
                && !from.is_empty()
                && !to.is_empty()
            {
                return ProgramChange::Moved {
                    command: short(command),
                    from,
                    to,
                };
            }
        }
    }
    let gene = header(&before, first);
    let unchanged_suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let excerpt = |lines: &[String]| {
        if lines.len() > unchanged_suffix {
            short(&lines[0])
        } else {
            String::new()
        }
    };
    ProgramChange::Edit {
        gene,
        before: excerpt(old),
        after: excerpt(new),
    }
}

#[cfg(test)]
#[path = "../tests/unit/chronicle_tests.rs"]
mod tests;

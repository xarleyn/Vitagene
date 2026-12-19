use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::Tick;

use crate::metrics::depth_summary_x2;

use super::helpers::{advance_thresholds, initial_next_threshold, median_population};
use super::state::*;
use super::types::*;

/// Stateful milestone detector facade emitting data-only events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneDetector {
    config: DetectorConfig,
    state: DetectorState,
}

impl Default for MilestoneDetector {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl MilestoneDetector {
    /// Creates a detector with fresh state and the supplied configuration.
    pub fn new(config: DetectorConfig) -> Self {
        Self {
            config,
            state: DetectorState::default(),
        }
    }

    /// Restores a detector from persisted state.
    ///
    /// Restored high-water marks, rolling samples, thresholds, cooldown
    /// timestamps, caps and episode/once-only flags prevent duplicate
    /// milestones after a reload.
    pub fn from_state(config: DetectorConfig, state: DetectorState) -> Self {
        Self { config, state }
    }

    /// Current configuration.
    pub fn config(&self) -> &DetectorConfig {
        &self.config
    }

    /// Borrows persisted detector state for snapshots.
    pub fn state(&self) -> &DetectorState {
        &self.state
    }

    /// Consumes the detector and returns its persisted state.
    pub fn into_state(self) -> DetectorState {
        self.state
    }

    /// Replaces persisted detector state.
    pub fn restore_state(&mut self, state: DetectorState) {
        self.state = state;
    }

    /// Returns `true` when a crash sample is due at `tick` under the
    /// configured sample interval (tick 0 is a valid analytics observation).
    pub fn is_population_sample_due(&self, tick: Tick) -> bool {
        self.config.sample_interval_ticks > 0
            && self.config.crash_window_samples > 0
            && tick.get().is_multiple_of(self.config.sample_interval_ticks)
    }

    /// Observes birth-depth distributions, optionally per lineage.
    ///
    /// Empty distributions have no median and are ignored (high-water marks
    /// remain unchanged). Crossing one or more generation thresholds updates
    /// the corresponding high-water mark, advances `next_generation_threshold`
    /// past processed thresholds, and emits at most one coalesced reason per
    /// overall/lineage track carrying the highest crossed threshold. Exact
    /// doubled medians (`median_x2`) drive threshold comparisons so large
    /// depths are not affected by Q16.16 saturation.
    pub fn observe_generation(
        &mut self,
        tick: Tick,
        overall_depths: &[u32],
        per_lineage_depths: &[(u64, &[u32])],
    ) -> Vec<MilestoneEvent> {
        let step = self.config.generation_step;
        if step == 0 {
            return Vec::new();
        }
        let mut reasons = Vec::new();
        let mut metrics = MilestoneMetrics::default();

        if !overall_depths.is_empty() {
            let (median, median_x2, max_depth) = depth_summary_x2(overall_depths);
            if let (Some(median), Some(median_x2)) = (median, median_x2) {
                metrics.population = u32::try_from(overall_depths.len()).unwrap_or(u32::MAX);
                metrics.median_birth_depth = Some(median);
                metrics.median_birth_depth_x2 = Some(median_x2);
                metrics.max_birth_depth = max_depth;

                if self.state.generation.next_generation_threshold == 0 {
                    self.state.generation.next_generation_threshold = initial_next_threshold(
                        self.state.generation.overall_high_water_x2,
                        self.state.generation.overall_high_water,
                        step,
                    );
                }
                let old_high = self.state.generation.overall_high_water;
                self.state.generation.overall_high_water =
                    Some(old_high.map_or(median, |value| value.max(median)));
                self.state.generation.overall_high_water_x2 = Some(
                    self.state
                        .generation
                        .overall_high_water_x2
                        .map_or(median_x2, |value| value.max(median_x2)),
                );
                let (threshold, next_after) = advance_thresholds(
                    self.state.generation.next_generation_threshold,
                    median_x2,
                    step,
                );
                self.state.generation.next_generation_threshold = next_after;
                if let Some(threshold) = threshold {
                    reasons.push(MilestoneReason::GenerationThreshold {
                        threshold,
                        median_birth_depth: median,
                        lineage_id: None,
                    });
                    metrics.generation_threshold = Some(threshold);
                }
            }
        }

        // Merge duplicate lineage entries deterministically.
        let mut lineage_map: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
        for (lineage_id, depths) in per_lineage_depths {
            lineage_map
                .entry(*lineage_id)
                .or_default()
                .extend_from_slice(depths);
        }

        for (lineage_id, depths) in lineage_map {
            if depths.is_empty() {
                continue;
            }
            let (median, median_x2, max_depth) = depth_summary_x2(&depths);
            let (Some(median), Some(median_x2)) = (median, median_x2) else {
                continue;
            };
            let next_entry = self
                .state
                .generation
                .per_lineage_next_threshold
                .entry(lineage_id)
                .or_insert(0);
            if *next_entry == 0 {
                *next_entry = initial_next_threshold(
                    None,
                    self.state
                        .generation
                        .per_lineage_high_water
                        .get(&lineage_id)
                        .copied(),
                    step,
                );
            }
            let old_high = self
                .state
                .generation
                .per_lineage_high_water
                .get(&lineage_id)
                .copied();
            self.state.generation.per_lineage_high_water.insert(
                lineage_id,
                old_high.map_or(median, |value| value.max(median)),
            );
            let (threshold, next_after) = advance_thresholds(*next_entry, median_x2, step);
            *next_entry = next_after;
            if let Some(threshold) = threshold {
                reasons.push(MilestoneReason::GenerationThreshold {
                    threshold,
                    median_birth_depth: median,
                    lineage_id: Some(lineage_id),
                });
                if metrics.median_birth_depth.is_none() {
                    metrics.population = u32::try_from(depths.len()).unwrap_or(u32::MAX);
                    metrics.median_birth_depth = Some(median);
                    metrics.median_birth_depth_x2 = Some(median_x2);
                    metrics.max_birth_depth = max_depth;
                    metrics.lineage_id = Some(lineage_id);
                }
                if metrics
                    .generation_threshold
                    .is_none_or(|current| threshold > current)
                {
                    metrics.generation_threshold = Some(threshold);
                }
            }
        }

        let events = self.submit_reasons(tick, reasons, metrics);
        for event in &events {
            for reason in &event.reasons {
                if let MilestoneReason::GenerationThreshold {
                    threshold,
                    lineage_id,
                    ..
                } = reason
                {
                    match lineage_id {
                        None => {
                            if *threshold > self.state.generation.highest_threshold_emitted {
                                self.state.generation.highest_threshold_emitted = *threshold;
                            }
                        }
                        Some(lineage_id) => {
                            let entry = self
                                .state
                                .generation
                                .per_lineage_highest_threshold_emitted
                                .entry(*lineage_id)
                                .or_insert(0);
                            if *threshold > *entry {
                                *entry = *threshold;
                            }
                        }
                    }
                }
            }
        }
        events
    }

    /// Observes a population count for crash and extinction detection.
    ///
    /// Extinction is evaluated on every call (`previous > 0 && current == 0`,
    /// one event per extinction episode; an empty world at tick 0 emits
    /// nothing). Crash sampling only happens on ticks that are multiples of
    /// `sample_interval_ticks` (once per 60 ticks by default). The baseline is
    /// the floored median of the previous `crash_window_samples` samples,
    /// requiring a full window and `baseline >= crash_min_baseline`; crash
    /// fires when `population <= (100 - crash_drop_percent)%` of baseline
    /// (default `<= 20%`, equality included). After a trigger the baseline is
    /// saved, `armed = false`, and a cooldown of `crash_cooldown_ticks` starts.
    /// Rearm requires cooldown expiry and `crash_rearm_samples` consecutive
    /// samples at `>= crash_rearm_percent` of the saved baseline. Crash and
    /// extinction at the same tick coalesce into one event.
    pub fn observe_population(&mut self, tick: Tick, population: u32) -> Vec<MilestoneEvent> {
        let mut reasons = Vec::new();
        if population > self.state.crash.highest_population {
            self.state.crash.highest_population = population;
        }

        if population > 0 {
            self.state.extinction.seen_life = true;
            self.state.extinction.previous_positive = true;
            self.state.extinction.emitted = false;
            self.state.extinction.last_nonzero_population = population;
        } else if self.state.extinction.previous_positive && !self.state.extinction.emitted {
            self.state.extinction.emitted = true;
            self.state.extinction.previous_positive = false;
            reasons.push(MilestoneReason::Extinction {
                last_population: self.state.extinction.last_nonzero_population,
            });
        }

        let sample_due = self.is_population_sample_due(tick)
            && self
                .state
                .crash
                .last_sample_tick
                .is_none_or(|last| tick > last);
        let baseline = if sample_due {
            self.process_crash_sample(tick, population, &mut reasons)
        } else {
            None
        };

        let metrics = MilestoneMetrics {
            population,
            baseline_population: baseline,
            ..Default::default()
        };
        self.submit_reasons(tick, reasons, metrics)
    }

    fn process_crash_sample(
        &mut self,
        tick: Tick,
        population: u32,
        reasons: &mut Vec<MilestoneReason>,
    ) -> Option<u32> {
        let window_samples = usize::try_from(self.config.crash_window_samples)
            .unwrap_or(usize::MAX)
            .max(1);
        let full_window = self.state.crash.samples.len() >= window_samples;
        let baseline = if full_window {
            median_population(&self.state.crash.samples)
        } else {
            None
        };
        let baseline_qualifies =
            baseline.is_some_and(|value| value >= self.config.crash_min_baseline);

        if self.state.crash.armed {
            if let (Some(baseline_value), true) = (baseline, baseline_qualifies) {
                let remaining_percent =
                    100u32.saturating_sub(self.config.crash_drop_percent.min(100));
                let crashed = u128::from(population) * 100
                    <= u128::from(baseline_value) * u128::from(remaining_percent);
                if crashed {
                    self.state.crash.armed = false;
                    self.state.crash.saved_baseline = Some(baseline_value);
                    self.state.crash.rearm_streak = 0;
                    self.state.crash.last_trigger_tick = Some(tick);
                    self.state.crash.cooldown_until_tick = Some(Tick(
                        tick.get().saturating_add(self.config.crash_cooldown_ticks),
                    ));
                    let drop = baseline_value.saturating_sub(population);
                    let actual_drop_percent =
                        u32::try_from(u64::from(drop) * 100 / u64::from(baseline_value.max(1)))
                            .unwrap_or(u32::MAX);
                    reasons.push(MilestoneReason::PopulationCrash {
                        baseline: baseline_value,
                        population,
                        drop_percent: actual_drop_percent,
                    });
                }
            }
        } else {
            let cooldown_expired = self
                .state
                .crash
                .cooldown_until_tick
                .is_none_or(|until| tick.get() >= until.get());
            if cooldown_expired {
                let saved_baseline = self.state.crash.saved_baseline.unwrap_or(0);
                let rearm_percent = self.config.crash_rearm_percent.min(100);
                let strong_enough = u128::from(population) * 100
                    >= u128::from(saved_baseline) * u128::from(rearm_percent);
                if strong_enough {
                    self.state.crash.rearm_streak = self.state.crash.rearm_streak.saturating_add(1);
                    if self.state.crash.rearm_streak >= self.config.crash_rearm_samples.max(1) {
                        self.state.crash.armed = true;
                        self.state.crash.saved_baseline = None;
                        self.state.crash.rearm_streak = 0;
                        self.state.crash.cooldown_until_tick = None;
                    }
                } else {
                    self.state.crash.rearm_streak = 0;
                }
            } else {
                self.state.crash.rearm_streak = 0;
            }
        }

        self.state.crash.samples.push_back((tick, population));
        while self.state.crash.samples.len() > window_samples {
            self.state.crash.samples.pop_front();
        }
        self.state.crash.last_sample_tick = Some(tick);
        baseline
    }

    /// Observes an explicit multicellular signal.
    ///
    /// An organism qualifies only while `connected` and `cell_count >=
    /// multicellular_min_cells`; breaks reset its streak. A milestone is
    /// emitted once when the streak lasts at least
    /// `multicellular_sustain_ticks` and multicellular reproduction has been
    /// observed during that same streak.
    pub fn observe_multicellular(
        &mut self,
        observation: &MulticellularObservation,
    ) -> Vec<MilestoneEvent> {
        if self.state.multicellular.emitted {
            return Vec::new();
        }
        let obs = *observation;
        let min_cells = self.config.multicellular_min_cells;
        let sustain_ticks = self.config.multicellular_sustain_ticks;
        let qualifies = obs.connected && obs.cell_count >= min_cells;
        if !qualifies {
            self.state.multicellular.streaks.remove(&obs.organism_id);
            return Vec::new();
        }

        if let Some(existing) = self.state.multicellular.streaks.get(&obs.organism_id)
            && obs.tick < existing.last_tick
        {
            return Vec::new();
        }
        let streak = self
            .state
            .multicellular
            .streaks
            .entry(obs.organism_id)
            .or_insert(MulticellularStreak {
                start_tick: obs.tick,
                last_tick: obs.tick,
                reproduced: false,
                max_cell_count: 0,
            });
        streak.last_tick = obs.tick;
        if obs.reproduced_multicellular {
            streak.reproduced = true;
        }
        streak.max_cell_count = streak.max_cell_count.max(obs.cell_count);
        let sustained_ticks = streak
            .last_tick
            .get()
            .saturating_sub(streak.start_tick.get());
        let reproduced = streak.reproduced;
        let cell_count = streak.max_cell_count;

        if reproduced && sustained_ticks >= sustain_ticks {
            let reason = MilestoneReason::FirstStableMulticellularLineage {
                organism_id: obs.organism_id,
                cell_count,
                sustained_ticks,
                reproduced: true,
            };
            let metrics = MilestoneMetrics {
                organism_id: Some(obs.organism_id),
                organism_cell_count: Some(cell_count),
                ..Default::default()
            };
            let events = self.submit_reasons(obs.tick, vec![reason], metrics);
            if !events.is_empty() {
                self.state.multicellular.emitted = true;
                self.state.multicellular.streaks.clear();
            }
            return events;
        }
        Vec::new()
    }

    /// Observes one new-lineage sample.
    ///
    /// The milestone fires once per lineage when the distance threshold,
    /// minimum living descendants and minimum vertical transmissions all hold
    /// continuously for at least the persistence window (defaults: distance
    /// `>= 0.35`, descendants `>= 8`, transmissions `>= 2`, `600` ticks). A
    /// failure of any criterion resets the streak. A stale tick older than the
    /// lineage streak's last tick is ignored.
    pub fn observe_new_lineage(
        &mut self,
        observation: &NewLineageObservation,
    ) -> Vec<MilestoneEvent> {
        let obs = *observation;
        if self
            .state
            .new_lineage
            .emitted_lineages
            .contains(&obs.lineage_id)
        {
            return Vec::new();
        }
        if let Some(streak) = self.state.new_lineage.streaks.get(&obs.lineage_id)
            && obs.tick < streak.last_tick
        {
            return Vec::new();
        }
        let distance = obs.effective_distance();
        let threshold = self.config.new_lineage_novelty_threshold;
        let qualifies = distance >= threshold
            && obs.living_descendants >= self.config.new_lineage_min_descendants
            && obs.vertical_transmissions >= self.config.new_lineage_min_vertical_transmissions;
        if !qualifies {
            self.state.new_lineage.streaks.remove(&obs.lineage_id);
            return Vec::new();
        }

        let persistence = self.config.new_lineage_persistence_ticks;
        let streak = self
            .state
            .new_lineage
            .streaks
            .entry(obs.lineage_id)
            .or_insert(LineageNoveltyStreak {
                start_tick: obs.tick,
                last_tick: obs.tick,
                novelty: distance,
            });
        streak.last_tick = obs.tick;
        streak.novelty = distance;
        let sustained_ticks = streak
            .last_tick
            .get()
            .saturating_sub(streak.start_tick.get());

        if sustained_ticks >= persistence {
            let lineage_id = obs.lineage_id;
            let reason = MilestoneReason::NewLineage {
                lineage_id,
                novelty: distance,
                sustained_ticks,
            };
            let metrics = MilestoneMetrics {
                lineage_id: Some(lineage_id),
                lineage_distance: Some(distance),
                living_descendants: Some(obs.living_descendants),
                vertical_transmissions: Some(obs.vertical_transmissions),
                ..Default::default()
            };
            let events = self.submit_reasons(obs.tick, vec![reason], metrics);
            if !events.is_empty() {
                self.state.new_lineage.streaks.remove(&lineage_id);
                self.state.new_lineage.emitted_lineages.insert(lineage_id);
            }
            return events;
        }
        Vec::new()
    }

    fn category_allowed(&self, category: MilestoneCategory, tick: Tick) -> bool {
        if let Some(cap) = self.config.category_caps.cap(category) {
            let emitted = self
                .state
                .emitted_counts
                .get(&category)
                .copied()
                .unwrap_or(0);
            if emitted >= cap {
                return false;
            }
        }
        // Crash has its own dedicated cooldown and rearm state.
        if category != MilestoneCategory::PopulationCrash
            && !category.is_critical()
            && let Some(last_tick) = self.state.cooldowns.last_emitted.get(&category)
            && tick.get().saturating_sub(last_tick.get()) < self.config.cooldown_ticks
        {
            return false;
        }
        true
    }

    fn submit_reasons(
        &mut self,
        tick: Tick,
        mut reasons: Vec<MilestoneReason>,
        metrics: MilestoneMetrics,
    ) -> Vec<MilestoneEvent> {
        if reasons.is_empty() {
            return Vec::new();
        }
        reasons.sort();
        let mut emitted_reasons = Vec::with_capacity(reasons.len());
        let mut emitted_categories: BTreeSet<MilestoneCategory> = BTreeSet::new();
        for reason in reasons {
            let category = reason.category();
            if self.category_allowed(category, tick) {
                emitted_categories.insert(category);
                emitted_reasons.push(reason);
            }
        }
        if emitted_reasons.is_empty() {
            return Vec::new();
        }
        for category in emitted_categories {
            let count = self.state.emitted_counts.entry(category).or_insert(0);
            *count = count.saturating_add(1);
            self.state.cooldowns.last_emitted.insert(category, tick);
        }
        vec![MilestoneEvent {
            tick,
            reasons: emitted_reasons,
            metrics,
        }]
    }
}

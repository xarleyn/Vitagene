#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Milestones / DetectorState view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorStatusView {
    pub category: SimV2MilestoneCategory,
    pub label: String,
    pub emitted_count: u32,
    pub cooldown_last_tick: Option<u64>,
    pub status_line: String,
    pub detail_lines: Vec<String>,
    pub selection_origin: String,
    pub provisional_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneReasonView {
    pub category_label: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneEvidenceRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneCardView {
    pub sequence: u64,
    pub tick: u64,
    pub categories: Vec<String>,
    pub reasons: Vec<MilestoneReasonView>,
    pub evidence: Vec<MilestoneEvidenceRow>,
    pub source: String,
    pub selection_origin: String,
    pub provenance: String,
    pub provisional_note: String,
}

pub fn milestone_category_label(lang: Language, category: SimV2MilestoneCategory) -> String {
    let key = match category {
        SimV2MilestoneCategory::Generation => "timeline.category.generation",
        SimV2MilestoneCategory::PopulationCrash => "timeline.category.population_crash",
        SimV2MilestoneCategory::Extinction => "timeline.category.extinction",
        SimV2MilestoneCategory::Multicellular => "timeline.category.multicellular",
        SimV2MilestoneCategory::NewLineage => "timeline.category.new_lineage",
    };
    tr(lang, key)
}

pub(super) fn unavailable(lang: Language) -> String {
    tr(lang, "timeline.value.unavailable")
}

pub(super) fn opt_u64(v: Option<u64>, lang: Language) -> String {
    v.map_or_else(|| unavailable(lang), |value| value.to_string())
}

pub(super) fn opt_u32(v: Option<u32>, lang: Language) -> String {
    v.map_or_else(|| unavailable(lang), |value| value.to_string())
}

pub(super) fn opt_q16(v: Option<i32>, lang: Language) -> String {
    v.map_or_else(
        || unavailable(lang),
        |raw| format!("{} (raw {raw} Q16.16)", format_q16_16(i64::from(raw), 3)),
    )
}

pub(super) fn selection_origin_unavailable(lang: Language) -> String {
    format!(
        "{}: {}",
        tr(lang, "timeline.milestones.selection_origin"),
        tr(lang, "timeline.milestones.selection_origin_unavailable")
    )
}

pub(super) fn provenance_unavailable(lang: Language) -> String {
    format!(
        "{}: {}",
        tr(lang, "timeline.milestones.provenance"),
        tr(lang, "timeline.milestones.provenance_unavailable")
    )
}

pub(super) fn milestone_reason_view(
    lang: Language,
    reason: &MilestoneReasonV1,
) -> MilestoneReasonView {
    let category_label = milestone_category_label(lang, reason.category());
    let summary = match reason {
        MilestoneReasonV1::GenerationThreshold {
            threshold,
            median_birth_depth_q16_16,
            lineage_id,
        } => format!(
            "{}: threshold={threshold} · median_birth_depth={} · lineage_id={}",
            tr(lang, "timeline.reason.generation_threshold"),
            opt_q16(Some(*median_birth_depth_q16_16), lang),
            opt_u64(*lineage_id, lang)
        ),
        MilestoneReasonV1::PopulationCrash {
            baseline,
            population,
            drop_percent,
        } => format!(
            "{}: baseline={baseline} · population={population} · drop_percent={drop_percent}%",
            tr(lang, "timeline.reason.population_crash"),
        ),
        MilestoneReasonV1::Extinction { last_population } => format!(
            "{}: last_population={last_population}",
            tr(lang, "timeline.reason.extinction"),
        ),
        MilestoneReasonV1::FirstStableMulticellularLineage {
            organism_id,
            cell_count,
            sustained_ticks,
            reproduced,
        } => format!(
            "{}: organism_id={organism_id} · cell_count={cell_count} · sustained_ticks={sustained_ticks} · reproduced={reproduced}",
            tr(lang, "timeline.reason.first_stable_multicellular"),
        ),
        MilestoneReasonV1::NewLineage {
            lineage_id,
            novelty_q16_16,
            sustained_ticks,
        } => format!(
            "{}: lineage_id={lineage_id} · novelty={} · sustained_ticks={sustained_ticks}",
            tr(lang, "timeline.reason.new_lineage"),
            opt_q16(Some(*novelty_q16_16), lang)
        ),
    };
    MilestoneReasonView {
        category_label,
        summary,
    }
}

pub(super) fn milestone_evidence(
    lang: Language,
    metrics: &MilestoneMetricsV1,
) -> Vec<MilestoneEvidenceRow> {
    let row = |label_key, value| MilestoneEvidenceRow {
        label: tr(lang, label_key),
        value,
    };
    vec![
        row(
            "timeline.metrics.population",
            format!("{} {}", metrics.population, tr(lang, "unit.cells")),
        ),
        row(
            "timeline.metrics.baseline_population",
            opt_u32(metrics.baseline_population, lang),
        ),
        row(
            "timeline.metrics.median_birth_depth",
            opt_q16(metrics.median_birth_depth_q16_16, lang),
        ),
        row(
            "timeline.metrics.median_birth_depth_x2",
            metrics.median_birth_depth_x2.map_or_else(
                || unavailable(lang),
                |x2| {
                    let displayed = if x2 % 2 == 0 {
                        format!("{}", x2 / 2)
                    } else {
                        format!("{}.5", x2 / 2)
                    };
                    format!("{x2} (depth {displayed})")
                },
            ),
        ),
        row(
            "timeline.metrics.max_birth_depth",
            opt_u32(metrics.max_birth_depth, lang),
        ),
        row(
            "timeline.metrics.generation_threshold",
            opt_u32(metrics.generation_threshold, lang),
        ),
        row(
            "timeline.metrics.organism_id",
            opt_u64(metrics.organism_id, lang),
        ),
        row(
            "timeline.metrics.organism_cell_count",
            opt_u32(metrics.organism_cell_count, lang),
        ),
        row(
            "timeline.metrics.lineage_id",
            opt_u64(metrics.lineage_id, lang),
        ),
        row(
            "timeline.metrics.lineage_distance",
            opt_q16(metrics.lineage_distance_q16_16, lang),
        ),
        row(
            "timeline.metrics.living_descendants",
            opt_u32(metrics.living_descendants, lang),
        ),
        row(
            "timeline.metrics.vertical_transmissions",
            opt_u32(metrics.vertical_transmissions, lang),
        ),
    ]
}

/// Builds detector status cards from canonical `DetectorStateV1`.
pub fn build_detector_statuses(state: &DetectorStateV1, lang: Language) -> Vec<DetectorStatusView> {
    let emitted_for = |category: SimV2MilestoneCategory| {
        state
            .emitted_counts
            .iter()
            .find(|entry| entry.category == category)
            .map(|entry| entry.count)
            .unwrap_or(0)
    };
    let cooldown_for = |category: SimV2MilestoneCategory| {
        state
            .cooldowns
            .iter()
            .find(|entry| entry.category == category)
            .map(|entry| entry.last_emitted_tick)
    };
    let provisional = tr(lang, "timeline.milestones.card_provisional");
    let origin = selection_origin_unavailable(lang);
    let category = |cat: SimV2MilestoneCategory| {
        (
            milestone_category_label(lang, cat),
            emitted_for(cat),
            cooldown_for(cat),
        )
    };
    let generation = category(SimV2MilestoneCategory::Generation);
    let crash = category(SimV2MilestoneCategory::PopulationCrash);
    let extinction = category(SimV2MilestoneCategory::Extinction);
    let multicellular = category(SimV2MilestoneCategory::Multicellular);
    let new_lineage = category(SimV2MilestoneCategory::NewLineage);
    vec![
        DetectorStatusView {
            category: SimV2MilestoneCategory::Generation,
            label: generation.0,
            emitted_count: generation.1,
            cooldown_last_tick: generation.2,
            status_line: format!(
                "next_generation_threshold={} · highest_threshold_emitted={} · high_water={} · per_lineage_high_water={} · per_lineage_next_threshold={}",
                state.generation.next_generation_threshold,
                state.generation.highest_threshold_emitted,
                opt_q16(state.generation.overall_high_water_q16_16, lang),
                state.generation.per_lineage_high_water.len(),
                state.generation.per_lineage_next_threshold.len(),
            ),
            detail_lines: vec![
                format!(
                    "overall_high_water_x2={} · per_lineage_highest_emitted={}",
                    opt_u64(state.generation.overall_high_water_x2, lang),
                    state.generation.per_lineage_highest_threshold_emitted.len()
                ),
                format!(
                    "per_lineage_high_water={} · per_lineage_next_threshold={}",
                    state.generation.per_lineage_high_water.len(),
                    state.generation.per_lineage_next_threshold.len()
                ),
            ],
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::PopulationCrash,
            label: crash.0,
            emitted_count: crash.1,
            cooldown_last_tick: crash.2,
            status_line: format!(
                "armed={} · saved_baseline={} · rearm_streak={} · highest_population={} · samples={}",
                state.crash.armed,
                opt_u32(state.crash.saved_baseline, lang),
                state.crash.rearm_streak,
                state.crash.highest_population,
                state.crash.samples.len(),
            ),
            detail_lines: vec![
                format!(
                    "cooldown_until_tick={} · last_trigger_tick={} · last_sample_tick={}",
                    opt_u64(state.crash.cooldown_until_tick, lang),
                    opt_u64(state.crash.last_trigger_tick, lang),
                    opt_u64(state.crash.last_sample_tick, lang)
                ),
                format!("crash_samples={}", state.crash.samples.len()),
            ],
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::Extinction,
            label: extinction.0,
            emitted_count: extinction.1,
            cooldown_last_tick: extinction.2,
            status_line: format!(
                "seen_life={} · emitted={} · last_nonzero_population={} · previous_positive={}",
                state.extinction.seen_life,
                state.extinction.emitted,
                state.extinction.last_nonzero_population,
                state.extinction.previous_positive,
            ),
            detail_lines: Vec::new(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::Multicellular,
            label: multicellular.0,
            emitted_count: multicellular.1,
            cooldown_last_tick: multicellular.2,
            status_line: format!(
                "emitted={} · streaks={}",
                state.multicellular.emitted,
                state.multicellular.streaks.len(),
            ),
            detail_lines: state
                .multicellular
                .streaks
                .iter()
                .take(4)
                .map(|streak| {
                    format!(
                        "organism_id={} · start_tick={} · last_tick={} · reproduced={} · max_cell_count={}",
                        streak.organism_id,
                        streak.start_tick,
                        streak.last_tick,
                        streak.reproduced,
                        streak.max_cell_count
                    )
                })
                .collect(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::NewLineage,
            label: new_lineage.0,
            emitted_count: new_lineage.1,
            cooldown_last_tick: new_lineage.2,
            status_line: format!(
                "emitted_lineages={} · streaks={}",
                state.new_lineage.emitted_lineages.len(),
                state.new_lineage.streaks.len(),
            ),
            detail_lines: state
                .new_lineage
                .streaks
                .iter()
                .take(4)
                .map(|streak| {
                    format!(
                        "lineage_id={} · start_tick={} · last_tick={} · novelty={}",
                        streak.lineage_id,
                        streak.start_tick,
                        streak.last_tick,
                        format_q16_16(i64::from(streak.novelty_q16_16), 3)
                    )
                })
                .collect(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
    ]
}

/// Builds milestone cards with detector category, typed reason, exact evidence
/// metrics and honest Unavailable provenance/SelectionOrigin markers.
pub fn build_milestone_cards(
    events: &[MilestoneEventV1],
    lang: Language,
) -> Vec<MilestoneCardView> {
    events
        .iter()
        .map(|event| {
            let reasons: Vec<MilestoneReasonView> = event
                .reasons
                .iter()
                .map(|reason| milestone_reason_view(lang, reason))
                .collect();
            let mut category_set = BTreeSet::new();
            let mut categories = Vec::new();
            for reason in &event.reasons {
                let category = reason.category();
                if category_set.insert(category) {
                    categories.push(milestone_category_label(lang, category));
                }
            }
            MilestoneCardView {
                sequence: event.sequence,
                tick: event.tick,
                categories,
                reasons,
                evidence: milestone_evidence(lang, &event.metrics),
                source: "GetMilestones (0x4006) -> MilestonesResultV1 -> MilestoneEventV1"
                    .to_owned(),
                selection_origin: selection_origin_unavailable(lang),
                provenance: provenance_unavailable(lang),
                provisional_note: tr(lang, "timeline.milestones.card_provisional"),
            }
        })
        .collect()
}

/// Explicit provenance/history gaps for the Milestones panel.
pub fn milestone_gap_notices(lang: Language) -> Vec<String> {
    vec![
        tr(lang, "timeline.milestones.gap.replay"),
        tr(lang, "timeline.milestones.gap.provisional"),
        tr(lang, "timeline.milestones.gap.origin"),
    ]
}

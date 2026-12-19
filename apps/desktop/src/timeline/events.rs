#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Event Log view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EventLogFilter {
    #[default]
    All,
    Birth,
    Division,
    Death,
    Mutation,
    HorizontalTransfer,
}

impl EventLogFilter {
    pub const ALL: [EventLogFilter; 6] = [
        EventLogFilter::All,
        EventLogFilter::Birth,
        EventLogFilter::Division,
        EventLogFilter::Death,
        EventLogFilter::Mutation,
        EventLogFilter::HorizontalTransfer,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            EventLogFilter::All => "timeline.events.filter.all",
            EventLogFilter::Birth => "timeline.events.filter.birth",
            EventLogFilter::Division => "timeline.events.filter.division",
            EventLogFilter::Death => "timeline.events.filter.death",
            EventLogFilter::Mutation => "timeline.events.filter.mutation",
            EventLogFilter::HorizontalTransfer => "timeline.events.filter.hgt",
        }
    }

    pub fn matches(self, kind: SimV2LineageEventKind) -> bool {
        match self {
            EventLogFilter::All => true,
            EventLogFilter::Birth => kind == SimV2LineageEventKind::Birth,
            EventLogFilter::Division => kind == SimV2LineageEventKind::Division,
            EventLogFilter::Death => kind == SimV2LineageEventKind::Death,
            EventLogFilter::Mutation => kind == SimV2LineageEventKind::Mutation,
            EventLogFilter::HorizontalTransfer => kind == SimV2LineageEventKind::HorizontalTransfer,
        }
    }

    pub const fn next(self) -> Self {
        let index = match self {
            EventLogFilter::All => 0,
            EventLogFilter::Birth => 1,
            EventLogFilter::Division => 2,
            EventLogFilter::Death => 3,
            EventLogFilter::Mutation => 4,
            EventLogFilter::HorizontalTransfer => 5,
        };
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        let index = match self {
            EventLogFilter::All => 0,
            EventLogFilter::Birth => 1,
            EventLogFilter::Division => 2,
            EventLogFilter::Death => 3,
            EventLogFilter::Mutation => 4,
            EventLogFilter::HorizontalTransfer => 5,
        };
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub fn lineage_event_kind_label(lang: Language, kind: SimV2LineageEventKind) -> String {
    let key = match kind {
        SimV2LineageEventKind::Birth => "timeline.events.kind.birth",
        SimV2LineageEventKind::Division => "timeline.events.kind.division",
        SimV2LineageEventKind::Death => "timeline.events.kind.death",
        SimV2LineageEventKind::Mutation => "timeline.events.kind.mutation",
        SimV2LineageEventKind::HorizontalTransfer => "timeline.events.kind.hgt",
    };
    tr(lang, key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventLogEntryView {
    pub world_epoch: u64,
    pub branch_id_hex: String,
    pub tick: u64,
    pub sequence: u64,
    pub kind: SimV2LineageEventKind,
    pub kind_label: String,
    pub glyph: &'static str,
    pub detail: String,
}

impl EventLogEntryView {
    /// Stable event identity required by VIT-69: world_epoch, branch_id, tick
    /// and sequence from the real `LineageEventV1` + snapshot envelope.
    pub fn identity_line(&self) -> String {
        format!(
            "world_epoch={} · branch_id={} · tick={} · seq={}",
            self.world_epoch, self.branch_id_hex, self.tick, self.sequence
        )
    }
}

pub(super) fn genome_short(genome: &vitagene_protocol::sim::GenomeRefV1) -> String {
    format!(
        "isa{}:{}…",
        genome.isa_version,
        short_hex(&genome.digest.to_hex(), 12)
    )
}

pub(super) fn lineage_event_detail(payload: &LineageEventPayloadV1, lang: Language) -> String {
    match payload {
        LineageEventPayloadV1::Birth {
            lineage_id,
            cell_id,
            parent_lineage_id,
            genome,
        } => format!(
            "lineage_id={lineage_id} · cell_id={cell_id} · parent_lineage_id={} · genome={}",
            opt_u64(*parent_lineage_id, lang),
            genome_short(genome)
        ),
        LineageEventPayloadV1::Division {
            parent_cell_id,
            child_cell_id,
            parent_lineage_id,
            child_lineage_id,
            genome,
        } => format!(
            "parent_cell_id={parent_cell_id} · child_cell_id={child_cell_id} · parent_lineage_id={parent_lineage_id} · child_lineage_id={child_lineage_id} · genome={}",
            genome_short(genome)
        ),
        LineageEventPayloadV1::Death {
            lineage_id,
            cell_id,
        } => format!("lineage_id={lineage_id} · cell_id={cell_id}"),
        LineageEventPayloadV1::Mutation {
            lineage_id,
            cell_id,
            from_genome,
            to_genome,
        } => format!(
            "lineage_id={lineage_id} · cell_id={cell_id} · from={} · to={}",
            genome_short(from_genome),
            genome_short(to_genome)
        ),
        LineageEventPayloadV1::HorizontalTransfer {
            donor_lineage_id,
            recipient_lineage_id,
            recipient_cell_id,
            genome,
        } => format!(
            "donor_lineage_id={donor_lineage_id} · recipient_lineage_id={recipient_lineage_id} · recipient_cell_id={recipient_cell_id} · genome={}",
            genome_short(genome)
        ),
    }
}

/// Builds filtered Event Log rows from real typed lineage events bound to the
/// snapshot identity (`world_epoch`, `branch_id`).
pub fn build_event_log_entries(
    snapshot: &SnapshotRefV1,
    events: &[vitagene_protocol::sim_v2_queries::LineageEventV1],
    lang: Language,
    filter: EventLogFilter,
) -> Vec<EventLogEntryView> {
    let branch_id_hex = snapshot.branch_id.to_hex();
    events
        .iter()
        .filter_map(|event| {
            let kind = event.payload.kind();
            if !filter.matches(kind) {
                return None;
            }
            let glyph = match kind {
                SimV2LineageEventKind::Birth => "✚",
                SimV2LineageEventKind::Division => "⑂",
                SimV2LineageEventKind::Death => "✖",
                SimV2LineageEventKind::Mutation => "✱",
                SimV2LineageEventKind::HorizontalTransfer => "⇄",
            };
            Some(EventLogEntryView {
                world_epoch: snapshot.world_epoch,
                branch_id_hex: branch_id_hex.clone(),
                tick: event.tick,
                sequence: event.sequence,
                kind,
                kind_label: lineage_event_kind_label(lang, kind),
                glyph,
                detail: lineage_event_detail(&event.payload, lang),
            })
        })
        .collect()
}

/// Explicit Event Log gap notices (no full journal, session-scoped capture).
pub fn event_log_gap_notices(lang: Language) -> Vec<String> {
    vec![
        tr(lang, "timeline.events.gap.no_journal"),
        tr(lang, "timeline.events.gap.session_capture"),
        tr(lang, "timeline.events.gap.lineage_incomplete"),
    ]
}

// ---------------------------------------------------------------------------
// Replay / checkpoint compatibility metadata
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayAvailability {
    /// Replay is never available through v1/v2.1 (no replay command/journal
    /// segment API); the field exists so the UI can show it honestly.
    pub available: bool,
    pub reason: String,
    pub compatibility_lines: Vec<String>,
}

/// Replay stays `Unavailable` (no replay query/command/journal API in
/// v1/v2.1); this function only compares the metadata fields that exist on
/// `CheckpointSummaryV1` and `WorldMetadataViewV1` to show a compatibility
/// preview, never claiming replay support.
pub fn replay_availability(
    checkpoint: Option<&CheckpointSummaryV1>,
    world: Option<&WorldMetadataViewV1>,
    lang: Language,
) -> ReplayAvailability {
    let mut compatibility_lines = Vec::new();
    match (checkpoint, world) {
        (Some(checkpoint), Some(world)) => {
            let ruleset_match = checkpoint.ruleset_hash == world.ruleset_hash;
            compatibility_lines.push(format!(
                "{}: {} ({} / {}, checkpoint={}…, world={}…)",
                tr(lang, "timeline.replay.compat.ruleset_hash"),
                if ruleset_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                tr(lang, "timeline.replay.compat.metadata_only"),
                "ruleset_hash",
                short_hex(&checkpoint.ruleset_hash.to_hex(), 12),
                short_hex(&world.ruleset_hash.to_hex(), 12),
            ));
            let isa_match = checkpoint.isa_version == world.isa_version;
            compatibility_lines.push(format!(
                "{}: {} (checkpoint={}, world={})",
                tr(lang, "timeline.replay.compat.isa_version"),
                if isa_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                checkpoint.isa_version,
                world.isa_version,
            ));
            let profile_match = checkpoint.determinism_profile == world.determinism_profile;
            compatibility_lines.push(format!(
                "{}: {} (checkpoint={}, world={})",
                tr(lang, "timeline.replay.compat.determinism_profile"),
                if profile_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                sanitize_display(&checkpoint.determinism_profile),
                sanitize_display(&world.determinism_profile),
            ));
            compatibility_lines.push(format!(
                "snapshot_schema_version={} · isa_version={} · engine_build_id={}",
                checkpoint.snapshot_schema_version,
                checkpoint.isa_version,
                sanitize_display(&checkpoint.engine_build_id),
            ));
            compatibility_lines.push(format!(
                "ruleset_version={} · scenario_id={}",
                world.ruleset_version,
                sanitize_display(&world.scenario_id)
            ));
        }
        _ => compatibility_lines.push(tr(lang, "timeline.replay.compat.unavailable")),
    }
    compatibility_lines.push(tr(lang, "timeline.replay.compat.journal_unavailable"));
    ReplayAvailability {
        available: false,
        reason: tr(lang, "timeline.replay.unavailable_detail"),
        compatibility_lines,
    }
}

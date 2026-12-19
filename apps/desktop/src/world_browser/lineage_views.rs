#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Lineage DAG layout, node details, species heuristic, extinct archive
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineageEdgeKind {
    Vertical,
    Hgt,
}

impl LineageEdgeKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "wb.lineage.edge.vertical",
            LineageEdgeKind::Hgt => "wb.lineage.edge.hgt",
        }
    }

    /// Non-color structural distinction: solid vs dashed glyph and style name.
    pub const fn style(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "solid",
            LineageEdgeKind::Hgt => "dashed",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            LineageEdgeKind::Vertical => "──▶",
            LineageEdgeKind::Hgt => "┄┄▶",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEdgeView {
    pub kind: LineageEdgeKind,
    pub from_lineage_id: u64,
    pub to_lineage_id: u64,
    pub from_in_page: bool,
    pub to_in_page: bool,
    pub tick: Option<u64>,
    pub sequence: Option<u64>,
    pub cell_id: Option<u64>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeView {
    pub lineage_id: u64,
    pub depth: u32,
    pub column: usize,
    pub row: usize,
    pub birth_tick: u64,
    pub mutation_count: u32,
    pub parent_lineage_id: Option<u64>,
    pub parent_note: String,
    pub genome_digest: String,
    pub genome_short: String,
    pub hgt_donor_lineage_ids: Vec<u64>,
    pub is_selected: bool,
    pub marker: &'static str,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageColumnView {
    pub depth: u32,
    pub node_ids: Vec<u64>,
    pub header: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageLayout {
    pub nodes: Vec<LineageNodeView>,
    pub columns: Vec<LineageColumnView>,
    pub edges: Vec<LineageEdgeView>,
    pub vertical_edge_count: usize,
    pub hgt_edge_count: usize,
    pub layout_note: String,
}

pub fn lineage_cells_for_node(node_id: u64, events: &[LineageEventV1]) -> Vec<u64> {
    let mut cells = BTreeSet::new();
    for event in events {
        match &event.payload {
            LineageEventPayloadV1::Birth {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::Division {
                parent_lineage_id,
                child_lineage_id,
                parent_cell_id,
                child_cell_id,
                ..
            } => {
                if *parent_lineage_id == node_id {
                    cells.insert(*parent_cell_id);
                }
                if *child_lineage_id == node_id {
                    cells.insert(*child_cell_id);
                }
            }
            LineageEventPayloadV1::Death {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::Mutation {
                lineage_id,
                cell_id,
                ..
            } if *lineage_id == node_id => {
                cells.insert(*cell_id);
            }
            LineageEventPayloadV1::HorizontalTransfer {
                recipient_lineage_id,
                recipient_cell_id,
                ..
            } if *recipient_lineage_id == node_id => {
                cells.insert(*recipient_cell_id);
            }
            _ => {}
        }
    }
    cells.into_iter().collect()
}

pub(super) fn genome_ref_for_node(
    node: &LineageNodeV1,
    events: &[LineageEventV1],
) -> Option<GenomeRefV1> {
    let digest_hex = node.genome_digest.to_hex();
    let mut fallback: Option<GenomeRefV1> = None;
    for event in events {
        let candidate = match &event.payload {
            LineageEventPayloadV1::Birth {
                lineage_id, genome, ..
            } if *lineage_id == node.lineage_id => Some(genome),
            LineageEventPayloadV1::Division {
                child_lineage_id,
                genome,
                ..
            } if *child_lineage_id == node.lineage_id => Some(genome),
            LineageEventPayloadV1::Mutation {
                lineage_id,
                to_genome,
                ..
            } if *lineage_id == node.lineage_id => Some(to_genome),
            LineageEventPayloadV1::HorizontalTransfer {
                recipient_lineage_id,
                genome,
                ..
            } if *recipient_lineage_id == node.lineage_id => Some(genome),
            _ => None,
        };
        if let Some(genome) = candidate {
            if genome.digest.to_hex() == digest_hex {
                return Some(genome.clone());
            }
            if fallback.is_none() {
                fallback = Some(genome.clone());
            }
        }
    }
    fallback
}

/// Builds the deterministic typed lineage DAG layout. Columns are vertical
/// birth depth from `LineageNodeV1.birth_depth`; HGT edges are separate dashed
/// edges and never create or shift a depth column.
pub fn build_lineage_layout(
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    selected_node: Option<u64>,
    lang: Language,
) -> LineageLayout {
    let node_ids: BTreeSet<u64> = nodes.iter().map(|node| node.lineage_id).collect();
    let hgt_donors: BTreeMap<u64, Vec<u64>> = {
        let mut map: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        for event in events {
            if let LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                ..
            } = &event.payload
            {
                map.entry(*recipient_lineage_id)
                    .or_default()
                    .insert(*donor_lineage_id);
            }
        }
        map.into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect()
    };

    let mut ordered: Vec<&LineageNodeV1> = nodes.iter().collect();
    ordered.sort_by_key(|node| (node.birth_depth, node.birth_tick, node.lineage_id));
    let mut columns: Vec<(u32, Vec<u64>)> = Vec::new();
    for node in &ordered {
        match columns.last_mut() {
            Some((depth, ids)) if *depth == node.birth_depth => ids.push(node.lineage_id),
            _ => columns.push((node.birth_depth, vec![node.lineage_id])),
        }
    }
    let mut node_views = Vec::with_capacity(ordered.len());
    for (column_index, (depth, ids)) in columns.iter().enumerate() {
        for (row, id) in ids.iter().enumerate() {
            let node = ordered
                .iter()
                .find(|node| node.lineage_id == *id)
                .expect("column node exists");
            let parent_note = match node.parent_lineage_id {
                Some(parent) if node_ids.contains(&parent) => {
                    tf(lang, "wb.lineage.parent_vertical", &[&parent.to_string()])
                }
                Some(parent) => tf(lang, "wb.lineage.parent_outside", &[&parent.to_string()]),
                None => tr(lang, "wb.lineage.parent_unknown"),
            };
            let selected = selected_node == Some(node.lineage_id);
            let marker = if selected { "▸" } else { "●" };
            let digest = node.genome_digest.to_hex();
            let short = digest_short(&digest);
            let label = tf(
                lang,
                "wb.lineage.node_line",
                &[
                    marker,
                    &node.lineage_id.to_string(),
                    &node.birth_depth.to_string(),
                    &node.birth_tick.to_string(),
                    &short,
                    &node.mutation_count.to_string(),
                    &parent_note,
                ],
            );
            node_views.push(LineageNodeView {
                lineage_id: node.lineage_id,
                depth: *depth,
                column: column_index,
                row,
                birth_tick: node.birth_tick,
                mutation_count: node.mutation_count,
                parent_lineage_id: node.parent_lineage_id,
                parent_note,
                genome_digest: digest,
                genome_short: short,
                hgt_donor_lineage_ids: hgt_donors
                    .get(&node.lineage_id)
                    .cloned()
                    .unwrap_or_default(),
                is_selected: selected,
                marker,
                label,
            });
        }
    }
    let column_views: Vec<LineageColumnView> = columns
        .iter()
        .map(|(depth, ids)| LineageColumnView {
            depth: *depth,
            node_ids: ids.clone(),
            header: format!(
                "{} depth={} ({})",
                tr(lang, "wb.lineage.column_header"),
                depth,
                tf(lang, "wb.lineage.node_count", &[&ids.len().to_string()])
            ),
        })
        .collect();

    let mut edges = Vec::new();
    let mut sorted_nodes: Vec<&LineageNodeV1> = nodes.iter().collect();
    sorted_nodes.sort_by_key(|node| node.lineage_id);
    for node in &sorted_nodes {
        if let Some(parent) = node.parent_lineage_id {
            edges.push(LineageEdgeView {
                kind: LineageEdgeKind::Vertical,
                from_lineage_id: parent,
                to_lineage_id: node.lineage_id,
                from_in_page: node_ids.contains(&parent),
                to_in_page: true,
                tick: None,
                sequence: None,
                cell_id: None,
                label: tf(
                    lang,
                    "wb.lineage.vertical_edge_line",
                    &[
                        &tr(lang, LineageEdgeKind::Vertical.label_key()),
                        &parent.to_string(),
                        &node.lineage_id.to_string(),
                        &tr(
                            lang,
                            if node_ids.contains(&parent) {
                                "wb.lineage.edge_in_page"
                            } else {
                                "wb.lineage.edge_outside"
                            },
                        ),
                    ],
                ),
            });
        }
    }
    let mut hgt_raw: Vec<(u64, u64, u64, u64, u64)> = Vec::new();
    for event in events {
        if let LineageEventPayloadV1::HorizontalTransfer {
            donor_lineage_id,
            recipient_lineage_id,
            recipient_cell_id,
            ..
        } = &event.payload
        {
            hgt_raw.push((
                *donor_lineage_id,
                *recipient_lineage_id,
                event.tick,
                event.sequence,
                *recipient_cell_id,
            ));
        }
    }
    hgt_raw.sort();
    for (donor, recipient, tick, sequence, cell_id) in hgt_raw {
        edges.push(LineageEdgeView {
            kind: LineageEdgeKind::Hgt,
            from_lineage_id: donor,
            to_lineage_id: recipient,
            from_in_page: node_ids.contains(&donor),
            to_in_page: node_ids.contains(&recipient),
            tick: Some(tick),
            sequence: Some(sequence),
            cell_id: Some(cell_id),
            label: tf(
                lang,
                "wb.lineage.hgt_edge_line",
                &[
                    &tr(lang, LineageEdgeKind::Hgt.label_key()),
                    &donor.to_string(),
                    &recipient.to_string(),
                    &tick.to_string(),
                    &sequence.to_string(),
                    &tr(
                        lang,
                        if node_ids.contains(&donor) && node_ids.contains(&recipient) {
                            "wb.lineage.edge_in_page"
                        } else {
                            "wb.lineage.edge_outside"
                        },
                    ),
                ],
            ),
        });
    }
    let vertical_edge_count = edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Vertical)
        .count();
    let hgt_edge_count = edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Hgt)
        .count();
    LineageLayout {
        nodes: node_views,
        columns: column_views,
        edges,
        vertical_edge_count,
        hgt_edge_count,
        layout_note: tr(lang, "wb.lineage.layout_note"),
    }
}

pub fn lineage_gap_notices(has_more: bool, stale_snapshot: bool, lang: Language) -> Vec<String> {
    let mut notices = vec![
        tr(lang, "wb.lineage.gap.prehost"),
        tr(lang, "wb.lineage.gap.session_events"),
    ];
    if has_more {
        notices.push(tr(lang, "wb.lineage.gap.next_page"));
    }
    if stale_snapshot {
        notices.push(tr(lang, "wb.lineage.gap.stale_snapshot"));
    }
    notices
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeDetailView {
    pub has_selection: bool,
    pub title: String,
    pub lines: Vec<DetailLine>,
    pub genome_ref_line: String,
    pub provenance_lines: Vec<String>,
    pub organism_lines: Vec<String>,
    pub gaps: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn build_lineage_node_detail_view(
    selected_node: Option<u64>,
    nodes: &[LineageNodeV1],
    events: &[LineageEventV1],
    organism: Option<&OrganismViewV1>,
    organism_anchor: Option<(u64, u64)>,
    organism_state: WbLoadState,
    organism_error: Option<&V2BridgeError>,
    lang: Language,
) -> LineageNodeDetailView {
    let Some(selected) = selected_node else {
        return LineageNodeDetailView {
            has_selection: false,
            title: tr(lang, "wb.lineage.no_selection"),
            lines: Vec::new(),
            genome_ref_line: unavailable(lang),
            provenance_lines: Vec::new(),
            organism_lines: Vec::new(),
            gaps: vec![
                tr(lang, "wb.lineage.mutation_kind_unavailable"),
                tr(lang, "wb.lineage.fate_unavailable"),
            ],
        };
    };
    let Some(node) = nodes.iter().find(|node| node.lineage_id == selected) else {
        return LineageNodeDetailView {
            has_selection: false,
            title: tr(lang, "wb.lineage.no_selection"),
            lines: Vec::new(),
            genome_ref_line: unavailable(lang),
            provenance_lines: Vec::new(),
            organism_lines: Vec::new(),
            gaps: vec![
                tr(lang, "wb.lineage.mutation_kind_unavailable"),
                tr(lang, "wb.lineage.fate_unavailable"),
            ],
        };
    };
    let genome = genome_ref_for_node(node, events);
    let genome_ref_line = match &genome {
        Some(genome) => format!(
            "GenomeRefV1 isa_version={} · digest={}",
            genome.isa_version,
            genome.digest.to_hex()
        ),
        None => tf(
            lang,
            "wb.lineage.genome_ref_unavailable",
            &[&node.genome_digest.to_hex()],
        ),
    };
    let parent_line = match node.parent_lineage_id {
        Some(parent) => tf(lang, "wb.lineage.parent_primary", &[&parent.to_string()]),
        None => tr(lang, "wb.lineage.parent_unknown"),
    };
    let cells = lineage_cells_for_node(node.lineage_id, events);
    let cells_line = if cells.is_empty() {
        tr(lang, "wb.lineage.no_cells")
    } else {
        cells
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let hgt_donors: BTreeSet<u64> = events
        .iter()
        .filter_map(|event| match &event.payload {
            LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                ..
            } if *recipient_lineage_id == node.lineage_id => Some(*donor_lineage_id),
            _ => None,
        })
        .collect();
    let hgt_line = if hgt_donors.is_empty() {
        tr(lang, "wb.lineage.no_hgt_donors")
    } else {
        hgt_donors
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let line = |label_key: &str, value: String| DetailLine {
        label: tr(lang, label_key),
        value,
    };
    let lines = vec![
        line("wb.lineage.lineage_id", node.lineage_id.to_string()),
        line("wb.lineage.birth_tick", node.birth_tick.to_string()),
        line("wb.lineage.birth_depth", node.birth_depth.to_string()),
        line("wb.lineage.mutations", node.mutation_count.to_string()),
        line("wb.lineage.genome_digest", node.genome_digest.to_hex()),
        line("wb.lineage.parent", parent_line),
        line("wb.lineage.cells", cells_line),
    ];
    let provenance_lines = vec![
        format!("{}: {}", tr(lang, "wb.lineage.hgt_donors"), hgt_line),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.mutation_kind"),
            tr(lang, "wb.lineage.mutation_kind_unavailable")
        ),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.secondary_parents"),
            tr(lang, "wb.lineage.secondary_parents_unavailable")
        ),
        format!(
            "{}: {}",
            tr(lang, "wb.lineage.fate"),
            tr(lang, "wb.lineage.fate_unavailable")
        ),
    ];
    let anchor_cell = cells.first().copied();
    let organism_lines = match (anchor_cell, organism_state) {
        (None, _) => vec![format!(
            "{}: {}",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_no_cell")
        )],
        (Some(cell_id), WbLoadState::Loaded) => {
            if let Some(view) = organism {
                if organism_anchor.is_none_or(|(_, anchor)| anchor == cell_id) {
                    vec![
                        format!(
                            "{}: GetOrganism (0x4003) · anchor_cell_id={cell_id}",
                            tr(lang, "wb.lineage.organism")
                        ),
                        format!(
                            "{}: {}",
                            tr(lang, "wb.lineage.organism_id"),
                            view.organism_id
                        ),
                        format!(
                            "{}: {} ({} {})",
                            tr(lang, "wb.lineage.organism_count"),
                            view.component_cell_count,
                            tr(lang, "wb.lineage.organism_cells_returned"),
                            view.cell_ids.len()
                        ),
                    ]
                } else {
                    vec![format!(
                        "{}: {}",
                        tr(lang, "wb.lineage.organism"),
                        tr(lang, "wb.lineage.organism_loading")
                    )]
                }
            } else {
                vec![format!(
                    "{}: {}",
                    tr(lang, "wb.lineage.organism"),
                    tr(lang, "wb.lineage.organism_unavailable")
                )]
            }
        }
        (Some(cell_id), WbLoadState::Loading | WbLoadState::Idle) => vec![format!(
            "{}: {} (anchor_cell_id={cell_id})",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_loading")
        )],
        (Some(_), WbLoadState::Unavailable) => {
            let detail = organism_error
                .map(|error| sanitize_display(error.detail()))
                .unwrap_or_else(|| unavailable(lang));
            vec![format!(
                "{}: {} · {detail}",
                tr(lang, "wb.lineage.organism"),
                tr(lang, "wb.lineage.organism_unavailable")
            )]
        }
        (Some(_), WbLoadState::Error) => {
            let detail = organism_error
                .map(|error| {
                    format!(
                        "{} · {}",
                        error.code_name(),
                        sanitize_display(error.detail())
                    )
                })
                .unwrap_or_else(|| unavailable(lang));
            vec![format!(
                "{}: ⚠ {} · {detail}",
                tr(lang, "wb.lineage.organism"),
                tr(lang, "wb.lineage.organism_error")
            )]
        }
        (Some(_), WbLoadState::Empty) => vec![format!(
            "{}: {}",
            tr(lang, "wb.lineage.organism"),
            tr(lang, "wb.lineage.organism_unavailable")
        )],
    };
    LineageNodeDetailView {
        has_selection: true,
        title: format!(
            "{} #{}",
            tr(lang, "wb.lineage.details_title"),
            node.lineage_id
        ),
        lines,
        genome_ref_line,
        provenance_lines,
        organism_lines,
        gaps: vec![
            tr(lang, "wb.lineage.mutation_kind_unavailable"),
            tr(lang, "wb.lineage.secondary_parents_unavailable"),
            tr(lang, "wb.lineage.fate_unavailable"),
        ],
    }
}

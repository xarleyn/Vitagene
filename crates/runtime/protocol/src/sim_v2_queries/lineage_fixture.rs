//! Shared typed test fixture for the cell lineage explorer (VIT-253).
//!
//! Compiled only with the `lineage-fixtures` feature in tests. It is never
//! used by the desktop application, host or production code paths.
use super::*;

const Q: i64 = 65_536;

fn q(value: i64) -> i32 {
    (value * Q) as i32
}

fn digest(tag: u8) -> Digest {
    Digest::from_bytes([tag; 32])
}

fn genome(tag: u8) -> GenomeRefV1 {
    GenomeRefV1::new(1, digest(tag))
}

fn snapshot() -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 0,
        branch_id: BranchId::from_bytes(*b"main-branch-0001"),
        tick: 18_240,
        revision: 18_240,
        snapshot_token: None,
    }
}

/// Canonical genome references used by the shared example.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedLineageGenomesV1 {
    /// Founder genome: `DIVIDE` promoter `ENERGY >= 48`.
    pub founder: GenomeRefV1,
    /// Mutation of the founder changing the division threshold to 56.
    pub threshold_56: GenomeRefV1,
    /// Mutation of the founder changing the division threshold to 32.
    pub threshold_32: GenomeRefV1,
    /// Genome replacement observed in a living cell (no new birth).
    pub signal_added: GenomeRefV1,
    /// Genome of the extinct branch (a lost repair gene).
    pub extinct: GenomeRefV1,
    /// Recipient genome after horizontal transfer from another cell.
    pub transfer: GenomeRefV1,
    /// Crossover child genome with two genetic sources.
    pub crossover: GenomeRefV1,
}

/// One row of the expected promoter truth table for the threshold pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedLineagePromoterCaseV1 {
    pub energy_q16_16: i32,
    pub outcome_56: LineagePromoterOutcomeV1,
    pub outcome_32: LineagePromoterOutcomeV1,
}

/// Shared typed example consumed by scheduler and desktop tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedLineageFixtureV1 {
    pub snapshot: SnapshotRefV1,
    pub genomes: SharedLineageGenomesV1,
    pub expected_focus_cell_id: u64,
    pub expected_parent_cell_id: u64,
    pub expected_focus_birth_tick: u64,
    pub expected_focus_genome: GenomeRefV1,
    pub expected_parent_genome_at_division: GenomeRefV1,
    pub expected_threshold_48_q16_16: i32,
    pub expected_threshold_56_q16_16: i32,
    pub expected_threshold_32_q16_16: i32,
    pub expected_energy_41_q16_16: i32,
    pub map_query: GetLineageMapQueryV1,
    pub map: LineageMapViewV1,
    pub journal_query: GetLineageJournalQueryV1,
    pub journal: LineageJournalViewV1,
    pub compare_thresholds_query: CompareLineageGenomesQueryV1,
    pub compare_thresholds: LineageGenomeComparisonViewV1,
    pub compare_parent_child_query: CompareLineageGenomesQueryV1,
    pub compare_parent_child: LineageGenomeComparisonViewV1,
    pub compare_identical_query: CompareLineageGenomesQueryV1,
    pub compare_identical: LineageGenomeComparisonViewV1,
    pub promoter_query: EvaluateLineagePromotersQueryV1,
    pub promoter_evaluation: LineagePromoterEvaluationViewV1,
    pub promoter_truth_table: Vec<SharedLineagePromoterCaseV1>,
    pub archive_gap_query: GetLineageMapQueryV1,
    pub archive_gap_map: LineageMapViewV1,
    pub crossover_query: GetLineageMapQueryV1,
    pub crossover_map: LineageMapViewV1,
    pub independent_founder_query: GetLineageMapQueryV1,
    pub independent_founder_map: LineageMapViewV1,
    pub relationship_siblings_query: GetLineageRelationshipQueryV1,
    pub relationship_siblings: LineageRelationshipViewV1,
    pub relationship_cousins_query: GetLineageRelationshipQueryV1,
    pub relationship_cousins: LineageRelationshipViewV1,
    pub relationship_unknown_query: GetLineageRelationshipQueryV1,
    pub relationship_unknown: LineageRelationshipViewV1,
    pub relationship_independent_query: GetLineageRelationshipQueryV1,
    pub relationship_independent: LineageRelationshipViewV1,
    pub relationship_same_query: GetLineageRelationshipQueryV1,
    pub relationship_same: LineageRelationshipViewV1,
}

fn unconditional_promoter() -> LineagePromoterV1 {
    LineagePromoterV1 {
        logic: LineagePromoterLogicV1::All,
        conditions: Vec::new(),
    }
}

fn promoter(logic: LineagePromoterLogicV1, threshold_q16_16: i32) -> LineagePromoterV1 {
    LineagePromoterV1 {
        logic,
        conditions: vec![LineagePromoterConditionV1 {
            source_kind: LineageConditionSourceKindV1::Channel,
            source_index: 1,
            op: LineageCompareOpV1::Ge,
            threshold_q16_16,
        }],
    }
}

fn promoter_change(gene_index: u16, name: &str, before: i32, after: i32) -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::PromoterChanged,
        gene_index: Some(gene_index),
        gene_name: Some(name.to_owned()),
        genes_added: 0,
        genes_removed: 0,
        genes_modified: 1,
        promoter_changes: 1,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: Some(before),
        energy_threshold_after_q16_16: Some(after),
        unavailable: false,
    }
}

fn identical_change() -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::Identical,
        gene_index: None,
        gene_name: None,
        genes_added: 0,
        genes_removed: 0,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable: false,
    }
}

fn gene_removed_change(name: &str) -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::GeneRemoved,
        gene_index: Some(1),
        gene_name: Some(name.to_owned()),
        genes_added: 0,
        genes_removed: 1,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable: false,
    }
}

fn gene_added_change(name: &str) -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::GeneAdded,
        gene_index: Some(3),
        gene_name: Some(name.to_owned()),
        genes_added: 1,
        genes_removed: 0,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable: false,
    }
}

fn transfer_change() -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind: LineageProgramChangeKindV1::Multiple,
        gene_index: Some(3),
        gene_name: Some("SIGNAL".to_owned()),
        genes_added: 1,
        genes_removed: 0,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn node(
    cell_id: u64,
    status: LineageLifeStatusV1,
    genome: GenomeRefV1,
    birth_genome: GenomeRefV1,
    birth_tick: u64,
    death_tick: Option<u64>,
    depth: u32,
    parent: Option<u64>,
    origin: LineageOriginKindV1,
    branch_id: u64,
    lane: u32,
    children: u64,
    living_children: u64,
) -> LineageMapNodeV1 {
    LineageMapNodeV1 {
        cell_id,
        status,
        details_available: true,
        genome: Some(genome),
        birth_genome: Some(birth_genome),
        birth_tick: Some(birth_tick),
        death_tick,
        birth_depth: Some(depth),
        parent_cell_id: parent,
        origin,
        origin_confirmed: origin != LineageOriginKindV1::Unknown,
        lineage_id: Some(cell_id),
        branch_id: Some(branch_id),
        branch_lane: lane,
        children: LineageCountV1::exact(children),
        living_children: LineageCountV1::exact(living_children),
        latest_change: None,
        gaps: Vec::new(),
    }
}

fn focus_map_nodes(g: &SharedLineageGenomesV1) -> Vec<LineageMapNodeV1> {
    let n1 = node(
        1,
        LineageLifeStatusV1::Dead,
        g.founder.clone(),
        g.founder.clone(),
        0,
        Some(9000),
        0,
        None,
        LineageOriginKindV1::Founder,
        1,
        0,
        2,
        1,
    );
    let mut n2 = node(
        2,
        LineageLifeStatusV1::Alive,
        g.signal_added.clone(),
        g.founder.clone(),
        100,
        None,
        1,
        Some(1),
        LineageOriginKindV1::Division,
        1,
        0,
        3,
        3,
    );
    n2.latest_change = Some(gene_added_change("SIGNAL"));
    let n3 = node(
        3,
        LineageLifeStatusV1::Alive,
        g.threshold_56.clone(),
        g.threshold_56.clone(),
        200,
        None,
        2,
        Some(2),
        LineageOriginKindV1::Division,
        3,
        1,
        1,
        1,
    );
    let mut n4 = node(
        4,
        LineageLifeStatusV1::Alive,
        g.threshold_32.clone(),
        g.threshold_32.clone(),
        240,
        None,
        2,
        Some(2),
        LineageOriginKindV1::Division,
        4,
        2,
        1,
        1,
    );
    n4.latest_change = Some(promoter_change(2, "DIVIDE", q(48), q(32)));
    let n5 = node(
        5,
        LineageLifeStatusV1::Alive,
        g.threshold_32.clone(),
        g.threshold_32.clone(),
        6000,
        None,
        3,
        Some(4),
        LineageOriginKindV1::Division,
        4,
        2,
        0,
        0,
    );
    let n6 = node(
        6,
        LineageLifeStatusV1::Alive,
        g.threshold_56.clone(),
        g.threshold_56.clone(),
        350,
        None,
        3,
        Some(2),
        LineageOriginKindV1::Division,
        6,
        3,
        0,
        0,
    );
    let mut n7 = node(
        7,
        LineageLifeStatusV1::Dead,
        g.extinct.clone(),
        g.extinct.clone(),
        120,
        Some(500),
        2,
        Some(1),
        LineageOriginKindV1::Division,
        7,
        4,
        0,
        0,
    );
    n7.latest_change = Some(gene_removed_change("REPAIR"));
    let mut n8 = node(
        8,
        LineageLifeStatusV1::Alive,
        g.transfer.clone(),
        g.threshold_56.clone(),
        250,
        None,
        3,
        Some(3),
        LineageOriginKindV1::Division,
        3,
        1,
        0,
        0,
    );
    n8.latest_change = Some(transfer_change());
    let mut nodes = vec![n1, n2, n3, n4, n5, n6, n7, n8];
    nodes.sort_by_key(|n| n.cell_id);
    nodes
}

fn relation(
    relation_id: u64,
    kind: LineageRelationKindV1,
    from_cell_id: u64,
    from_genome: GenomeRefV1,
    to_cell_id: u64,
    genome: GenomeRefV1,
    tick: u64,
) -> LineageRelationV1 {
    LineageRelationV1 {
        relation_id,
        kind,
        from_cell_id: Some(from_cell_id),
        from_genome: Some(from_genome),
        from_lineage_id: Some(from_cell_id),
        to_cell_id,
        genome: Some(genome),
        tick: Some(tick),
        confirmed: true,
        gaps: Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn journal_event(
    event_id: u64,
    tick: u64,
    sequence: u32,
    kind: LineageEventKindV1,
    cell_id: u64,
    related_cell_id: Option<u64>,
    genome_before: Option<GenomeRefV1>,
    genome_after: Option<GenomeRefV1>,
    change: Option<LineageProgramChangeV1>,
    branch_id: Option<u64>,
    lane: u32,
) -> LineageJournalEventV1 {
    LineageJournalEventV1 {
        event_id,
        tick,
        sequence,
        kind,
        cell_id,
        related_cell_id,
        donor_genome: None,
        genome_before,
        genome_after,
        change,
        branch_id,
        lane,
        gaps: Vec::new(),
    }
}

fn energy_series(
    cell_id: u64,
    samples: Vec<(u64, i32, Option<i32>, u32)>,
    divisions: Vec<LineageEnergyDivisionV1>,
    observed_from: Option<u64>,
    gaps: Vec<LineageUnavailableReasonV1>,
) -> LineageEnergySeriesV1 {
    LineageEnergySeriesV1 {
        cell_id,
        samples: samples
            .into_iter()
            .map(
                |(tick, energy_q16_16, biomass_q16_16, segment)| LineageEnergySampleV1 {
                    tick,
                    energy_q16_16,
                    biomass_q16_16,
                    segment,
                },
            )
            .collect(),
        divisions,
        sampling_interval_ticks: 60,
        capacity: 256,
        evicted_samples: 0,
        observed_from_tick: observed_from,
        observed_until_tick: Some(18_240),
        gaps,
    }
}

fn completeness_complete() -> LineageCompletenessV1 {
    LineageCompletenessV1 {
        complete: true,
        reliable_from_tick: Some(0),
        notices: Vec::new(),
    }
}

fn focus_passport(g: &SharedLineageGenomesV1) -> LineagePassportV1 {
    let counters = crate::career::CareerCounters {
        offspring: 1,
        division_raw: 12_345,
        vm_raw: 4_000,
        maintenance_raw: 2_000,
        ..crate::career::CareerCounters::default()
    };
    LineagePassportV1 {
        cell_id: 4,
        status: LineageLifeStatusV1::Alive,
        origin: LineageOriginKindV1::Division,
        origin_confirmed: true,
        birth_tick: Some(240),
        observed_from: Some(0),
        death_tick: None,
        death_cause: None,
        birth_depth: Some(2),
        age_ticks: Some(18_000),
        age_lower_bound: false,
        energy_q16_16: Some(q(41)),
        biomass_q16_16: Some(q(19)),
        measured_at_tick: Some(18_240),
        genome: Some(g.threshold_32.clone()),
        birth_genome: Some(g.threshold_32.clone()),
        parent_cell_id: Some(2),
        parent_genome_at_division: Some(g.founder.clone()),
        origin_event_id: Some(5),
        direct_children: LineageCountV1::exact(1),
        living_children: LineageCountV1::exact(1),
        direct_descendants: LineageCountV1::exact(1),
        living_descendants: LineageCountV1::exact(1),
        branch_fate: LineageBranchFateV1::Alive,
        branch_fate_confirmed: true,
        counters,
        gaps: Vec::new(),
    }
}

fn journal_events(g: &SharedLineageGenomesV1) -> Vec<LineageJournalEventV1> {
    let mut transfer = journal_event(
        7,
        260,
        0,
        LineageEventKindV1::HorizontalTransfer,
        8,
        Some(4),
        Some(g.threshold_56.clone()),
        Some(g.transfer.clone()),
        Some(transfer_change()),
        Some(3),
        1,
    );
    transfer.donor_genome = Some(g.threshold_32.clone());
    let mut replacement = journal_event(
        10,
        500,
        1,
        LineageEventKindV1::ProgramReplacement,
        2,
        None,
        Some(g.founder.clone()),
        Some(g.signal_added.clone()),
        Some(gene_added_change("SIGNAL")),
        Some(1),
        0,
    );
    replacement.gaps = Vec::new();
    vec![
        journal_event(
            1,
            0,
            0,
            LineageEventKindV1::Founder,
            1,
            None,
            None,
            Some(g.founder.clone()),
            None,
            Some(1),
            0,
        ),
        journal_event(
            2,
            100,
            0,
            LineageEventKindV1::BirthUnchanged,
            2,
            Some(1),
            Some(g.founder.clone()),
            Some(g.founder.clone()),
            Some(identical_change()),
            Some(1),
            0,
        ),
        journal_event(
            3,
            120,
            0,
            LineageEventKindV1::Mutation,
            7,
            Some(1),
            Some(g.founder.clone()),
            Some(g.extinct.clone()),
            Some(gene_removed_change("REPAIR")),
            Some(7),
            4,
        ),
        journal_event(
            4,
            200,
            0,
            LineageEventKindV1::Mutation,
            3,
            Some(2),
            Some(g.founder.clone()),
            Some(g.threshold_56.clone()),
            Some(promoter_change(2, "DIVIDE", q(48), q(56))),
            Some(3),
            1,
        ),
        journal_event(
            5,
            240,
            0,
            LineageEventKindV1::Mutation,
            4,
            Some(2),
            Some(g.founder.clone()),
            Some(g.threshold_32.clone()),
            Some(promoter_change(2, "DIVIDE", q(48), q(32))),
            Some(4),
            2,
        ),
        journal_event(
            6,
            250,
            0,
            LineageEventKindV1::BirthUnchanged,
            8,
            Some(3),
            Some(g.threshold_56.clone()),
            Some(g.threshold_56.clone()),
            Some(identical_change()),
            Some(3),
            1,
        ),
        transfer,
        journal_event(
            8,
            350,
            0,
            LineageEventKindV1::Mutation,
            6,
            Some(2),
            Some(g.founder.clone()),
            Some(g.threshold_56.clone()),
            Some(promoter_change(2, "DIVIDE", q(48), q(56))),
            Some(6),
            3,
        ),
        journal_event(
            9,
            500,
            0,
            LineageEventKindV1::Death,
            7,
            None,
            Some(g.extinct.clone()),
            None,
            None,
            Some(7),
            4,
        ),
        replacement,
        journal_event(
            11,
            6000,
            0,
            LineageEventKindV1::BirthUnchanged,
            5,
            Some(4),
            Some(g.threshold_32.clone()),
            Some(g.threshold_32.clone()),
            Some(identical_change()),
            Some(4),
            2,
        ),
        journal_event(
            12,
            9000,
            0,
            LineageEventKindV1::Death,
            1,
            None,
            Some(g.founder.clone()),
            None,
            None,
            Some(1),
            0,
        ),
    ]
}

fn focus_branches() -> Vec<LineageBranchV1> {
    let mut branches = vec![
        LineageBranchV1 {
            branch_id: 1,
            lane: 0,
            root_cell_id: Some(1),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 2,
            living_cells: LineageCountV1::exact(1),
        },
        LineageBranchV1 {
            branch_id: 3,
            lane: 1,
            root_cell_id: Some(3),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 2,
            living_cells: LineageCountV1::exact(2),
        },
        LineageBranchV1 {
            branch_id: 4,
            lane: 2,
            root_cell_id: Some(4),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 2,
            living_cells: LineageCountV1::exact(2),
        },
        LineageBranchV1 {
            branch_id: 6,
            lane: 3,
            root_cell_id: Some(6),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 1,
            living_cells: LineageCountV1::exact(1),
        },
        LineageBranchV1 {
            branch_id: 7,
            lane: 4,
            root_cell_id: Some(7),
            fate: LineageBranchFateV1::Extinct,
            fate_confirmed: true,
            cells_known: 1,
            living_cells: LineageCountV1::exact(0),
        },
    ];
    branches.sort_by_key(|b| b.branch_id);
    branches
}

fn focus_family() -> LineageFamilySummaryV1 {
    LineageFamilySummaryV1 {
        known_cells: 8,
        living_cells: LineageCountV1::exact(6),
        branch_count: 5,
        extinct_branches: 1,
        complete: true,
    }
}

fn gene_row(
    index: u16,
    kind: LineageGeneDiffKindV1,
    name_left: &str,
    name_right: &str,
    instructions_left: u32,
    instructions_right: u32,
    instruction_diff_count: u32,
) -> LineageGeneComparisonV1 {
    LineageGeneComparisonV1 {
        index,
        kind,
        name_left: Some(name_left.to_owned()),
        name_right: Some(name_right.to_owned()),
        name_changed: false,
        promoter_changed: false,
        promoter_left: Some(unconditional_promoter()),
        promoter_right: Some(unconditional_promoter()),
        priority_changed: false,
        priority_left: Some(0),
        priority_right: Some(0),
        expression_cost_changed: false,
        expression_cost_left: Some(0),
        expression_cost_right: Some(0),
        instruction_count_left: Some(instructions_left),
        instruction_count_right: Some(instructions_right),
        instruction_diff_count,
    }
}

fn threshold_genes(g: &SharedLineageGenomesV1) -> Vec<LineageGeneComparisonV1> {
    let mut feed = gene_row(0, LineageGeneDiffKindV1::Modified, "FEED", "FEED", 6, 3, 3);
    feed.instruction_count_left = Some(6);
    feed.instruction_count_right = Some(3);
    let repair = gene_row(
        1,
        LineageGeneDiffKindV1::Identical,
        "REPAIR",
        "REPAIR",
        2,
        2,
        0,
    );
    let mut divide = gene_row(
        2,
        LineageGeneDiffKindV1::Modified,
        "DIVIDE",
        "DIVIDE",
        1,
        1,
        0,
    );
    divide.promoter_changed = true;
    divide.promoter_left = Some(promoter(LineagePromoterLogicV1::All, q(56)));
    divide.promoter_right = Some(promoter(LineagePromoterLogicV1::All, q(32)));
    let _ = g;
    vec![feed, repair, divide]
}

fn descriptor(g: GenomeRefV1, genes: u32, instructions: u32) -> LineageGenomeDescriptorV1 {
    LineageGenomeDescriptorV1 {
        genome: g,
        format_version: 1,
        gene_count: genes,
        instruction_count: instructions,
        constant_count: 0,
        noncoding_bytes: 0,
        founder_sized: true,
        mutator: None,
    }
}

fn threshold_summary() -> LineageGenomeChangeSummaryV1 {
    LineageGenomeChangeSummaryV1 {
        identical: false,
        gene_diffs: 2,
        instruction_diffs: 3,
        metadata_changes: 1,
        genes_modified: 2,
        instructions_replaced: 3,
        promoter_changes: 1,
        ..LineageGenomeChangeSummaryV1::default()
    }
}

fn threshold_instructions() -> Vec<LineageInstructionDiffV1> {
    let rows = [
        (0u32, 1u32, 4u32, "MOVE 1", "MOVE 4"),
        (1u32, 2u32, 5u32, "ROTATE 2", "ROTATE 5"),
        (2u32, 3u32, 6u32, "THRUST 3", "THRUST 6"),
    ];
    rows.into_iter()
        .map(
            |(pc, left_word, right_word, left_text, right_text)| LineageInstructionDiffV1 {
                gene_index: 0,
                gene_name_left: Some("FEED".to_owned()),
                gene_name_right: Some("FEED".to_owned()),
                pc,
                kind: LineageWordDiffKindV1::Replaced,
                left_word: Some(left_word),
                right_word: Some(right_word),
                left_text: Some(left_text.to_owned()),
                right_text: Some(right_text.to_owned()),
                left_line: Some(10 + pc),
                right_line: Some(10 + pc),
                left_context: vec!["GENE FEED".to_owned()],
                right_context: vec!["GENE FEED".to_owned()],
            },
        )
        .collect()
}

fn probe_eval_raw(
    energy: i32,
    outcome_56: LineagePromoterOutcomeV1,
    outcome_32: LineagePromoterOutcomeV1,
) -> LineagePromoterEvaluationViewV1 {
    let target =
        |cell_id: u64, genome: GenomeRefV1, outcome: LineagePromoterOutcomeV1, threshold: i32| {
            LineagePromoterTargetResultV1 {
                genome,
                cell_id: Some(cell_id),
                gene_index: 2,
                gene_name: Some("DIVIDE".to_owned()),
                promoter: Some(promoter(LineagePromoterLogicV1::All, threshold)),
                logic: Some(LineagePromoterLogicV1::All),
                outcome,
                unavailable_reason: None,
                conditions: vec![LineagePromoterConditionEvaluationV1 {
                    condition: LineagePromoterConditionV1 {
                        source_kind: LineageConditionSourceKindV1::Channel,
                        source_index: 1,
                        op: LineageCompareOpV1::Ge,
                        threshold_q16_16: threshold,
                    },
                    outcome: if outcome == LineagePromoterOutcomeV1::Satisfied {
                        LineageTruthV1::True
                    } else {
                        LineageTruthV1::False
                    },
                    value_q16_16: Some(energy),
                    origin: LineageInputOriginV1::PlayerOverride,
                    unavailable_reason: None,
                }],
                inputs: vec![LineagePromoterInputV1 {
                    source_kind: LineageConditionSourceKindV1::Channel,
                    source_index: 1,
                    value_q16_16: Some(energy),
                    origin: LineageInputOriginV1::PlayerOverride,
                    unavailable_reason: None,
                }],
            }
        };
    let g = genomes();
    LineagePromoterEvaluationViewV1 {
        snapshot: snapshot(),
        energy_q16_16: energy,
        targets: vec![
            target(3, g.threshold_56, outcome_56, q(56)),
            target(4, g.threshold_32, outcome_32, q(32)),
        ],
    }
}

fn relationship_query(left_cell_id: u64, right_cell_id: u64) -> GetLineageRelationshipQueryV1 {
    GetLineageRelationshipQueryV1 {
        snapshot: snapshot(),
        left_cell_id,
        right_cell_id,
    }
}

fn relationship_view(
    left_cell_id: u64,
    right_cell_id: u64,
    kind: LineageRelationshipKindV1,
    common_ancestors: Vec<LineageCommonAncestorV1>,
    complete: bool,
    completeness: LineageCompletenessV1,
) -> LineageRelationshipViewV1 {
    LineageRelationshipViewV1 {
        snapshot: snapshot(),
        left_cell_id,
        right_cell_id,
        kind,
        common_ancestors,
        complete,
        completeness,
    }
}

fn genomes() -> SharedLineageGenomesV1 {
    SharedLineageGenomesV1 {
        founder: genome(1),
        threshold_56: genome(2),
        threshold_32: genome(3),
        signal_added: genome(4),
        extinct: genome(5),
        transfer: genome(6),
        crossover: genome(7),
    }
}

/// Build the shared typed example (VIT-253).
pub fn shared_lineage_fixture_v1() -> SharedLineageFixtureV1 {
    let g = genomes();
    let snap = snapshot();
    let nodes = focus_map_nodes(&g);
    let relations = {
        let mut r = vec![
            relation(
                1,
                LineageRelationKindV1::Birth,
                1,
                g.founder.clone(),
                2,
                g.founder.clone(),
                100,
            ),
            relation(
                2,
                LineageRelationKindV1::Birth,
                2,
                g.founder.clone(),
                3,
                g.threshold_56.clone(),
                200,
            ),
            relation(
                3,
                LineageRelationKindV1::Birth,
                2,
                g.founder.clone(),
                4,
                g.threshold_32.clone(),
                240,
            ),
            relation(
                4,
                LineageRelationKindV1::Birth,
                4,
                g.threshold_32.clone(),
                5,
                g.threshold_32.clone(),
                6000,
            ),
            relation(
                5,
                LineageRelationKindV1::Birth,
                2,
                g.founder.clone(),
                6,
                g.threshold_56.clone(),
                350,
            ),
            relation(
                6,
                LineageRelationKindV1::Birth,
                1,
                g.founder.clone(),
                7,
                g.extinct.clone(),
                120,
            ),
            relation(
                7,
                LineageRelationKindV1::HorizontalTransfer,
                4,
                g.threshold_32.clone(),
                8,
                g.transfer.clone(),
                260,
            ),
            relation(
                8,
                LineageRelationKindV1::Birth,
                3,
                g.threshold_56.clone(),
                8,
                g.threshold_56.clone(),
                250,
            ),
        ];
        r.sort_by_key(|x| x.relation_id);
        r
    };
    let all_events = journal_events(&g);
    let focus_events = all_events
        .iter()
        .filter(|e| e.cell_id == 4 || e.related_cell_id == Some(4))
        .cloned()
        .collect::<Vec<_>>();
    let map = LineageMapViewV1 {
        snapshot: snap.clone(),
        focus_cell_id: 4,
        expanded_cell_id: 4,
        nodes: nodes.clone(),
        relations: relations.clone(),
        focus_events,
        energy: energy_series(
            4,
            vec![
                (240, q(32), Some(q(19)), 0),
                (3240, q(35), Some(q(19)), 0),
                (6240, q(39), Some(q(19)), 0),
                (9240, q(41), Some(q(19)), 0),
                (12240, q(38), Some(q(19)), 0),
                (15240, q(40), Some(q(19)), 0),
                (18240, q(41), Some(q(19)), 0),
            ],
            vec![LineageEnergyDivisionV1 {
                tick: 6000,
                child_cell_id: Some(5),
                child_genome: Some(g.threshold_32.clone()),
            }],
            Some(240),
            Vec::new(),
        ),
        passport: focus_passport(&g),
        family: focus_family(),
        branches: focus_branches(),
        completeness: completeness_complete(),
        next_cursor: None,
    };
    let map_query = GetLineageMapQueryV1 {
        snapshot: snap.clone(),
        cell_id: 4,
        expand_cell_id: None,
        max_depth: 4,
        page: PageRequestV1 {
            limit: 128,
            cursor: None,
        },
    };
    let journal_query = GetLineageJournalQueryV1 {
        snapshot: snap.clone(),
        focus_cell_id: 4,
        page: PageRequestV1 {
            limit: 256,
            cursor: None,
        },
    };
    let journal = LineageJournalViewV1 {
        snapshot: snap.clone(),
        focus_cell_id: 4,
        events: all_events.clone(),
        branches: focus_branches(),
        family: focus_family(),
        completeness: completeness_complete(),
        next_cursor: None,
    };

    let compare_thresholds_query = CompareLineageGenomesQueryV1 {
        snapshot: snap.clone(),
        left: g.threshold_56.clone(),
        right: g.threshold_32.clone(),
        context: None,
        page: PageRequestV1 {
            limit: 256,
            cursor: None,
        },
    };
    let compare_thresholds = LineageGenomeComparisonViewV1 {
        snapshot: snap.clone(),
        left: g.threshold_56.clone(),
        right: g.threshold_32.clone(),
        available: true,
        unavailable_side: None,
        unavailable_reason: None,
        left_description: Some(descriptor(g.threshold_56.clone(), 3, 10)),
        right_description: Some(descriptor(g.threshold_32.clone(), 3, 7)),
        alignment: LineageAlignmentBasisV1::AssumedByPosition,
        provenance: LineageCompareProvenanceV1 {
            event_id: None,
            event_kind: None,
            event_tick: None,
            confirmed: false,
        },
        summary: threshold_summary(),
        genes: threshold_genes(&g),
        instructions: threshold_instructions(),
        constants: Vec::new(),
        noncoding: LineageNoncodingDiffV1 {
            changed: false,
            left_len: 0,
            right_len: 0,
            differing_bytes: 0,
            bytes_added: 0,
            bytes_removed: 0,
        },
        total_instruction_diffs: 3,
        next_cursor: None,
        gaps: Vec::new(),
    };

    let compare_parent_child_query = CompareLineageGenomesQueryV1 {
        snapshot: snap.clone(),
        left: g.founder.clone(),
        right: g.threshold_32.clone(),
        context: Some(LineageCompareContextV1 {
            cell_id: 4,
            parent_cell_id: Some(2),
        }),
        page: PageRequestV1 {
            limit: 256,
            cursor: None,
        },
    };
    let pc_genes = threshold_genes(&g)
        .into_iter()
        .map(|mut row| {
            match row.index {
                0 => {
                    row.kind = LineageGeneDiffKindV1::Identical;
                    row.instruction_count_left = Some(6);
                    row.instruction_count_right = Some(6);
                    row.instruction_diff_count = 0;
                }
                2 => {
                    row.promoter_left = Some(promoter(LineagePromoterLogicV1::All, q(48)));
                    row.promoter_right = Some(promoter(LineagePromoterLogicV1::All, q(32)));
                }
                _ => {}
            }
            row
        })
        .collect();
    let pc_summary = LineageGenomeChangeSummaryV1 {
        identical: false,
        gene_diffs: 1,
        metadata_changes: 1,
        genes_modified: 1,
        promoter_changes: 1,
        ..LineageGenomeChangeSummaryV1::default()
    };
    let compare_parent_child = LineageGenomeComparisonViewV1 {
        snapshot: snap.clone(),
        left: g.founder.clone(),
        right: g.threshold_32.clone(),
        available: true,
        unavailable_side: None,
        unavailable_reason: None,
        left_description: Some(descriptor(g.founder.clone(), 3, 10)),
        right_description: Some(descriptor(g.threshold_32.clone(), 3, 10)),
        alignment: LineageAlignmentBasisV1::AssumedByPosition,
        provenance: LineageCompareProvenanceV1 {
            event_id: Some(5),
            event_kind: Some(LineageEventKindV1::Mutation),
            event_tick: Some(240),
            confirmed: true,
        },
        summary: pc_summary,
        genes: pc_genes,
        instructions: Vec::new(),
        constants: Vec::new(),
        noncoding: compare_thresholds.noncoding,
        total_instruction_diffs: 0,
        next_cursor: None,
        gaps: Vec::new(),
    };

    let identical_genes = vec![
        gene_row(0, LineageGeneDiffKindV1::Identical, "FEED", "FEED", 6, 6, 0),
        gene_row(
            1,
            LineageGeneDiffKindV1::Identical,
            "REPAIR",
            "REPAIR",
            2,
            2,
            0,
        ),
        gene_row(
            2,
            LineageGeneDiffKindV1::Identical,
            "DIVIDE",
            "DIVIDE",
            1,
            1,
            0,
        ),
    ];
    let compare_identical_query = CompareLineageGenomesQueryV1 {
        snapshot: snap.clone(),
        left: g.founder.clone(),
        right: g.founder.clone(),
        context: None,
        page: PageRequestV1 {
            limit: 256,
            cursor: None,
        },
    };
    let identical_summary = LineageGenomeChangeSummaryV1 {
        identical: true,
        ..LineageGenomeChangeSummaryV1::default()
    };
    let compare_identical = LineageGenomeComparisonViewV1 {
        snapshot: snap.clone(),
        left: g.founder.clone(),
        right: g.founder.clone(),
        available: true,
        unavailable_side: None,
        unavailable_reason: None,
        left_description: Some(descriptor(g.founder.clone(), 3, 10)),
        right_description: Some(descriptor(g.founder.clone(), 3, 10)),
        alignment: LineageAlignmentBasisV1::AssumedByPosition,
        provenance: LineageCompareProvenanceV1 {
            event_id: None,
            event_kind: None,
            event_tick: None,
            confirmed: false,
        },
        summary: identical_summary,
        genes: identical_genes,
        instructions: Vec::new(),
        constants: Vec::new(),
        noncoding: compare_thresholds.noncoding,
        total_instruction_diffs: 0,
        next_cursor: None,
        gaps: Vec::new(),
    };

    let promoter_query = EvaluateLineagePromotersQueryV1 {
        snapshot: snap.clone(),
        targets: vec![
            LineagePromoterTargetV1 {
                cell_id: Some(3),
                genome: g.threshold_56.clone(),
                gene_index: 2,
            },
            LineagePromoterTargetV1 {
                cell_id: Some(4),
                genome: g.threshold_32.clone(),
                gene_index: 2,
            },
        ],
        energy_q16_16: q(41),
    };
    let promoter_evaluation = probe_eval_raw(
        q(41),
        LineagePromoterOutcomeV1::Unsatisfied,
        LineagePromoterOutcomeV1::Satisfied,
    );
    let promoter_truth_table = vec![
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(31),
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Unsatisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(32) - 1,
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Unsatisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(32),
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(41),
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(47),
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(48),
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(48) - 1,
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(56) - 1,
            outcome_56: LineagePromoterOutcomeV1::Unsatisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(56),
            outcome_56: LineagePromoterOutcomeV1::Satisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
        SharedLineagePromoterCaseV1 {
            energy_q16_16: q(56) + 1,
            outcome_56: LineagePromoterOutcomeV1::Satisfied,
            outcome_32: LineagePromoterOutcomeV1::Satisfied,
        },
    ];

    // Archive gap: parent record evicted, event history starts late.
    let archive_gap_query = GetLineageMapQueryV1 {
        snapshot: snap.clone(),
        cell_id: 10,
        expand_cell_id: None,
        max_depth: 2,
        page: PageRequestV1 {
            limit: 64,
            cursor: None,
        },
    };
    let mut gap_node = node(
        10,
        LineageLifeStatusV1::Alive,
        g.founder.clone(),
        g.founder.clone(),
        1200,
        None,
        2,
        Some(999),
        LineageOriginKindV1::Unknown,
        10,
        0,
        0,
        0,
    );
    gap_node.origin_confirmed = false;
    gap_node.gaps = vec![
        LineageUnavailableReasonV1::MissingParentRecord,
        LineageUnavailableReasonV1::ArchiveEvicted,
    ];
    let mut gap_passport = LineagePassportV1 {
        cell_id: 10,
        status: LineageLifeStatusV1::Alive,
        origin: LineageOriginKindV1::Unknown,
        origin_confirmed: false,
        birth_tick: Some(1200),
        observed_from: Some(1200),
        death_tick: None,
        death_cause: None,
        birth_depth: Some(2),
        age_ticks: Some(17_040),
        age_lower_bound: false,
        energy_q16_16: Some(q(20)),
        biomass_q16_16: Some(q(19)),
        measured_at_tick: Some(18_240),
        genome: Some(g.founder.clone()),
        birth_genome: Some(g.founder.clone()),
        parent_cell_id: Some(999),
        parent_genome_at_division: None,
        origin_event_id: None,
        direct_children: LineageCountV1::exact(0),
        living_children: LineageCountV1::exact(0),
        direct_descendants: LineageCountV1::exact(0),
        living_descendants: LineageCountV1::exact(0),
        branch_fate: LineageBranchFateV1::Unknown,
        branch_fate_confirmed: false,
        counters: crate::career::CareerCounters::default(),
        gaps: vec![
            LineageUnavailableReasonV1::ArchiveEvicted,
            LineageUnavailableReasonV1::MissingParentRecord,
        ],
    };
    gap_passport.birth_tick = Some(1200);
    let archive_gap_map = LineageMapViewV1 {
        snapshot: snap.clone(),
        focus_cell_id: 10,
        expanded_cell_id: 10,
        nodes: vec![gap_node],
        relations: Vec::new(),
        focus_events: Vec::new(),
        energy: energy_series(
            10,
            vec![(18_240, q(20), Some(q(19)), 0)],
            Vec::new(),
            Some(18_240),
            vec![LineageUnavailableReasonV1::ObservationStartedLater],
        ),
        passport: gap_passport,
        family: LineageFamilySummaryV1 {
            known_cells: 1,
            living_cells: LineageCountV1::exact(1),
            branch_count: 1,
            extinct_branches: 0,
            complete: false,
        },
        branches: vec![LineageBranchV1 {
            branch_id: 10,
            lane: 0,
            root_cell_id: Some(10),
            fate: LineageBranchFateV1::Unknown,
            fate_confirmed: false,
            cells_known: 1,
            living_cells: LineageCountV1::exact(1),
        }],
        completeness: LineageCompletenessV1 {
            complete: false,
            reliable_from_tick: Some(1200),
            notices: vec![
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::ArchiveEvicted,
                    at_tick: Some(900),
                },
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::MissingParentRecord,
                    at_tick: Some(1200),
                },
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::ObservationStartedLater,
                    at_tick: Some(18_240),
                },
            ],
        },
        next_cursor: None,
    };

    // Crossover: physical birth from #2 and second genetic source #3.
    let crossover_query = GetLineageMapQueryV1 {
        snapshot: snap.clone(),
        cell_id: 9,
        expand_cell_id: None,
        max_depth: 3,
        page: PageRequestV1 {
            limit: 64,
            cursor: None,
        },
    };
    let mut n2 = node(
        2,
        LineageLifeStatusV1::Alive,
        g.signal_added.clone(),
        g.founder.clone(),
        100,
        None,
        1,
        Some(1),
        LineageOriginKindV1::Division,
        1,
        0,
        3,
        3,
    );
    n2.latest_change = Some(gene_added_change("SIGNAL"));
    let n3 = node(
        3,
        LineageLifeStatusV1::Alive,
        g.threshold_56.clone(),
        g.threshold_56.clone(),
        200,
        None,
        2,
        Some(2),
        LineageOriginKindV1::Division,
        3,
        1,
        1,
        1,
    );
    let mut n9 = node(
        9,
        LineageLifeStatusV1::Alive,
        g.crossover.clone(),
        g.crossover.clone(),
        360,
        None,
        3,
        Some(2),
        LineageOriginKindV1::Division,
        9,
        5,
        0,
        0,
    );
    n9.latest_change = Some(transfer_change());
    let crossover_relations = vec![
        relation(
            1,
            LineageRelationKindV1::Birth,
            2,
            g.founder.clone(),
            9,
            g.crossover.clone(),
            360,
        ),
        relation(
            2,
            LineageRelationKindV1::CrossoverSource,
            3,
            g.threshold_56.clone(),
            9,
            g.crossover.clone(),
            360,
        ),
    ];
    let crossover_event = LineageJournalEventV1 {
        event_id: 13,
        tick: 360,
        sequence: 0,
        kind: LineageEventKindV1::Crossover,
        cell_id: 9,
        related_cell_id: Some(2),
        donor_genome: Some(g.threshold_56.clone()),
        genome_before: Some(g.founder.clone()),
        genome_after: Some(g.crossover.clone()),
        change: Some(transfer_change()),
        branch_id: Some(9),
        lane: 5,
        gaps: Vec::new(),
    };
    let crossover_map = LineageMapViewV1 {
        snapshot: snap.clone(),
        focus_cell_id: 9,
        expanded_cell_id: 9,
        nodes: vec![n2.clone(), n3.clone(), n9.clone()],
        relations: crossover_relations,
        focus_events: vec![crossover_event.clone()],
        energy: energy_series(
            9,
            vec![(18_240, q(15), Some(q(19)), 0)],
            Vec::new(),
            Some(18_240),
            vec![LineageUnavailableReasonV1::ObservationStartedLater],
        ),
        passport: LineagePassportV1 {
            cell_id: 9,
            status: LineageLifeStatusV1::Alive,
            origin: LineageOriginKindV1::Division,
            origin_confirmed: true,
            birth_tick: Some(360),
            observed_from: Some(360),
            death_tick: None,
            death_cause: None,
            birth_depth: Some(3),
            age_ticks: Some(17_880),
            age_lower_bound: false,
            energy_q16_16: Some(q(15)),
            biomass_q16_16: Some(q(19)),
            measured_at_tick: Some(18_240),
            genome: Some(g.crossover.clone()),
            birth_genome: Some(g.crossover.clone()),
            parent_cell_id: Some(2),
            parent_genome_at_division: Some(g.founder.clone()),
            origin_event_id: Some(13),
            direct_children: LineageCountV1::exact(0),
            living_children: LineageCountV1::exact(0),
            direct_descendants: LineageCountV1::exact(0),
            living_descendants: LineageCountV1::exact(0),
            branch_fate: LineageBranchFateV1::Alive,
            branch_fate_confirmed: true,
            counters: crate::career::CareerCounters::default(),
            gaps: Vec::new(),
        },
        family: LineageFamilySummaryV1 {
            known_cells: 3,
            living_cells: LineageCountV1::exact(3),
            branch_count: 3,
            extinct_branches: 0,
            complete: true,
        },
        branches: vec![
            LineageBranchV1 {
                branch_id: 1,
                lane: 0,
                root_cell_id: Some(1),
                fate: LineageBranchFateV1::Alive,
                fate_confirmed: true,
                cells_known: 1,
                living_cells: LineageCountV1::exact(1),
            },
            LineageBranchV1 {
                branch_id: 3,
                lane: 1,
                root_cell_id: Some(3),
                fate: LineageBranchFateV1::Alive,
                fate_confirmed: true,
                cells_known: 1,
                living_cells: LineageCountV1::exact(1),
            },
            LineageBranchV1 {
                branch_id: 9,
                lane: 5,
                root_cell_id: Some(9),
                fate: LineageBranchFateV1::Alive,
                fate_confirmed: true,
                cells_known: 1,
                living_cells: LineageCountV1::exact(1),
            },
        ],
        completeness: completeness_complete(),
        next_cursor: None,
    };

    // Independent founder #20 with the same genome digest as founder #1.
    let independent_founder_query = GetLineageMapQueryV1 {
        snapshot: snap.clone(),
        cell_id: 20,
        expand_cell_id: None,
        max_depth: 2,
        page: PageRequestV1 {
            limit: 32,
            cursor: None,
        },
    };
    let founder20 = node(
        20,
        LineageLifeStatusV1::Alive,
        g.founder.clone(),
        g.founder.clone(),
        0,
        None,
        0,
        None,
        LineageOriginKindV1::Founder,
        20,
        0,
        0,
        0,
    );
    let independent_founder_map = LineageMapViewV1 {
        snapshot: snap.clone(),
        focus_cell_id: 20,
        expanded_cell_id: 20,
        nodes: vec![founder20],
        relations: Vec::new(),
        focus_events: Vec::new(),
        energy: energy_series(
            20,
            vec![(0, q(30), Some(q(19)), 0), (18_240, q(30), Some(q(19)), 0)],
            Vec::new(),
            Some(0),
            Vec::new(),
        ),
        passport: LineagePassportV1 {
            cell_id: 20,
            status: LineageLifeStatusV1::Alive,
            origin: LineageOriginKindV1::Founder,
            origin_confirmed: true,
            birth_tick: Some(0),
            observed_from: Some(0),
            death_tick: None,
            death_cause: None,
            birth_depth: Some(0),
            age_ticks: Some(18_240),
            age_lower_bound: false,
            energy_q16_16: Some(q(30)),
            biomass_q16_16: Some(q(19)),
            measured_at_tick: Some(18_240),
            genome: Some(g.founder.clone()),
            birth_genome: Some(g.founder.clone()),
            parent_cell_id: None,
            parent_genome_at_division: None,
            origin_event_id: Some(21),
            direct_children: LineageCountV1::exact(0),
            living_children: LineageCountV1::exact(0),
            direct_descendants: LineageCountV1::exact(0),
            living_descendants: LineageCountV1::exact(0),
            branch_fate: LineageBranchFateV1::Alive,
            branch_fate_confirmed: true,
            counters: crate::career::CareerCounters::default(),
            gaps: Vec::new(),
        },
        family: LineageFamilySummaryV1 {
            known_cells: 1,
            living_cells: LineageCountV1::exact(1),
            branch_count: 1,
            extinct_branches: 0,
            complete: true,
        },
        branches: vec![LineageBranchV1 {
            branch_id: 20,
            lane: 0,
            root_cell_id: Some(20),
            fate: LineageBranchFateV1::Alive,
            fate_confirmed: true,
            cells_known: 1,
            living_cells: LineageCountV1::exact(1),
        }],
        completeness: completeness_complete(),
        next_cursor: None,
    };

    let relationship_siblings_query = relationship_query(3, 4);
    let relationship_siblings = relationship_view(
        3,
        4,
        LineageRelationshipKindV1::Siblings,
        vec![LineageCommonAncestorV1 {
            cell_id: 2,
            generation_gap_left: 1,
            generation_gap_right: 1,
            confirmed: true,
        }],
        true,
        completeness_complete(),
    );
    let relationship_cousins_query = relationship_query(5, 8);
    let relationship_cousins = relationship_view(
        5,
        8,
        LineageRelationshipKindV1::Related,
        vec![LineageCommonAncestorV1 {
            cell_id: 2,
            generation_gap_left: 2,
            generation_gap_right: 2,
            confirmed: true,
        }],
        true,
        completeness_complete(),
    );
    let relationship_unknown_query = relationship_query(10, 4);
    let relationship_unknown = relationship_view(
        10,
        4,
        LineageRelationshipKindV1::Unknown,
        Vec::new(),
        false,
        LineageCompletenessV1 {
            complete: false,
            reliable_from_tick: Some(1200),
            notices: vec![
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::ArchiveEvicted,
                    at_tick: Some(900),
                },
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::MissingParentRecord,
                    at_tick: Some(1200),
                },
            ],
        },
    );
    let relationship_independent_query = relationship_query(1, 20);
    let relationship_independent = relationship_view(
        1,
        20,
        LineageRelationshipKindV1::Unrelated,
        Vec::new(),
        true,
        completeness_complete(),
    );
    let relationship_same_query = relationship_query(4, 4);
    let relationship_same = relationship_view(
        4,
        4,
        LineageRelationshipKindV1::SameCell,
        vec![LineageCommonAncestorV1 {
            cell_id: 4,
            generation_gap_left: 0,
            generation_gap_right: 0,
            confirmed: true,
        }],
        true,
        completeness_complete(),
    );

    SharedLineageFixtureV1 {
        snapshot: snap,
        genomes: g.clone(),
        expected_focus_cell_id: 4,
        expected_parent_cell_id: 2,
        expected_focus_birth_tick: 240,
        expected_focus_genome: g.threshold_32.clone(),
        expected_parent_genome_at_division: g.founder.clone(),
        expected_threshold_48_q16_16: q(48),
        expected_threshold_56_q16_16: q(56),
        expected_threshold_32_q16_16: q(32),
        expected_energy_41_q16_16: q(41),
        map_query,
        map,
        journal_query,
        journal,
        compare_thresholds_query,
        compare_thresholds,
        compare_parent_child_query,
        compare_parent_child,
        compare_identical_query,
        compare_identical,
        promoter_query,
        promoter_evaluation,
        promoter_truth_table,
        archive_gap_query,
        archive_gap_map,
        crossover_query,
        crossover_map,
        independent_founder_query,
        independent_founder_map,
        relationship_siblings_query,
        relationship_siblings,
        relationship_cousins_query,
        relationship_cousins,
        relationship_unknown_query,
        relationship_unknown,
        relationship_independent_query,
        relationship_independent,
        relationship_same_query,
        relationship_same,
    }
}

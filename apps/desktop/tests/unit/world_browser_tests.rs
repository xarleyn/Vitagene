//! VIT-71 tests: World Browser / Timeline branches / Lineage Explorer &
//! Species state and golden view models, honest Unavailable/empty/error paths,
//! real SimHost + tempdir repository diagnostics through `SimBridge`, i18n
//! parity, palette/shortcut wiring and overlay render/keyboard smoke.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::{KeyDownEvent, Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_persistence::{ImportCollisionPolicy, ImportHeadPolicy};
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, GenomeRefV1, JobId, JobStateV1, JobStatusV1,
    SaveCommandV1, SimErrorCode, SimErrorV1, SimReplyResultV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsSampleV1, AnalyticsViewV1, BranchSummaryV1, BranchesViewV1, LineageEventPayloadV1,
    LineageEventV1, LineageNodeV1, LineageViewV1, OrganismViewV1, SimV2Topology,
    WorldMetadataViewV1,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, Digest, WorldId};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};

use crate::command_palette::{
    PaletteAction, PaletteContext, PaletteGroup, build_palette_entries, filter_entries,
};
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::sim_bridge::{
    BridgeConfig, CatalogQuotaPressure, CheckpointSupport, SimBridge, V2BridgeError,
    V2BridgeResult, VgsExportPreview, VgsImportPreview, VgsPreviewBranchAction,
    VgsPreviewCheckpointAction, VgsPreviewExportRoot, WorldCatalogBranch, WorldCatalogCheckpoint,
    WorldCatalogSnapshot, WorldCatalogUsage, WorldCorruptObject, WorldVerifyReport,
};
use crate::world_browser::{
    LineageEdgeKind, WbLoadState, WbQueryKind, WorldBrowserFocus, WorldBrowserState,
    WorldBrowserTab, build_branch_rows, build_catalog_checkpoint_rows,
    build_checkpoint_detail_view, build_species_heuristic, build_usage_view, build_verify_view,
    format_wb_error,
};
use crate::{Overlay, UiSession, VitageneDesktop};

const VGS_FIXTURE: &[u8] =
    include_bytes!("../../../../crates/vitagene-persistence/tests/fixtures/fixture_checkpoint.vgs");

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-wb-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn digest(seed: u8) -> Digest {
    Digest::from_bytes([seed; 32])
}

fn branch_id(byte: u8) -> BranchId {
    BranchId::from_bytes([byte; 16])
}

fn checkpoint_id(byte: u8) -> CheckpointId {
    CheckpointId::from_bytes([byte; 32])
}

fn genome_ref(isa_version: u32, seed: u8) -> GenomeRefV1 {
    GenomeRefV1 {
        isa_version,
        digest: digest(seed),
    }
}

fn world_metadata() -> WorldMetadataViewV1 {
    WorldMetadataViewV1 {
        world_id: WorldId::from_bytes([0x11; 16]),
        seed: 42,
        tick_rate_hz: 60,
        chunk_size: 32,
        width_chunks: 4,
        height_chunks: 4,
        topology: SimV2Topology::Bounded,
        scenario_id: "default".to_owned(),
        isa_version: 1,
        ruleset_version: 1,
        ruleset_hash: digest(0xAA),
        determinism_profile: "fixed-q16".to_owned(),
    }
}

fn snapshot(tick: u64, revision: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 0,
        branch_id: branch_id(1),
        tick,
        revision,
        snapshot_token: None,
    }
}

fn golden_branches() -> BranchesViewV1 {
    BranchesViewV1 {
        snapshot: snapshot(120, 120),
        world: world_metadata(),
        current_branch_id: branch_id(1),
        branches: vec![
            BranchSummaryV1 {
                branch_id: branch_id(1),
                branch_name: "main".to_owned(),
                parent_branch_id: None,
                fork_checkpoint_id: Some(checkpoint_id(0x10)),
                head_checkpoint_id: Some(checkpoint_id(0x11)),
                is_current: true,
            },
            BranchSummaryV1 {
                branch_id: branch_id(2),
                branch_name: "experiment".to_owned(),
                parent_branch_id: None,
                fork_checkpoint_id: Some(checkpoint_id(0x10)),
                head_checkpoint_id: None,
                is_current: false,
            },
        ],
        next_cursor: None,
    }
}

fn golden_catalog() -> WorldCatalogSnapshot {
    WorldCatalogSnapshot {
        directory: "C:/tmp/world".to_owned(),
        world_id: Some(world_metadata().world_id),
        branches: vec![
            WorldCatalogBranch {
                branch_id: branch_id(1),
                name: "main".to_owned(),
                head_checkpoint_id: Some(checkpoint_id(0x11)),
                fork_checkpoint_id: Some(checkpoint_id(0x10)),
                created_at: 100,
            },
            WorldCatalogBranch {
                branch_id: branch_id(2),
                name: "experiment".to_owned(),
                head_checkpoint_id: None,
                fork_checkpoint_id: Some(checkpoint_id(0x10)),
                created_at: 110,
            },
        ],
        checkpoints: vec![
            WorldCatalogCheckpoint {
                checkpoint_id: checkpoint_id(0x10),
                world_id: world_metadata().world_id,
                branch_id: branch_id(1),
                parent_checkpoint_id: None,
                tick: 60,
                created_at: 100,
                state_hash: digest(0x20),
                committed: true,
                pinned: true,
                tags: vec!["milestone-60".to_owned()],
                reasons: vec![CheckpointReason::Manual],
                manifest_ok: true,
                manifest_error: None,
            },
            WorldCatalogCheckpoint {
                checkpoint_id: checkpoint_id(0x11),
                world_id: world_metadata().world_id,
                branch_id: branch_id(1),
                parent_checkpoint_id: Some(checkpoint_id(0x10)),
                tick: 120,
                created_at: 105,
                state_hash: digest(0x21),
                committed: true,
                pinned: false,
                tags: vec![],
                reasons: vec![CheckpointReason::Manual],
                manifest_ok: true,
                manifest_error: None,
            },
            WorldCatalogCheckpoint {
                checkpoint_id: checkpoint_id(0x12),
                world_id: world_metadata().world_id,
                branch_id: branch_id(2),
                parent_checkpoint_id: None,
                tick: 90,
                created_at: 115,
                state_hash: digest(0x22),
                committed: false,
                pinned: false,
                tags: vec!["old".to_owned()],
                reasons: vec![],
                manifest_ok: false,
                manifest_error: Some("missing manifest".to_owned()),
            },
        ],
        usage: WorldCatalogUsage {
            logical_bytes: 4096,
            unique_raw_bytes: 2048,
            shared_bytes: 2048,
            physical_object_bytes: 1024,
            catalog_bytes: 256,
            staging_bytes: 0,
            overhead_bytes: 256,
            physical_bytes: 1280,
            object_count: 4,
            checkpoint_count: 2,
            pruned_checkpoint_count: 1,
            dedup_ratio_q16_16: 131_072,
            storage_ratio_q16_16: 209_715,
            soft_quota_bytes: 1_000_000,
            hard_quota_bytes: 2_000_000,
            pressure: CatalogQuotaPressure::Ok,
        },
        catalog_issues: vec![],
    }
}

fn golden_checkpoint_summary(id: CheckpointId) -> CheckpointSummaryV1 {
    CheckpointSummaryV1 {
        checkpoint_id: id,
        world_id: world_metadata().world_id,
        branch_id: branch_id(1),
        tick: 60,
        sim_time_q32_32: 1_000 << 32,
        reasons: vec![CheckpointReason::Manual],
        parent_checkpoint_id: None,
        engine_build_id: "vitagene-test".to_owned(),
        ruleset_hash: digest(0xAA),
        isa_version: 1,
        snapshot_schema_version: 2,
        determinism_profile: "fixed-q16".to_owned(),
        state_hash: digest(0x20),
        section_count: 7,
        label: Some("golden-save".to_owned()),
        pinned: true,
    }
}

fn golden_lineage() -> LineageViewV1 {
    LineageViewV1 {
        snapshot: snapshot(300, 300),
        start_lineage_id: None,
        nodes: vec![
            LineageNodeV1 {
                lineage_id: 1,
                parent_lineage_id: None,
                birth_tick: 0,
                birth_depth: 0,
                genome_digest: digest(0x30),
                mutation_count: 0,
            },
            LineageNodeV1 {
                lineage_id: 2,
                parent_lineage_id: Some(1),
                birth_tick: 100,
                birth_depth: 1,
                genome_digest: digest(0x31),
                mutation_count: 1,
            },
            LineageNodeV1 {
                lineage_id: 3,
                parent_lineage_id: Some(99),
                birth_tick: 110,
                birth_depth: 1,
                genome_digest: digest(0x32),
                mutation_count: 1,
            },
            LineageNodeV1 {
                lineage_id: 4,
                parent_lineage_id: Some(2),
                birth_tick: 200,
                birth_depth: 2,
                genome_digest: digest(0x30),
                mutation_count: 2,
            },
        ],
        events: vec![
            LineageEventV1 {
                sequence: 1,
                tick: 0,
                payload: LineageEventPayloadV1::Birth {
                    lineage_id: 1,
                    cell_id: 10,
                    parent_lineage_id: None,
                    genome: genome_ref(1, 0x30),
                },
            },
            LineageEventV1 {
                sequence: 2,
                tick: 100,
                payload: LineageEventPayloadV1::Division {
                    parent_cell_id: 10,
                    child_cell_id: 11,
                    parent_lineage_id: 1,
                    child_lineage_id: 2,
                    genome: genome_ref(1, 0x31),
                },
            },
            LineageEventV1 {
                sequence: 3,
                tick: 150,
                payload: LineageEventPayloadV1::HorizontalTransfer {
                    donor_lineage_id: 1,
                    recipient_lineage_id: 4,
                    recipient_cell_id: 12,
                    genome: genome_ref(1, 0x30),
                },
            },
            LineageEventV1 {
                sequence: 4,
                tick: 200,
                payload: LineageEventPayloadV1::Mutation {
                    lineage_id: 4,
                    cell_id: 12,
                    from_genome: genome_ref(1, 0x31),
                    to_genome: genome_ref(1, 0x30),
                },
            },
            LineageEventV1 {
                sequence: 5,
                tick: 250,
                payload: LineageEventPayloadV1::Death {
                    lineage_id: 3,
                    cell_id: 13,
                },
            },
        ],
        next_cursor: Some(vec![1, 2, 3]),
    }
}

#[test]
fn world_browser_golden_catalog_views_and_honest_unavailable() {
    let branches = golden_branches();
    branches.validate().expect("branches valid");
    let branch_rows = build_branch_rows(&branches, Some(branch_id(1)), Language::En);
    assert_eq!(branch_rows.len(), 2);
    assert!(branch_rows[0].is_current);
    assert!(branch_rows[0].is_selected);
    assert_eq!(branch_rows[0].name, "main");
    assert!(branch_rows[0].parent_line.contains("Unavailable"));
    assert!(
        branch_rows[0]
            .fork_checkpoint_line
            .as_deref()
            .is_some_and(|line| line.contains("forked_from_checkpoint="))
    );
    assert!(
        branch_rows[0]
            .head_checkpoint_line
            .as_deref()
            .is_some_and(|line| line.contains("head_checkpoint="))
    );
    assert_eq!(branch_rows[1].name, "experiment");
    assert!(!branch_rows[1].is_current);

    let catalog = golden_catalog();
    // Branch filter: only main rows; deterministic (tick, id) ordering.
    let main_rows = build_catalog_checkpoint_rows(
        &catalog,
        Some(branch_id(1)),
        Some(checkpoint_id(0x10)),
        Language::En,
    );
    assert_eq!(main_rows.len(), 2);
    assert_eq!(
        main_rows[0].id_short,
        checkpoint_id(0x10).to_hex()[..12].to_owned() + "…"
    );
    assert!(main_rows[0].pinned);
    assert_eq!(main_rows[0].tags_line, "milestone-60");
    assert!(main_rows[0].is_selected);
    assert!(main_rows[0].summary.contains("committed"));
    assert_eq!(main_rows[1].reasons_line, "manual");
    let all_rows = build_catalog_checkpoint_rows(&catalog, None, None, Language::En);
    assert_eq!(all_rows.len(), 3);
    let pruned = all_rows
        .iter()
        .find(|row| row.checkpoint_id == checkpoint_id(0x12))
        .expect("pruned row");
    assert!(!pruned.committed);
    assert!(pruned.manifest_line.contains("manifest unreadable"));
    assert!(pruned.branch_name.contains("experiment"));

    let detail_summary = golden_checkpoint_summary(checkpoint_id(0x10));
    let detail = build_checkpoint_detail_view(
        Some(&catalog),
        Some(checkpoint_id(0x10)),
        Some(&detail_summary),
        WbLoadState::Loaded,
        Some(&branches.world),
        &branch_rows,
        Language::En,
    );
    assert!(detail.has_selection);
    assert!(detail.lines.iter().any(|line| line.value == "golden-save"));
    assert!(detail.lines.iter().any(|line| line.value == "milestone-60"));
    assert!(
        detail
            .protocol_state_line
            .contains("GetCheckpoint (0x1007)")
    );
    // Both branches fork from checkpoint 0x10.
    assert_eq!(detail.derived_branches.len(), 2);
    // Replay stays honestly unavailable.
    assert!(!detail.replay.available);
    assert!(detail.replay.reason.contains("replay"));

    let no_detail = build_checkpoint_detail_view(
        Some(&catalog),
        Some(checkpoint_id(0x10)),
        None,
        WbLoadState::Unavailable,
        Some(&branches.world),
        &branch_rows,
        Language::En,
    );
    assert!(no_detail.protocol_state_line.contains("Unavailable"));
    assert!(
        no_detail
            .protocol_state_line
            .contains("persistence unavailable")
    );

    let usage = build_usage_view(Some(&catalog), WbLoadState::Loaded, Language::En);
    assert!(usage.available);
    assert!(usage.lines.iter().any(|line| line.value == "1280 B"));
    assert!(usage.lines.iter().any(|line| line.value == "1024 B"));
    assert!(
        usage
            .lines
            .iter()
            .any(|line| line.value.contains("2.0000×"))
    );
    assert_eq!(usage.pressure_glyph, "✓");
    assert!(usage.pressure_label.contains("quota OK"));
    let usage_unavailable = build_usage_view(None, WbLoadState::Unavailable, Language::En);
    assert!(!usage_unavailable.available);
    assert!(usage_unavailable.state_line.contains("Unavailable"));

    let report = WorldVerifyReport {
        full: true,
        ok: false,
        objects_checked: 5,
        checkpoints_checked: 2,
        missing_objects: vec![digest(0x40)],
        corrupt_objects: vec![WorldCorruptObject {
            digest: digest(0x41),
            reason: "bad payload".to_owned(),
        }],
        catalog_issues: vec!["issue".to_owned()],
        closure_issues: vec![],
    };
    let verify = build_verify_view(Some(&report), WbLoadState::Loaded, Language::En);
    assert_eq!(verify.ok, Some(false));
    assert!(
        verify
            .issues
            .iter()
            .any(|line| line.contains("missing object"))
    );
    assert!(
        verify
            .issues
            .iter()
            .any(|line| line.contains("corrupt object"))
    );
    assert!(
        verify
            .issues
            .iter()
            .any(|line| line.contains("catalog: issue"))
    );
    assert!(verify.state_line.contains("FULL VERIFY"));
}

#[test]
fn lineage_dag_layout_vertical_vs_hgt_and_node_details_are_deterministic() {
    let lineage = golden_lineage();
    lineage.validate().expect("golden lineage valid");
    let layout = crate::world_browser::build_lineage_layout(
        &lineage.nodes,
        &lineage.events,
        Some(2),
        Language::En,
    );
    assert_eq!(layout.columns.len(), 3);
    assert_eq!(layout.columns[0].depth, 0);
    assert_eq!(layout.columns[0].node_ids, vec![1]);
    assert_eq!(layout.columns[1].depth, 1);
    // Deterministic order within depth 1: (birth_tick, lineage_id) => L2 (100), L3 (110).
    assert_eq!(layout.columns[1].node_ids, vec![2, 3]);
    assert_eq!(layout.columns[2].depth, 2);
    assert_eq!(layout.columns[2].node_ids, vec![4]);
    assert_eq!(layout.vertical_edge_count, 3);
    assert_eq!(layout.hgt_edge_count, 1);

    let vertical: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Vertical)
        .collect();
    let hgt: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.kind == LineageEdgeKind::Hgt)
        .collect();
    assert_eq!(vertical.len(), 3);
    assert_eq!(hgt.len(), 1);
    assert_eq!(vertical[0].kind.style(), "solid");
    assert_eq!(vertical[0].kind.glyph(), "──▶");
    assert!(vertical[0].label.contains("VERTICAL"));
    assert!(vertical[0].label.contains("solid ──▶"));
    assert_eq!(hgt[0].kind.style(), "dashed");
    assert_eq!(hgt[0].kind.glyph(), "┄┄▶");
    assert!(hgt[0].label.contains("HGT"));
    assert!(hgt[0].label.contains("dashed ┄┄▶"));
    assert_eq!(hgt[0].from_lineage_id, 1);
    assert_eq!(hgt[0].to_lineage_id, 4);
    assert_eq!(hgt[0].tick, Some(150));
    // Parent outside returned page is flagged, never inferred as founder.
    let l3 = layout
        .nodes
        .iter()
        .find(|node| node.lineage_id == 3)
        .expect("L3");
    assert!(l3.parent_note.contains("outside returned page"));
    let l1 = layout
        .nodes
        .iter()
        .find(|node| node.lineage_id == 1)
        .expect("L1");
    assert!(l1.parent_note.contains("unknown"));
    assert!(l1.parent_note.contains("not recorded"));
    assert!(!l1.parent_note.starts_with("founder"));
    // HGT never increments vertical depth.
    let l4 = layout
        .nodes
        .iter()
        .find(|node| node.lineage_id == 4)
        .expect("L4");
    assert_eq!(l4.depth, 2);
    assert_eq!(l4.hgt_donor_lineage_ids, vec![1]);
    // Deterministic golden dump + repeated call identity.
    let dump = layout.golden_dump(Language::En);
    let layout_again = crate::world_browser::build_lineage_layout(
        &lineage.nodes,
        &lineage.events,
        Some(2),
        Language::En,
    );
    assert_eq!(dump, layout_again.golden_dump(Language::En));
    assert!(dump.contains("DEPTH COLUMN depth=0 (1 nodes)"));
    assert!(dump.contains("VERTICAL (solid ──▶) L1 → L2 · nodes in page"));
    assert!(dump.contains("HGT (dashed ┄┄▶) L1 ⇢ L4 · tick 150"));
    assert!(dump.contains("▸ L2 · depth=1"));

    // Node detail: L4 has genome isa_version from Mutation to_genome, HGT donor,
    // associated cell, and honest Unavailable provenance fields.
    let detail = crate::world_browser::build_lineage_node_detail_view(
        Some(4),
        &lineage.nodes,
        &lineage.events,
        None,
        None,
        WbLoadState::Idle,
        None,
        Language::En,
    );
    assert!(detail.has_selection);
    assert!(detail.genome_ref_line.contains("isa_version=1"));
    assert!(detail.genome_ref_line.contains(&digest(0x30).to_hex()));
    assert!(
        detail
            .provenance_lines
            .iter()
            .any(|line| line.contains("HGT DONORS") && line.contains("1"))
    );
    assert!(
        detail
            .provenance_lines
            .iter()
            .any(|line| line.contains("Unavailable (not in LineageNodeV1/LineageEventV1)"))
    );
    assert!(
        detail
            .provenance_lines
            .iter()
            .any(|line| line.contains("Unavailable (no fate field in GetLineage DTO)"))
    );
    assert!(detail.lines.iter().any(|line| line.value == "12"));

    // Organism lines: honest pending/unavailable/no-cell paths.
    let organism = OrganismViewV1 {
        snapshot: lineage.snapshot.clone(),
        anchor_cell_id: 12,
        organism_id: 12,
        component_cell_count: 3,
        cell_ids: vec![12, 13, 14],
        next_cursor: None,
    };
    organism.validate().expect("organism valid");
    let detail_with_org = crate::world_browser::build_lineage_node_detail_view(
        Some(4),
        &lineage.nodes,
        &lineage.events,
        Some(&organism),
        Some((4, 12)),
        WbLoadState::Loaded,
        None,
        Language::En,
    );
    assert!(
        detail_with_org
            .organism_lines
            .iter()
            .any(|line| line.contains("GetOrganism (0x4003)"))
    );
    assert!(
        detail_with_org
            .organism_lines
            .iter()
            .any(|line| line.contains("organism_id") || line.contains("ORGANISM ID"))
    );

    // Gaps are explicit and paging-aware.
    let gaps = crate::world_browser::lineage_gap_notices(true, true, Language::En);
    assert!(gaps.iter().any(|line| line.contains("Pre-host")));
    assert!(gaps.iter().any(|line| line.contains("session-scoped")));
    assert!(gaps.iter().any(|line| line.contains("next_cursor")));
    assert!(gaps.iter().any(|line| line.contains("older")));
}

#[test]
fn species_heuristic_and_extinct_archive_are_explicit_heuristics() {
    let lineage = golden_lineage();
    let analytics = AnalyticsViewV1 {
        snapshot: snapshot(300, 300),
        from_tick: 0,
        to_tick: 300,
        samples: vec![AnalyticsSampleV1 {
            tick: 300,
            cell_count: 9,
            organism_count: 2,
            unique_genomes: 3,
            median_birth_depth_q16_16: Some(65_536),
            median_birth_depth_x2: Some(2),
            p95_birth_depth_q16_16: Some(131_072),
            max_birth_depth: Some(2),
            mean_energy_q16_16: Some(100_000),
            median_energy_q16_16: Some(90_000),
            mean_age_ticks: Some(40),
            diversity_q16_16: Some(32_768),
            gini_simpson_q16_16: Some(32_768),
            shannon_entropy_q16_16: Some(32_768),
            effective_genomes_q16_16: Some(196_608),
            largest_organism_size: Some(5),
            mean_organism_size_q16_16: Some(4 * 65_536),
            field_totals: vec![],
        }],
        truncated: false,
    };
    analytics.validate().expect("analytics valid");
    let species = build_species_heuristic(
        &lineage.nodes,
        &lineage.events,
        Some(&lineage.snapshot),
        lineage.snapshot.tick,
        Some(&analytics),
        Some(1),
        Language::En,
    );
    assert!(species.available);
    assert_eq!(species.tick, 300);
    assert!(
        species
            .inputs
            .iter()
            .any(|line| line.contains("GetLineage"))
    );
    assert!(
        species
            .caveats
            .iter()
            .any(|line| line.contains("Analytical heuristic"))
    );
    assert!(species.caveats.iter().any(|line| line.contains("HGT")));
    assert!(
        species
            .caveats
            .iter()
            .any(|line| line.contains("No role/species classes"))
    );
    // No prohibited role labels in any cluster/caveat text.
    let all_text = format!("{:?}", species);
    for banned in ["Worker", "Queen", "Predator", "Herbivore", "Soldier"] {
        assert!(!all_text.contains(banned), "banned role label {banned}");
    }
    assert!(
        species
            .analytics_lines
            .iter()
            .any(|line| line.contains("cell_count=9"))
    );
    // Digest 0x30 is shared by L1 and L4 -> one cluster; 0x31/0x32 singles.
    assert_eq!(species.clusters.len(), 3);
    let first = &species.clusters[0];
    assert_eq!(first.cluster_id, 1);
    assert_eq!(first.lineage_ids, vec![1, 4]);
    assert_eq!(first.lineage_count, 2);
    assert!((first.birth_depth_min..=first.birth_depth_max).contains(&2));
    assert_eq!(first.mutation_min, 0);
    assert_eq!(first.mutation_max, 2);
    assert!(first.is_selected);
    assert!(first.label.contains("H-1"));
    // Clusters sorted deterministically by stable cluster_id.
    assert!(
        species
            .clusters
            .windows(2)
            .all(|pair| pair[0].cluster_id < pair[1].cluster_id)
    );

    // Empty nodes => honest Unavailable, never fabricated clusters.
    let unavailable = build_species_heuristic(&[], &[], None, 0, None, None, Language::En);
    assert!(!unavailable.available);
    assert!(unavailable.clusters.is_empty());
    assert!(
        unavailable
            .unavailable_reason
            .unwrap()
            .contains("Unavailable")
    );

    let extinct =
        crate::world_browser::build_extinct_archive(&lineage.nodes, &lineage.events, Language::En);
    assert_eq!(extinct.rows.len(), 1);
    assert_eq!(extinct.rows[0].lineage_id, 3);
    assert_eq!(extinct.rows[0].cell_id, 13);
    assert_eq!(extinct.rows[0].tick, 250);
    assert_eq!(
        extinct.rows[0].genome_digest.as_deref(),
        Some(digest(0x32).to_hex().as_str())
    );
    assert!(
        extinct
            .caveats
            .iter()
            .any(|line| line.contains("session-scoped"))
    );
    assert!(
        extinct
            .caveats
            .iter()
            .any(|line| line.contains("Unavailable"))
    );
    assert!(extinct.state_line.contains("Death events"));

    let empty_extinct =
        crate::world_browser::build_extinct_archive(&lineage.nodes, &[], Language::En);
    assert!(empty_extinct.rows.is_empty());
    assert!(empty_extinct.state_line.contains("empty"));
    assert!(empty_extinct.state_line.contains("does not prove"));
}

#[test]
fn world_browser_state_handles_context_paging_errors_and_preview_views() {
    let mut state = WorldBrowserState::new();
    assert!(!state.observe_context(
        None,
        None,
        None,
        0,
        0,
        SimState::Paused,
        CheckpointSupport::Unavailable("demo".to_owned())
    ));
    let changed = state.observe_context(
        Some(HOST_WORLD_ID),
        Some(HOST_BRANCH_ID),
        Some(0),
        10,
        10,
        SimState::Paused,
        CheckpointSupport::Available {
            directory: "C:/tmp/world".to_owned(),
        },
    );
    assert!(!changed);
    assert!(state.is_available());

    // Branches load defaults selection/filter to the current branch.
    state.mark_request(WbQueryKind::Branches, 1);
    assert!(state.on_v2_reply(1, Ok(V2BridgeResult::Branches(Box::new(golden_branches())))));
    assert_eq!(state.branches_state, WbLoadState::Loaded);
    assert_eq!(state.selected_branch, Some(branch_id(1)));
    assert_eq!(state.branch_filter, Some(branch_id(1)));
    assert_eq!(state.branch_rows(Language::En).len(), 2);
    assert_eq!(state.select_relative_branch(1), Some(branch_id(2)));
    state.select_all_branches();
    assert_eq!(state.branch_filter, None);

    // Lineage load + paging merge (duplicate nodes/events dropped).
    state.mark_request(WbQueryKind::Lineage, 2);
    let mut lineage = golden_lineage();
    lineage.next_cursor = Some(vec![9]);
    assert!(state.on_v2_reply(2, Ok(V2BridgeResult::Lineage(Box::new(lineage.clone())))));
    assert_eq!(state.lineage_state, WbLoadState::Loaded);
    assert_eq!(state.selected_node, Some(1));
    state.mark_request(WbQueryKind::LineageMore, 3);
    let mut page2_valid = LineageViewV1 {
        snapshot: lineage.snapshot.clone(),
        start_lineage_id: None,
        nodes: vec![
            lineage.nodes[0].clone(),
            LineageNodeV1 {
                lineage_id: 5,
                parent_lineage_id: Some(4),
                birth_tick: 260,
                birth_depth: 3,
                genome_digest: digest(0x33),
                mutation_count: 3,
            },
        ],
        events: vec![LineageEventV1 {
            sequence: 6,
            tick: 260,
            payload: LineageEventPayloadV1::Death {
                lineage_id: 4,
                cell_id: 12,
            },
        }],
        next_cursor: None,
    };
    page2_valid.events.push(lineage.events[0].clone());
    page2_valid.validate().ok();
    page2_valid.events.truncate(1);
    page2_valid.validate().expect("page2 valid");
    assert!(state.on_v2_reply(3, Ok(V2BridgeResult::Lineage(Box::new(page2_valid)))));
    assert_eq!(state.lineage_nodes.len(), 5);
    assert_eq!(state.lineage_next_cursor, None);
    assert_eq!(state.lineage_events.len(), 6);
    assert_eq!(state.selected_node, Some(1));
    assert_eq!(state.select_relative_node(1), Some(2));

    // v1 checkpoint list + detail replies.
    let cp = golden_checkpoint_summary(checkpoint_id(0x10));
    state.mark_request(WbQueryKind::CheckpointList, 4);
    let list = CheckpointListV1 {
        branch_id: branch_id(1),
        checkpoints: vec![cp.clone()],
        next_cursor: Some(vec![7]),
    };
    assert!(state.on_query_reply(4, Ok(SimReplyResultV1::Checkpoints(list))));
    assert_eq!(state.branch_checkpoints_state, WbLoadState::Loaded);
    assert_eq!(state.branch_checkpoints.len(), 1);
    assert_eq!(state.branch_checkpoints_next_cursor, Some(vec![7]));
    state.mark_request(WbQueryKind::CheckpointDetail, 5);
    assert!(state.on_query_reply(5, Ok(SimReplyResultV1::Checkpoint(Box::new(cp.clone())))));
    assert_eq!(state.checkpoint_detail_state, WbLoadState::Loaded);
    assert_eq!(state.checkpoint_detail.as_ref(), Some(&cp));

    // Diagnostics, verify and preview replies.
    state.mark_request(WbQueryKind::CatalogSnapshot, 6);
    assert!(state.on_v2_reply(
        6,
        Ok(V2BridgeResult::WorldCatalog(Box::new(golden_catalog())))
    ));
    assert_eq!(state.catalog_state, WbLoadState::Loaded);
    state.mark_request(WbQueryKind::VerifyQuick, 7);
    let report = WorldVerifyReport {
        full: false,
        ok: true,
        objects_checked: 4,
        checkpoints_checked: 2,
        missing_objects: vec![],
        corrupt_objects: vec![],
        catalog_issues: vec![],
        closure_issues: vec![],
    };
    assert!(state.on_v2_reply(7, Ok(V2BridgeResult::WorldVerify(Box::new(report)))));
    assert_eq!(state.verify_view(Language::En).ok, Some(true));

    let import_preview = VgsImportPreview {
        path: "C:/tmp/in.vgs".to_owned(),
        validation_ok: true,
        validation_error: None,
        container_bytes: 3750,
        root_count: 1,
        object_count: 17,
        decompressed_bytes: 9000,
        world_id: Some(world_metadata().world_id),
        schema_versions: vec![1],
        checkpoints: vec![crate::sim_bridge::VgsPreviewCheckpoint {
            checkpoint_id: Some(checkpoint_id(0x10)),
            tick: 60,
            branch_id: Some(branch_id(1)),
            snapshot_schema_version: 1,
            existing: false,
            action: VgsPreviewCheckpointAction::Insert,
        }],
        branches: vec![crate::sim_bridge::VgsPreviewBranch {
            branch_id: branch_id(1),
            name: "imported-main".to_owned(),
            root_checkpoint_id: Some(checkpoint_id(0x10)),
            action: VgsPreviewBranchAction::Create,
            head_would_update: false,
        }],
        collision_policy: ImportCollisionPolicy::FailOnConflict,
        head_policy: ImportHeadPolicy::NeverOverwrite,
        conflicts: vec![],
        would_reject: false,
        would_insert_checkpoints: 1,
        would_skip_checkpoints: 0,
        would_create_branches: 1,
        would_update_heads: 0,
        apply_available: false,
    };
    state.mark_request(WbQueryKind::VgsImportPreview, 8);
    assert!(state.on_v2_reply(
        8,
        Ok(V2BridgeResult::VgsImportPreview(Box::new(import_preview)))
    ));
    let view = state.import_preview_view(Language::En);
    assert!(view.has_preview);
    assert!(!view.apply_available);
    assert!(
        view.lines
            .iter()
            .any(|line| line.value.contains("would be accepted"))
    );
    assert!(view.lines.iter().any(|line| line.value.contains("3750 B")));

    let export_preview = VgsExportPreview {
        output_path: "C:/tmp/out.vgs".to_owned(),
        validation_ok: false,
        errors: vec!["snapshot v2 unsupported".to_owned()],
        root_count: 1,
        object_count: 8,
        roots: vec![VgsPreviewExportRoot {
            checkpoint_id: checkpoint_id(0x10),
            branch_id: branch_id(1),
            tick: 60,
            snapshot_schema_version: 2,
            v1_supported: false,
        }],
        output_exists: true,
        apply_available: false,
    };
    state.mark_request(WbQueryKind::VgsExportPreview, 9);
    assert!(state.on_v2_reply(
        9,
        Ok(V2BridgeResult::VgsExportPreview(Box::new(export_preview)))
    ));
    let export_view = state.export_preview_view(Language::En);
    assert!(!export_view.apply_available);
    assert!(
        export_view
            .lines
            .iter()
            .any(|line| line.value.contains("overwrite"))
    );
    assert!(
        export_view
            .issues
            .iter()
            .any(|line| line.contains("v2 unsupported"))
    );

    // Unsolicited stale request id is ignored.
    assert!(!state.on_v2_reply(999, Ok(V2BridgeResult::Ack)));
    // Error classification: CheckpointUnavailable maps to Unavailable.
    let mut demo = WorldBrowserState::new();
    demo.mark_request(WbQueryKind::Branches, 20);
    assert!(demo.on_v2_reply(
        20,
        Err(V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            retryable: false,
            detail: "demo".to_owned(),
        }))
    ));
    assert_eq!(demo.branches_state, WbLoadState::Unavailable);
    let line = format_wb_error(
        Language::En,
        WbQueryKind::Branches.label_key(),
        demo.branches_error.as_ref().unwrap(),
    );
    assert!(line.contains("unavailable"));
    assert!(line.contains("CheckpointUnavailable"));

    // Context change clears cached data and requests refresh.
    let changed = state.observe_context(
        Some(HOST_WORLD_ID),
        Some(branch_id(2)),
        Some(1),
        300,
        300,
        SimState::Paused,
        CheckpointSupport::Unavailable("lost".to_owned()),
    );
    assert!(changed);
    assert!(state.take_refresh_needed());
    assert!(state.branches_view.is_none());
    assert!(state.lineage_nodes.is_empty());
    assert!(state.catalog_snapshot.is_none());
    assert!(state.import_preview.is_none());

    // Backup policy cycling and input editing.
    let mut draft = WorldBrowserState::new();
    assert_eq!(
        draft.import_collision_policy,
        ImportCollisionPolicy::FailOnConflict
    );
    draft.cycle_collision_policy(true);
    assert_eq!(
        draft.import_collision_policy,
        ImportCollisionPolicy::SkipIdentical
    );
    assert_eq!(draft.import_head_policy, ImportHeadPolicy::NeverOverwrite);
    draft.cycle_head_policy(true);
    assert_eq!(draft.import_head_policy, ImportHeadPolicy::FillEmpty);
    draft.cycle_head_policy(true);
    assert_eq!(draft.import_head_policy, ImportHeadPolicy::ReplaceHead);
    draft.import_path_push('a');
    draft.import_path_push('b');
    draft.import_path_backspace();
    assert_eq!(draft.import_path, "a");
}

#[test]
fn world_browser_i18n_parity_palette_and_keyboard_labels() {
    catalog_parity_report().expect("EN/RU catalog parity");
    for key in [
        "wb.rail",
        "wb.title",
        "wb.tab.catalog",
        "wb.tab.lineage",
        "wb.tab.species",
        "wb.tab.transfer",
        "wb.lineage.edge.vertical",
        "wb.lineage.edge.hgt",
        "wb.lineage.gap.prehost",
        "wb.species.caveat_heuristic",
        "wb.species.extinct_caveat",
        "wb.transfer.apply_unavailable",
        "palette.action.open_world_browser",
    ] {
        for lang in Language::ALL {
            let text = tr(lang, key);
            assert!(!text.contains("⟦missing"), "missing key {key} in {lang:?}");
            assert!(!text.contains("⟦EN fallback"), "RU fallback for {key}");
        }
    }
    let en = tr(Language::En, "wb.title");
    let ru = tr(Language::Ru, "wb.title");
    assert_ne!(en, ru);
    assert!(ru.contains("ВЕТКИ"));

    // World Browser focus labels exist in both languages.
    for focus in WorldBrowserFocus::ALL {
        for lang in Language::ALL {
            let text = tr(lang, focus.label_key());
            assert!(!text.contains("⟦missing"));
        }
    }
    for tab in WorldBrowserTab::ALL {
        for lang in Language::ALL {
            assert!(!tr(lang, tab.label_key()).contains("⟦missing"));
        }
    }

    let layout = UiSession::new(Language::En).layout;
    let context = PaletteContext::new(SimState::Paused, true, false, true, false);
    let entries = build_palette_entries(context, &layout, Language::En);
    let entry = entries
        .iter()
        .find(|entry| entry.id == "settings.world_browser")
        .expect("world browser palette entry");
    assert_eq!(entry.group, PaletteGroup::Settings);
    assert_eq!(entry.shortcut, Some("Ctrl+Shift+B"));
    assert_eq!(entry.action, Some(PaletteAction::OpenWorldBrowser));
    assert!(entry.is_executable());
    assert!(!filter_entries(&entries, "world browser").is_empty());
}

fn wait_v2(bridge: &SimBridge, request_id: u128) -> Result<V2BridgeResult, V2BridgeError> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_v2_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        "v2 reply",
    );
    result.expect("v2 reply captured")
}

fn wait_query_reply(
    bridge: &SimBridge,
    request_id: u128,
    what: &str,
) -> Result<SimReplyResultV1, SimErrorV1> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_query_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        what,
    );
    result.expect("query reply captured")
}

fn wait_checkpoint_reply(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    let mut result = None;
    wait_until(
        || {
            for reply in bridge.take_checkpoint_results() {
                if reply.request_id == request_id {
                    result = Some(reply.result);
                    return true;
                }
            }
            false
        },
        "checkpoint reply",
    );
    result.expect("checkpoint reply captured")
}

fn save_and_commit(bridge: &SimBridge, label: &str) -> CheckpointId {
    let request_id = bridge
        .save_checkpoint(SaveCommandV1 {
            reason: CheckpointReason::Manual,
            label: Some(label.to_owned()),
            pin: true,
        })
        .expect("save queued");
    let queued = match wait_checkpoint_reply(bridge, request_id).expect("save reply") {
        Some(SimReplyResultV1::Job(job)) => job,
        other => panic!("expected Job result, got {other:?}"),
    };
    let job_id: JobId = queued.job_id;
    let mut done: Option<JobStatusV1> = None;
    wait_until(
        || {
            let req = bridge.get_job(job_id).expect("get job queued");
            let SimReplyResultV1::Job(status) =
                wait_query_reply(bridge, req, "get job reply").expect("get job")
            else {
                panic!("expected Job result");
            };
            let terminal = matches!(status.state, JobStateV1::Committed | JobStateV1::Failed);
            done = Some(status);
            terminal
        },
        "job terminal",
    );
    let done = done.expect("job result");
    assert_eq!(done.state, JobStateV1::Committed, "{done:?}");
    done.checkpoint_id.expect("committed checkpoint id")
}

#[test]
fn sim_bridge_world_diagnostics_against_real_host_and_repository() {
    let dir = TestDir::new("diag");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    assert!(bridge.status().checkpoint_support.is_available());
    wait_until(
        || {
            let status = bridge.status();
            status.subscription.is_some()
                && status.branch_id == Some(HOST_BRANCH_ID)
                && status.world_epoch.is_some()
        },
        "subscription",
    );
    bridge.step(2).expect("step queued");
    wait_until(
        || {
            let status = bridge.status();
            status.state == SimState::Paused && status.tick == 2 && !status.pending_any()
        },
        "tick 2",
    );
    let status = bridge.status();
    let snap = SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap(),
        branch_id: status.branch_id.unwrap(),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    };

    // GetOrganism through the new v2 bridge helper (component-derived).
    let cell_id = {
        let response = bridge
            .v2_query_lineage(snap.clone(), None, true, 256, None)
            .expect("lineage queued");
        let lineage = match wait_v2(&bridge, response).expect("lineage reply") {
            V2BridgeResult::Lineage(view) => *view,
            other => panic!("expected Lineage, got {other:?}"),
        };
        lineage
            .events
            .iter()
            .find_map(|event| match &event.payload {
                LineageEventPayloadV1::Birth { cell_id, .. } => Some(*cell_id),
                _ => None,
            })
            .expect("birth cell")
    };
    let organism_req = bridge
        .v2_query_organism(snap.clone(), cell_id, 64, None)
        .expect("organism queued");
    let organism = match wait_v2(&bridge, organism_req).expect("organism reply") {
        V2BridgeResult::Organism(view) => *view,
        other => panic!("expected Organism, got {other:?}"),
    };
    organism.validate().expect("organism valid");
    assert_eq!(organism.anchor_cell_id, cell_id);
    assert!(organism.organism_id <= cell_id);
    assert!(!organism.cell_ids.is_empty());

    // Fresh repository catalog: no world/checkpoints yet.
    let req = bridge.world_catalog_snapshot().expect("catalog queued");
    let before = match wait_v2(&bridge, req).expect("catalog reply") {
        V2BridgeResult::WorldCatalog(snapshot) => *snapshot,
        other => panic!("expected WorldCatalog, got {other:?}"),
    };
    assert!(before.world_id.is_none());
    assert!(before.checkpoints.is_empty());
    assert_eq!(before.usage.checkpoint_count, 0);
    assert_eq!(before.usage.object_count, 0);
    assert_eq!(before.usage.physical_object_bytes, 0);

    // Staged import preview of the golden v1 .vgs fixture against an empty
    // repository: validates and predicts insert, without mutating the catalog.
    let fixture_path = dir.path.join("fixture_checkpoint.vgs");
    std::fs::write(&fixture_path, VGS_FIXTURE).expect("write fixture");
    let req = bridge
        .world_preview_vgs_import(
            fixture_path.display().to_string(),
            ImportCollisionPolicy::FailOnConflict,
            ImportHeadPolicy::NeverOverwrite,
        )
        .expect("import preview queued");
    let preview = match wait_v2(&bridge, req).expect("import preview reply") {
        V2BridgeResult::VgsImportPreview(preview) => *preview,
        other => panic!("expected VgsImportPreview, got {other:?}"),
    };
    assert!(preview.validation_ok, "{preview:?}");
    assert_eq!(preview.container_bytes, VGS_FIXTURE.len() as u64);
    assert_eq!(preview.root_count, 1);
    assert_eq!(preview.object_count, 17);
    assert!(preview.world_id.is_some());
    assert_eq!(preview.schema_versions, vec![1]);
    assert!(!preview.would_reject, "{preview:?}");
    assert_eq!(preview.would_insert_checkpoints, 1);
    assert_eq!(preview.would_create_branches, 1);
    assert!(!preview.apply_available);
    // Preview did not mutate the catalog.
    let req = bridge.world_catalog_snapshot().expect("catalog queued");
    let after = match wait_v2(&bridge, req).expect("catalog reply") {
        V2BridgeResult::WorldCatalog(snapshot) => *snapshot,
        other => panic!("expected WorldCatalog, got {other:?}"),
    };
    assert!(after.world_id.is_none());
    assert!(after.checkpoints.is_empty());

    // Save one checkpoint (pinned), then add a tag via a test-side handle to
    // verify catalog tags/pins projection.
    let checkpoint_id = save_and_commit(&bridge, "wb-save");
    {
        let repo = vitagene_persistence::WorldRepository::open(&dir.path).expect("test repo open");
        repo.add_tag(checkpoint_id, "milestone-2").expect("add tag");
    }
    let req = bridge.world_catalog_snapshot().expect("catalog queued");
    let catalog = match wait_v2(&bridge, req).expect("catalog reply") {
        V2BridgeResult::WorldCatalog(snapshot) => *snapshot,
        other => panic!("expected WorldCatalog, got {other:?}"),
    };
    assert_eq!(catalog.world_id, Some(HOST_WORLD_ID));
    assert_eq!(catalog.checkpoints.len(), 1);
    let row = &catalog.checkpoints[0];
    assert_eq!(row.checkpoint_id, checkpoint_id);
    assert!(row.committed);
    assert!(row.pinned);
    assert!(row.tags.contains(&"milestone-2".to_owned()));
    assert!(row.manifest_ok);
    assert!(
        catalog
            .branches
            .iter()
            .any(|b| b.branch_id == HOST_BRANCH_ID)
    );
    assert!(catalog.usage.physical_bytes > 0);
    assert!(catalog.usage.logical_bytes >= catalog.usage.unique_raw_bytes);
    assert!(catalog.usage.checkpoint_count >= 1);

    // Import preview against the now-populated repository: world mismatch
    // collision rejects under both policies without mutation.
    let req = bridge
        .world_preview_vgs_import(
            fixture_path.display().to_string(),
            ImportCollisionPolicy::SkipIdentical,
            ImportHeadPolicy::FillEmpty,
        )
        .expect("import preview queued");
    let collided = match wait_v2(&bridge, req).expect("import preview reply") {
        V2BridgeResult::VgsImportPreview(preview) => *preview,
        other => panic!("expected VgsImportPreview, got {other:?}"),
    };
    assert!(collided.validation_ok);
    assert!(collided.would_reject);
    assert!(
        collided
            .conflicts
            .iter()
            .any(|c| c.contains("world mismatch"))
    );
    assert!(!collided.apply_available);

    // Missing file => honest validation failure preview, not a transport error.
    let req = bridge
        .world_preview_vgs_import(
            dir.path.join("missing.vgs").display().to_string(),
            ImportCollisionPolicy::FailOnConflict,
            ImportHeadPolicy::NeverOverwrite,
        )
        .expect("import preview queued");
    let missing = match wait_v2(&bridge, req).expect("import preview reply") {
        V2BridgeResult::VgsImportPreview(preview) => *preview,
        other => panic!("expected VgsImportPreview, got {other:?}"),
    };
    assert!(!missing.validation_ok);
    assert!(missing.would_reject);

    // Verify quick + full are read-only diagnostics and succeed.
    let req = bridge.world_verify(false).expect("verify queued");
    let quick = match wait_v2(&bridge, req).expect("verify reply") {
        V2BridgeResult::WorldVerify(report) => *report,
        other => panic!("expected WorldVerify, got {other:?}"),
    };
    assert!(!quick.full);
    assert!(quick.ok, "{quick:?}");
    assert!(quick.checkpoints_checked >= 1);
    let req = bridge.world_verify(true).expect("verify queued");
    let full = match wait_v2(&bridge, req).expect("verify reply") {
        V2BridgeResult::WorldVerify(report) => *report,
        other => panic!("expected WorldVerify, got {other:?}"),
    };
    assert!(full.full);
    assert!(full.ok, "{full:?}");
    assert!(full.objects_checked > 0);

    // Export preview: host checkpoints are v2 snapshots; v1 .vgs export is
    // honestly reported unsupported, output collision detected, no file write.
    let out_path = dir.path.join("export-out.vgs");
    let req = bridge
        .world_preview_vgs_export(vec![checkpoint_id], out_path.display().to_string())
        .expect("export preview queued");
    let export = match wait_v2(&bridge, req).expect("export preview reply") {
        V2BridgeResult::VgsExportPreview(preview) => *preview,
        other => panic!("expected VgsExportPreview, got {other:?}"),
    };
    assert!(!export.apply_available);
    assert_eq!(export.root_count, 1);
    assert!(export.object_count >= 1);
    assert!(export.roots.iter().any(|root| !root.v1_supported));
    assert!(!export.validation_ok);
    assert!(!export.output_exists);
    assert!(!out_path.exists(), "preview must not write a file");
    std::fs::write(&out_path, b"existing").expect("write collision target");
    let req = bridge
        .world_preview_vgs_export(vec![checkpoint_id], out_path.display().to_string())
        .expect("export preview queued");
    let export2 = match wait_v2(&bridge, req).expect("export preview reply") {
        V2BridgeResult::VgsExportPreview(preview) => *preview,
        other => panic!("expected VgsExportPreview, got {other:?}"),
    };
    assert!(export2.output_exists);
    assert_eq!(std::fs::read(&out_path).expect("exists"), b"existing");

    // Demo backend reports honest Unavailable for diagnostics.
    let demo = SimBridge::spawn_demo(2);
    let req = demo.world_catalog_snapshot().expect("demo diag queued");
    let err = match wait_v2(&demo, req) {
        Err(error) => error,
        Ok(other) => panic!("expected unavailable error, got {other:?}"),
    };
    assert_eq!(err.code_name(), "CheckpointUnavailable");
    let req = demo
        .v2_query_branches(snap_like(&demo), 16, None)
        .expect("queued");
    let err = match wait_v2(&demo, req) {
        Err(error) => error,
        Ok(other) => panic!("expected unavailable error, got {other:?}"),
    };
    assert_eq!(err.code_name(), "CheckpointUnavailable");
    assert!(err.is_core(SimErrorCode::CheckpointUnavailable));
}

fn snap_like(bridge: &SimBridge) -> SnapshotRefV1 {
    let status = bridge.status();
    SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap_or(0),
        branch_id: status.branch_id.unwrap_or(HOST_BRANCH_ID),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    }
}

fn open_desktop(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn pump(
    window: &mut TestAppWindow<VitageneDesktop>,
    what: &str,
    mut done: Box<dyn FnMut(&VitageneDesktop) -> bool>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut finished = false;
        window.update(|view, _, cx| {
            view.poll_bridge(Instant::now());
            finished = done(view);
            cx.notify();
        });
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn world_browser_shortcut_palette_render_and_demo_unavailable_states() {
    let (mut app, mut window) = open_desktop(SimBridge::spawn_demo(4));
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        view.on_root_key_down(
            &key_event(
                "b",
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::none()
                },
            ),
            window,
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::WorldBrowser);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Catalog);
        assert_eq!(view.world_browser.focus, WorldBrowserFocus::Tabs);
        // Keyboard tab switching and focus cycling.
        view.world_browser_handle_key(&key_event("2", Modifiers::none()), cx);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Lineage);
        view.world_browser_handle_key(&key_event("3", Modifiers::none()), cx);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Species);
        view.world_browser_handle_key(&key_event("4", Modifiers::none()), cx);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Transfer);
        view.world_browser_handle_key(&key_event("1", Modifiers::none()), cx);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Catalog);
        view.world_browser_handle_key(&key_event("tab", Modifiers::none()), cx);
        assert_eq!(view.world_browser.focus, WorldBrowserFocus::Branches);
        // Text editing in ImportPath focus.
        view.world_browser.focus = WorldBrowserFocus::ImportPath;
        view.world_browser.import_path.clear();
        view.world_browser_handle_key(&key_event("a", Modifiers::none()), cx);
        assert_eq!(view.world_browser.import_path, "a");
        view.world_browser_handle_key(&key_event("backspace", Modifiers::none()), cx);
        assert!(view.world_browser.import_path.is_empty());
        // Policy cycle keys.
        view.world_browser.focus = WorldBrowserFocus::ImportPolicy;
        view.world_browser_handle_key(&key_event("right", Modifiers::none()), cx);
        assert_eq!(
            view.world_browser.import_collision_policy,
            ImportCollisionPolicy::SkipIdentical
        );
        view.world_browser_handle_key(&key_event("h", Modifiers::none()), cx);
        assert_eq!(
            view.world_browser.import_head_policy,
            ImportHeadPolicy::FillEmpty
        );
        view.ui.close_overlay();
        view.invoke_palette_action(PaletteAction::OpenWorldBrowser, cx);
        assert_eq!(view.ui.overlay, Overlay::WorldBrowser);
        cx.notify();
    });
    pump(
        &mut window,
        "demo world browser unavailable",
        Box::new(|view| {
            let wb = &view.world_browser;
            wb.branches_state == WbLoadState::Unavailable
                && wb.lineage_state == WbLoadState::Unavailable
                && wb.analytics_state == WbLoadState::Unavailable
                && wb.catalog_state == WbLoadState::Unavailable
                && matches!(
                    wb.branch_checkpoints_state,
                    WbLoadState::Unavailable | WbLoadState::Error
                )
                && !wb.has_pending_requests()
        }),
    );
    window.update(|view, _, cx| {
        let wb = &view.world_browser;
        assert_eq!(
            wb.branches_error
                .as_ref()
                .map(V2BridgeError::code_name)
                .as_deref(),
            Some("CheckpointUnavailable".to_owned()).as_deref()
        );
        assert!(wb.branches_view.is_none());
        assert!(wb.lineage_nodes.is_empty());
        assert!(wb.catalog_snapshot.is_none());
        assert!(wb.branch_checkpoints.is_empty());
        // Demos never fabricate data; verify/import preview also unavailable.
        view.world_browser_verify_action(false, cx);
        view.world_browser_preview_import_action(cx);
        view.world_browser_preview_export_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "demo verify/import preview unavailable",
        Box::new(|view| {
            view.world_browser.verify_state == WbLoadState::Unavailable
                && view.world_browser.import_preview_state == WbLoadState::Unavailable
                && !view.world_browser.has_pending_requests()
        }),
    );
    for tab in WorldBrowserTab::ALL {
        window.update(|view, _, cx| {
            view.world_browser.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, window, cx| {
        view.on_root_key_down(&key_event("escape", Modifiers::none()), window, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn world_browser_overlay_real_bridge_queries_catalog_and_fork_refresh() {
    let dir = TestDir::new("overlay");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    let (mut app, mut window) = open_desktop(bridge);
    pump(
        &mut window,
        "initial frame",
        Box::new(|view| {
            let status = view.bridge.status();
            status.subscription.is_some() && status.branch_id == Some(HOST_BRANCH_ID)
        }),
    );
    window.update(|view, _, cx| {
        view.open_world_browser(cx);
        assert_eq!(view.ui.overlay, Overlay::WorldBrowser);
        assert!(view.world_browser.is_available());
        view.bridge.step(2).unwrap();
        cx.notify();
    });
    pump(
        &mut window,
        "world browser real queries loaded",
        Box::new(|view| {
            let status = view.bridge.status();
            let wb = &view.world_browser;
            status.state == SimState::Paused
                && status.tick == 2
                && !status.pending_any()
                && wb.branches_state == WbLoadState::Loaded
                && wb.lineage_state == WbLoadState::Loaded
                && matches!(wb.analytics_state, WbLoadState::Loaded | WbLoadState::Empty)
                && wb.catalog_state == WbLoadState::Loaded
                && wb.branch_checkpoints_loaded
                && !wb.has_pending_requests()
        }),
    );
    window.update(|view, _, cx| {
        let wb = &view.world_browser;
        let branches = wb.branches_view.as_ref().expect("branches");
        assert_eq!(branches.world.seed, 42);
        assert_eq!(branches.current_branch_id, HOST_BRANCH_ID);
        assert!(!wb.lineage_nodes.is_empty());
        assert!(!wb.lineage_events.is_empty());
        assert!(
            wb.branch_rows(Language::En)
                .iter()
                .any(|row| row.is_current)
        );
        assert!(wb.catalog_snapshot.is_some());
        // Select a lineage node and request organism context.
        let node_id = wb.lineage_nodes[0].lineage_id;
        view.world_browser_select_node_action(node_id, cx);
        // Quick verify is read-only and succeeds on a fresh repository.
        view.world_browser_verify_action(false, cx);
        // Save a checkpoint through the VIT-80 path while the browser is open.
        view.checkpoints.save_draft.label = "wb-saved".to_owned();
        view.checkpoints_save_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "world browser save + verify loaded",
        Box::new(|view| {
            let wb = &view.world_browser;
            wb.verify_state == WbLoadState::Loaded
                && matches!(
                    view.checkpoints.last_action,
                    crate::checkpoints::LastCheckpointAction::Saved { .. }
                )
                && !view.checkpoints.checkpoints.is_empty()
                && !wb.has_pending_requests()
        }),
    );
    // Refresh (F5) and wait for catalog + protocol checkpoint list to include
    // the saved checkpoint.
    window.update(|view, _, cx| {
        view.world_browser_refresh_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "world browser refreshed after save",
        Box::new(|view| {
            let wb = &view.world_browser;
            wb.catalog_state == WbLoadState::Loaded
                && wb
                    .catalog_snapshot
                    .as_ref()
                    .is_some_and(|snapshot| !snapshot.checkpoints.is_empty())
                && !wb.branch_checkpoints.is_empty()
                && !wb.has_pending_requests()
        }),
    );
    let checkpoint_id = window.update(|view, _, cx| {
        let catalog = view
            .world_browser
            .catalog_snapshot
            .as_ref()
            .expect("catalog");
        let id = catalog.checkpoints[0].checkpoint_id;
        view.world_browser_select_checkpoint_action(id, cx);
        view.world_browser.tab = WorldBrowserTab::Transfer;
        view.world_browser.export_path = dir.path.join("wb-out.vgs").display().to_string();
        view.world_browser_preview_export_action(cx);
        cx.notify();
        id
    });
    pump(
        &mut window,
        "world browser checkpoint detail + export preview",
        Box::new(move |view| {
            let wb = &view.world_browser;
            wb.checkpoint_detail_state == WbLoadState::Loaded
                && wb
                    .checkpoint_detail
                    .as_ref()
                    .is_some_and(|detail| detail.checkpoint_id == checkpoint_id)
                && wb.export_preview_state == WbLoadState::Loaded
                && !wb.has_pending_requests()
        }),
    );
    window.update(|view, _, cx| {
        let export = view
            .world_browser
            .export_preview
            .as_ref()
            .expect("export preview");
        assert!(!export.apply_available);
        assert_eq!(export.root_count, 1);
        assert!(!dir.path.join("wb-out.vgs").exists());
        // Render every tab with real populated data.
        for tab in WorldBrowserTab::ALL {
            view.world_browser.tab = tab;
            cx.notify();
        }
        cx.notify();
    });
    for tab in WorldBrowserTab::ALL {
        window.update(|view, _, cx| {
            view.world_browser.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    // Fork via the existing VIT-80 flow and confirm the World Browser sees the
    // new branch on its next refresh (request_refresh hooked on Forked).
    window.update(|view, _, cx| {
        view.checkpoints.branch_name_input = "wb-fork".to_owned();
        view.checkpoints.select_checkpoint(checkpoint_id);
        view.checkpoints_fork_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "fork completed",
        Box::new(|view| {
            matches!(
                view.checkpoints.last_action,
                crate::checkpoints::LastCheckpointAction::Forked { .. }
            ) && view.world_browser.branches_state == WbLoadState::Loaded
        }),
    );
    window.update(|view, _, cx| {
        view.world_browser_refresh_action(cx);
        cx.notify();
    });
    pump(
        &mut window,
        "world browser branches reflect fork",
        Box::new(|view| {
            let wb = &view.world_browser;
            wb.branches_state == WbLoadState::Loaded
                && wb
                    .branches_view
                    .as_ref()
                    .is_some_and(|view| view.branches.len() >= 2)
                && !wb.has_pending_requests()
        }),
    );
    window.update(|view, _, cx| {
        assert!(
            view.world_browser
                .branches_view
                .as_ref()
                .unwrap()
                .branches
                .len()
                >= 2
        );
        view.close_overlay(cx);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

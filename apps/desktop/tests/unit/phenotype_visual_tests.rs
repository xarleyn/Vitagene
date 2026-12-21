//! Desktop phenotype UI/rendering tests (VIT-84).

use super::*;

use gpui::{Bounds, Pixels, TestApp, TestAppContext, TestAppWindow, VisualTestContext};
use vitagene_protocol::Digest;
use vitagene_protocol::sim::{GenomeRefV1, SimFrameV1, SimState, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    CellPhenotypeSlotV1, GenomeSlotV1, PhenotypeResultV1, PhenotypeSlotV1, PhenotypeTableV1,
    VISUAL_PHENOTYPE_PALETTE_VERSION, VISUAL_PHENOTYPE_SCHEMA_VERSION, VisualPhenotypeV1,
    visual_phenotype_color_index,
};
use vitagene_render::{
    Camera, CellColorMode, CellWallShape, PhenotypeLoci, PhenotypeShapeDetail, PhenotypeVisual,
    RenderCell, ViewSize, WorldSnapshot,
};

use crate::demo_world::DemoWorld;
use crate::localize;
use crate::phenotype_view::{
    PhenotypeBlockModel, PhenotypeBlockSource, PhenotypeTableIndex, decode_genome,
    phenotype_visual_from_dto,
};

const PHN1_ASM: &str = "NONCODING PHN1 WARM 0.5 COOL 0.25 DARK 0.125 SAT 0.75 WALL 0.5 WAVINESS 0.25 SHAPE Lobed PARAM 2\nGENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";
const PLAIN_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";

fn demo_world() -> DemoWorld {
    DemoWorld::new(4)
}

fn open_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn inject_frame(
    view: &mut VitageneDesktop,
    world: &DemoWorld,
    frame_id: u64,
    tick: u64,
    revision: u64,
) -> Arc<SimFrameV1> {
    let frame = Arc::new(world.build_frame(frame_id, tick, revision, SimState::Paused, 1, 1));
    view.accept_delivery(
        FrameDelivery {
            frame: Arc::clone(&frame),
            gap: None,
        },
        false,
        Instant::now(),
    );
    frame
}

fn snapshot_ref(frame: &SimFrameV1) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: frame.tick,
        revision: frame.revision,
        snapshot_token: None,
    }
}

fn phenotype_dto() -> VisualPhenotypeV1 {
    VisualPhenotypeV1 {
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        rgb8: [200, 120, 80],
        wall_thickness_q16: 32_768,
        wall_waviness_q16: 16_384,
        shape_class: 2,
        shape_param_q16: 8_192,
        phenotype_digest: [0xAA; 32],
    }
}

fn phenotype_table(frame: &SimFrameV1, dto: &VisualPhenotypeV1) -> PhenotypeTableV1 {
    let genome = GenomeRefV1::new(1, Digest::from_bytes([0x11; 32]));
    PhenotypeTableV1 {
        snapshot: snapshot_ref(frame),
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        palette: vec![PhenotypeSlotV1 {
            slot: 0,
            color_index: visual_phenotype_color_index(dto.rgb8),
            phenotype: *dto,
        }],
        genomes: vec![GenomeSlotV1 { slot: 0, genome }],
        cells: frame
            .cells
            .iter()
            .map(|cell| CellPhenotypeSlotV1 {
                cell_id: cell.cell_id,
                genome_slot: 0,
                phenotype_slot: 0,
            })
            .collect(),
    }
}

#[test]
fn phenotype_block_decodes_phn1_and_reports_honest_default() {
    let assembled = vitagene_genome_lab::assemble(PHN1_ASM).expect("PHN1 assembly");
    let model = PhenotypeBlockModel::from_genome(&assembled.genome);
    assert_eq!(model.source, PhenotypeBlockSource::DecodedGenome);
    assert!(model.cassette_present);
    let loci = model.loci.expect("loci decoded");
    assert_eq!(loci.pigment_warm, 32_768);
    assert_eq!(loci.pigment_cool, 16_384);
    assert_eq!(loci.pigment_dark, 8_192);
    assert_eq!(loci.pigment_sat, 49_152);
    assert_eq!(loci.shape(), CellWallShape::Lobed);
    assert_eq!(loci.shape_param, 2);
    let hex = model.cassette_hex.expect("cassette hex");
    assert_eq!(hex.len(), 46, "23-byte PHN1 cassette hex");
    assert!(hex.starts_with("50484E31"));
    assert_eq!(model.visual.shape(), CellWallShape::Lobed);
    assert_eq!(model.digest, Some(assembled.genome.phenotype_digest()));

    // Genome without PHN1 -> honest neutral default, never a fabricated cassette.
    let plain = vitagene_genome_lab::assemble(PLAIN_ASM).expect("plain assembly");
    let default_model = PhenotypeBlockModel::from_genome(&plain.genome);
    assert_eq!(
        default_model.source,
        PhenotypeBlockSource::DefaultNoCassette
    );
    assert!(!default_model.cassette_present);
    assert!(default_model.cassette_hex.is_none());
    assert_eq!(default_model.visual.shape(), CellWallShape::Round);
    assert_eq!(default_model.visual.rgb8, [128, 128, 128]);
    assert_eq!(
        default_model.loci.unwrap().pigment_warm,
        0,
        "default loci are zero"
    );

    // DTO conversion carries palette version, rgb and digest into render data.
    let dto = phenotype_dto();
    let visual: PhenotypeVisual = phenotype_visual_from_dto(&dto);
    assert_eq!(visual.palette_version, 1);
    assert_eq!(visual.rgb8, dto.rgb8);
    assert_eq!(visual.shape(), CellWallShape::Lobed);
    assert_eq!(visual.phenotype_digest, Some(dto.phenotype_digest));
}

#[test]
fn natural_mode_queries_apply_to_viewframe_and_inspector_block() {
    let (mut app, mut window) = open_desktop();
    let world = demo_world();
    window.update(|view, _window, cx| {
        let frame = inject_frame(view, &world, 1, 0, 0);
        let cell_id = frame.cells[0].cell_id;
        let dto = phenotype_dto();

        // Mode button id, localized labels and EN/RU parity.
        assert_eq!(
            VitageneDesktop::color_mode_button_id(CellColorMode::PhenotypeNatural),
            "color-mode-phenotype"
        );
        let en_desc =
            localize::cell_color_mode_description(Language::En, CellColorMode::PhenotypeNatural);
        let ru_desc =
            localize::cell_color_mode_description(Language::Ru, CellColorMode::PhenotypeNatural);
        assert_ne!(en_desc, ru_desc);
        assert!(!ru_desc.contains("⟦missing:"));
        assert_ne!(
            localize::cell_wall_shape_label(Language::En, CellWallShape::Rod),
            localize::cell_wall_shape_label(Language::Ru, CellWallShape::Rod)
        );
        assert_eq!(
            crate::command_palette::visual_mode_id(CellColorMode::PhenotypeNatural),
            "phenotype_natural"
        );
        crate::i18n::catalog_parity_report().expect("EN/RU catalog parity");

        view.set_color_mode(CellColorMode::PhenotypeNatural, cx);
        assert_eq!(view.color_mode, CellColorMode::PhenotypeNatural);
        assert_eq!(
            view.shared.borrow().color_mode,
            CellColorMode::PhenotypeNatural
        );

        // Simulate the worker reply for GetPhenotypeTable.
        let table = phenotype_table(&frame, &dto);
        view.phenotype_ui.table_request = Some(77);
        view.handle_phenotype_table_reply(V2Reply {
            request_id: 77,
            result: Ok(V2BridgeResult::PhenotypeTable(Box::new(table))),
        });
        assert!(view.phenotype_ui.table_request.is_none());
        assert_eq!(
            view.phenotype_ui
                .table
                .as_ref()
                .and_then(|table| table.visual_for(cell_id)),
            Some(phenotype_visual_from_dto(&dto))
        );
        let current_cell = view
            .frames
            .current_snapshot
            .cells
            .iter()
            .find(|cell| cell.id == cell_id)
            .expect("cell in snapshot");
        assert!(current_cell.phenotype.is_some());

        // Selected cell: GetPhenotype DTO drives the inspector block and the
        // phenotype style colour.
        view.select_cell(cell_id);
        let snapshot = snapshot_ref(&frame);
        let result = PhenotypeResultV1 {
            snapshot,
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x11; 32])),
            cell_id: Some(cell_id),
            cassette_present: true,
            phenotype: dto,
        };
        view.phenotype_ui.selected_cell = Some(cell_id);
        view.phenotype_ui.selected = Some(result.clone());
        let hud = view.hud();
        let style = hud.selected_visual.as_ref().expect("selected visual");
        assert_eq!(style.mode, CellColorMode::PhenotypeNatural);
        assert!(style.available);
        assert_eq!(style.color, phenotype_visual_from_dto(&dto).color());
        assert_eq!(style.palette_version, 1);
        assert!(style.label.contains("PHENOTYPE RGB(200,120,80)"));
        let block = hud.selected_phenotype.as_ref().expect("phenotype block");
        assert_eq!(block.source, PhenotypeBlockSource::Protocol);
        assert!(block.cassette_present);
        assert_eq!(block.digest, Some([0xAA; 32]));
        assert_eq!(block.visual.rgb8, [200, 120, 80]);
    });
    // Draw the viewport + inspector with natural mode and shapes/thickness.
    window.draw();
    window.update(|view, _window, _cx| {
        let frame = view.shared.borrow().frame.clone().expect("view frame");
        assert_eq!(frame.phenotype_palette_version, Some(1));
        assert!(frame.cells.iter().all(|cell| cell.phenotype.is_some()));
        for cell in &frame.cells {
            let phenotype = cell.phenotype.as_ref().unwrap();
            assert!(
                phenotype.wall_stroke_px().is_some()
                    || phenotype.detail == vitagene_render::PhenotypeShapeDetail::Flat
                    || cell.screen_radius < vitagene_render::LOD_MIN_SHAPE_PX
            );
            assert!(!cell.phenotype_boundary().unwrap().is_empty());
        }
    });
    close_desktop(&mut app, window);
}

fn deliver_phenotypes(view: &mut VitageneDesktop, frame: &SimFrameV1, request_id: u128) {
    let table = phenotype_table(frame, &phenotype_dto());
    table.validate().unwrap();
    view.phenotype_ui.table_request = Some(request_id);
    view.handle_phenotype_table_reply(V2Reply {
        request_id,
        result: Ok(V2BridgeResult::PhenotypeTable(Box::new(table))),
    });
}

#[test]
fn phenotype_legend_only_counts_mapped_cells_in_the_current_frame() {
    let (mut app, mut window) = open_desktop();
    window.update(|view, _, _| {
        let world = demo_world();
        inject_frame(view, &world, 1, 7, 10);
        let previous = Arc::clone(&view.frames.previous_snapshot);
        // LatestVisual can see a birth one tick before the viewport.
        let future = DemoWorld::new(5).build_frame(2, 8, 11, SimState::Running, 1, 1);
        deliver_phenotypes(view, &future, 11);
        assert_eq!(view.hud().phenotype_table_mapped, 4);
        assert!(view.phenotype_legend_line(Language::Ru).contains('4'));
        assert!(Arc::ptr_eq(&previous, &view.frames.previous_snapshot));
        assert!(previous.cells.iter().all(|cell| cell.phenotype.is_none()));

        inject_frame(view, &DemoWorld::new(5), 2, 8, 11);
        assert_eq!(view.hud().phenotype_table_mapped, 5);
        assert!(
            view.frames
                .current_snapshot
                .cells
                .iter()
                .all(|cell| cell.phenotype.is_some())
        );
        // The same lookup must stop counting a death before the next query.
        inject_frame(view, &world, 3, 9, 12);
        assert_eq!(view.hud().phenotype_table_mapped, 4);
        assert_eq!(view.phenotype_ui.table.as_ref().unwrap().cells.len(), 4);
        assert_eq!(view.frames.previous_snapshot.cells.len(), 5);
        assert!(
            view.frames
                .previous_snapshot
                .cells
                .iter()
                .all(|cell| cell.phenotype.is_some())
        );
    });
    close_desktop(&mut app, window);
}

#[test]
fn phenotype_table_cannot_cross_an_edit_late_reply_or_epoch_change() {
    let (mut app, mut window) = open_desktop();
    window.update(|view, _, _| {
        let world = demo_world();
        let original = inject_frame(view, &world, 1, 7, 10);
        deliver_phenotypes(view, &original, 21);
        view.phenotype_ui.table_request = Some(22);
        view.phenotype_ui.selected_cell = Some(original.cells[0].cell_id);
        view.phenotype_ui.selected_request = Some(23);
        let edited = inject_frame(view, &world, 2, 7, 11);
        assert_eq!(view.hud().phenotype_table_mapped, 0);
        assert!(view.phenotype_ui.table_request.is_none());
        assert!(view.phenotype_ui.selected_request.is_none());
        assert!(
            view.frames
                .current_snapshot
                .cells
                .iter()
                .all(|cell| cell.phenotype.is_none())
        );
        // Reject stale data even when paired with the current request id.
        deliver_phenotypes(view, &original, 24);
        assert_eq!(view.hud().phenotype_table_mapped, 0);
        deliver_phenotypes(view, &edited, 25);
        assert_eq!(view.hud().phenotype_table_mapped, 4);
        let jumped = inject_frame(view, &world, 3, 10, 15);
        assert_eq!(view.hud().phenotype_table_mapped, 0);
        deliver_phenotypes(view, &jumped, 26);
        let mut restored = world.build_frame(4, 10, 15, SimState::Paused, 1, 1);
        restored.world_epoch += 1;
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::new(restored),
                gap: None,
            },
            false,
            Instant::now(),
        );
        deliver_phenotypes(view, &jumped, 27);
        assert_eq!(view.hud().phenotype_table_mapped, 0);
    });
    close_desktop(&mut app, window);
}

#[test]
fn genome_lab_editor_renders_phenotype_block_and_default_notice() {
    let (mut app, mut window) = open_desktop();
    window.update(|view, _window, _cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab.set_tab(GenomeLabTab::Editor);
        view.ui.genome_editor_tab = GenomeLabTab::Editor;
        let assembled = vitagene_genome_lab::assemble(PHN1_ASM).expect("PHN1 assembly");
        let genome_ref =
            GenomeRefV1::new(assembled.isa_version, Digest::from_bytes(assembled.digest));
        view.genome_lab
            .load_genome(Some(genome_ref), &assembled.bytes)
            .expect("load PHN1 genome")
            .expect("new draft");
        assert!(
            view.genome_lab
                .compiled()
                .is_some_and(|compiled| decode_genome(&compiled.genome).cassette_present)
        );
        let model = PhenotypeBlockModel::from_genome(&assembled.genome);
        assert_eq!(model.visual.shape(), CellWallShape::Lobed);
    });
    window.draw();
    window.update(|view, _window, _cx| {
        // Loading the plain genome switches the Genome Lab block to the honest
        // default notice (no PHN1 cassette).
        let plain = vitagene_genome_lab::assemble(PLAIN_ASM).expect("plain assembly");
        let genome_ref = GenomeRefV1::new(plain.isa_version, Digest::from_bytes(plain.digest));
        view.genome_lab
            .load_genome(Some(genome_ref), &plain.bytes)
            .expect("load plain genome");
        let compiled = view.genome_lab.compiled().expect("compiled draft");
        let model = PhenotypeBlockModel::from_genome(&compiled.genome);
        assert_eq!(model.source, PhenotypeBlockSource::DefaultNoCassette);
        assert_eq!(model.visual.shape(), CellWallShape::Round);
        assert!(model.cassette_hex.is_none());
    });
    window.draw();
    close_desktop(&mut app, window);
}

#[test]
fn viewport_draws_five_shapes_with_wall_stroke_in_natural_mode() {
    let (mut app, mut window) = open_desktop();
    let world = demo_world();
    window.update(|view, _window, cx| {
        let frame = inject_frame(view, &world, 1, 0, 0);
        view.set_color_mode(CellColorMode::PhenotypeNatural, cx);
        let mut snapshot = WorldSnapshot::new(frame.tick);
        for shape_class in 0..5_u8 {
            let loci = PhenotypeLoci {
                pigment_warm: 40_000,
                pigment_cool: 20_000,
                pigment_dark: 8_000,
                pigment_sat: 50_000,
                wall_thickness: 40_000,
                wall_waviness: 32_768,
                shape_class,
                shape_param: 1,
            };
            snapshot.cells.push(
                RenderCell::from_world(
                    u64::from(shape_class) + 1,
                    (f32::from(shape_class) - 2.0) * 40.0,
                    0.0,
                    20.0,
                    0,
                    0.5,
                )
                .with_phenotype(Some(PhenotypeVisual::from_loci(&loci)))
                .with_orientation_rad(0.4),
            );
        }
        view.frames.current_snapshot = Arc::new(snapshot.clone());
        view.frames.previous_snapshot = Arc::new(snapshot);
        let mut shared = view.shared.borrow_mut();
        shared.has_bounds = true;
        shared.view_size = ViewSize::new(800.0, 600.0);
        shared.camera = Camera::new(0.0, 0.0, 2.0);
        shared.camera_fitted = true;
        shared.frame = None;
    });
    window.draw();
    window.update(|view, _window, _cx| {
        let frame = view.shared.borrow().frame.clone().expect("view frame");
        assert_eq!(frame.phenotype_palette_version, Some(1));
        assert_eq!(frame.cells.len(), 5);
        let mut shapes = Vec::new();
        for cell in &frame.cells {
            let phenotype = cell.phenotype.as_ref().expect("phenotype");
            assert_eq!(phenotype.detail, PhenotypeShapeDetail::Full);
            assert!(phenotype.wall_stroke_px().is_some());
            assert!(!cell.phenotype_boundary().unwrap().is_empty());
            shapes.push(phenotype.shape_class);
        }
        shapes.sort_unstable();
        assert_eq!(shapes, vec![0, 1, 2, 3, 4]);
    });
    close_desktop(&mut app, window);
}

#[test]
fn reference_visuals_cover_all_archetypes_with_unique_digests() {
    let entries = crate::reference_visuals::reference_visuals();
    assert_eq!(
        entries.len(),
        vitagene_scheduler::host::REFERENCE_GENOMES.len()
    );
    let digests: std::collections::BTreeSet<[u8; 32]> =
        entries.iter().map(|entry| entry.digest).collect();
    assert_eq!(digests.len(), entries.len());
    let shapes: std::collections::BTreeSet<CellWallShape> =
        entries.iter().map(|entry| entry.visual.shape()).collect();
    assert_eq!(shapes.len(), 5, "all five membrane shapes are represented");
    for entry in entries {
        let found =
            crate::reference_visuals::reference_visual_for_digest(&entry.digest).expect("lookup");
        assert_eq!(found.name, entry.name);
        assert!(found.visual.phenotype_digest.is_some());
    }
    let names: Vec<&str> = entries.iter().map(|entry| entry.name).collect();
    assert!(names.contains(&"g0_phototroph"));
    assert!(names.contains(&"g10_stalker"));
    assert!(names.contains(&"g13_reef"));
}

#[test]
fn phenotype_table_index_maps_cells_and_is_deterministic() {
    let world = demo_world();
    let frame = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    let dto = phenotype_dto();
    let table = phenotype_table(&frame, &dto);
    table.validate().expect("valid table");
    let index = PhenotypeTableIndex::from_table(&table);
    assert_eq!(index.palette_version, 1);
    assert!(index.matches_snapshot(&frame));
    for cell in &frame.cells {
        assert_eq!(
            index.visual_for(cell.cell_id),
            Some(phenotype_visual_from_dto(&dto))
        );
    }
    let repeated = PhenotypeTableIndex::from_table(&table);
    assert_eq!(repeated.cells.len(), index.cells.len());
    assert_eq!(
        repeated.visual_for(frame.cells[0].cell_id),
        index.visual_for(frame.cells[0].cell_id)
    );

    // Selected phenotype block from local VGEN bytes works without a DTO.
    let assembled = vitagene_genome_lab::assemble(PHN1_ASM).expect("PHN1 assembly");
    let block = PhenotypeBlockModel::from_genome_bytes(&assembled.bytes).expect("decoded genome");
    assert!(block.cassette_present);
    assert_eq!(block.cassette_hex.unwrap().len(), 46);
}

fn draw_visual(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn debug_rect(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"))
}

fn left(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.x.as_f32()
}

fn right(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.x.as_f32() + bounds.size.width.as_f32()
}

fn width(bounds: &Bounds<Pixels>) -> f32 {
    bounds.size.width.as_f32()
}

fn height(bounds: &Bounds<Pixels>) -> f32 {
    bounds.size.height.as_f32()
}

#[test]
fn phenotype_digest_short_and_full_formatting() {
    use crate::phenotype_ui::{
        PHENOTYPE_DIGEST_SHORT_CHARS, phenotype_full_digest, phenotype_short_digest,
    };
    let digest = [0xAB; 32];
    let short = phenotype_short_digest(&digest);
    let full = phenotype_full_digest(&digest);
    assert_eq!(short.len(), PHENOTYPE_DIGEST_SHORT_CHARS);
    assert_eq!(short, "ABABABAB");
    assert_eq!(full.len(), 64);
    assert_eq!(full, "AB".repeat(32));
    assert!(full.starts_with(&short));
    let other = phenotype_short_digest(&[0x01; 32]);
    assert_eq!(other, "01010101");
    assert_ne!(short, other);
}

#[gpui::test]
async fn genome_lab_compact_phenotype_inspector_preview_digest_copy_and_details(
    cx: &mut TestAppContext,
) {
    use crate::phenotype_ui::{phenotype_full_digest, phenotype_short_digest};

    let (view, window_cx) = cx.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    let assembled = vitagene_genome_lab::assemble(PHN1_ASM).expect("PHN1 assembly");
    let digest = assembled.genome.phenotype_digest();
    let short = phenotype_short_digest(&digest);
    let full = phenotype_full_digest(&digest);
    let genome_ref = GenomeRefV1::new(assembled.isa_version, Digest::from_bytes(assembled.digest));
    view.update(window_cx, |view, cx| {
        view.genome_lab
            .load_genome(Some(genome_ref), &assembled.bytes)
            .expect("load PHN1 genome")
            .expect("new draft");
        view.ui.open_overlay(Overlay::GenomeLab);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window_cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(1200.0)));
    window_cx.run_until_parked();
    window_cx.simulate_accessibility_activation();
    draw_visual(window_cx);

    let pane = debug_rect(window_cx, "lab-workspace-inspector");
    let inspector = debug_rect(window_cx, "lab-phenotype-inspector");
    assert!(left(&inspector) >= left(&pane) - 0.5);
    assert!(right(&inspector) <= right(&pane) + 0.5);
    assert!(width(&inspector) <= 310.0);

    // Live 64 px preview and colour swatch are present and compact.
    let preview = debug_rect(window_cx, "lab-phenotype-preview");
    assert!((width(&preview) - 64.0).abs() <= 1.0);
    assert!((height(&preview) - 64.0).abs() <= 1.0);
    let swatch = debug_rect(window_cx, "lab-phenotype-swatch");
    assert!(width(&swatch) >= 22.0);
    assert!(right(&swatch) <= right(&inspector) + 0.5);

    // Fixed ~112 px key column with the value adjacent (not stretched across
    // the pane); long text keeps the full value in its tooltip/label.
    let label = debug_rect(window_cx, "lab-phenotype-thickness:label");
    let root = debug_rect(window_cx, "lab-phenotype-thickness:root");
    let value = debug_rect(window_cx, "lab-phenotype-thickness:value");
    assert!((width(&label) - 112.0).abs() <= 1.0);
    assert!(width(&root) <= width(&pane));
    assert!(left(&value) - right(&label) <= 12.0);
    assert!(left(&value) >= right(&label) - 0.5);
    assert!(
        debug_rect(window_cx, "lab-phenotype-pigments:root")
            .size
            .width
            .as_f32()
            <= width(&pane)
    );

    // Digest row shows the 8-char short form while AccessKit carries the full
    // canonical digest; Copy writes the full digest to the clipboard.
    assert_eq!(short.len(), 8);
    let digest_row = debug_rect(window_cx, "lab-phenotype-digest-short");
    assert!(left(&digest_row) >= left(&inspector));
    assert!(right(&digest_row) <= right(&inspector) + 0.5);
    let tree_json = window_cx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .expect("GPUI accessibility tree")
    });
    let tree: gpui::private::serde_json::Value =
        gpui::private::serde_json::from_str(&tree_json).expect("valid a11y JSON");
    let nodes = tree["nodes"].as_object().expect("a11y nodes");
    let find_node = |needle: &str| {
        nodes
            .values()
            .find(|node| {
                node["element_id"]
                    .as_str()
                    .is_some_and(|element_id| element_id.contains(needle))
            })
            .unwrap_or_else(|| panic!("missing a11y node containing {needle}"))
    };
    let digest_node = find_node("lab-phenotype-digest-value");
    assert_eq!(digest_node["aria"]["label"].as_str(), Some(full.as_str()));
    let copy_node = find_node("lab-phenotype-copy-digest");
    assert_eq!(copy_node["aria"]["role"].as_str(), Some("Button"));
    assert!(
        copy_node["aria"]["label"]
            .as_str()
            .is_some_and(|label| label.contains(&full)),
        "copy aria label must include full digest"
    );

    let copy = debug_rect(window_cx, "lab-phenotype-copy-digest");
    assert!(height(&copy) >= 24.0);
    window_cx.simulate_click(copy.center(), gpui::Modifiers::none());
    draw_visual(window_cx);
    let clipboard = window_cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert_eq!(clipboard, full, "Copy must copy the full 64-char digest");
    view.update(window_cx, |view, _| {
        assert_eq!(view.lab_editor.phenotype_digest_copied, Some(digest));
    });

    // Details accordion starts collapsed and reveals raw fields/caveats when
    // activated (keyboard/mouse via InspectorSection button semantics).
    assert!(
        window_cx
            .debug_bounds("lab-phenotype-detail-source:root")
            .is_none()
    );
    let details_header = debug_rect(window_cx, "lab-phenotype-details:header");
    assert!(height(&details_header) >= 24.0);
    assert!(
        window_cx
            .debug_bounds("lab-phenotype-details:info")
            .is_some()
    );
    window_cx.simulate_click(details_header.center(), gpui::Modifiers::none());
    draw_visual(window_cx);
    view.update(window_cx, |view, _| {
        assert!(view.lab_editor.phenotype_details_open);
    });
    let detail_source = debug_rect(window_cx, "lab-phenotype-detail-source:root");
    assert!(right(&detail_source) <= right(&pane) + 0.5);
    assert!(
        window_cx
            .debug_bounds("lab-phenotype-detail-cassette:root")
            .is_some()
    );
    let details_header = debug_rect(window_cx, "lab-phenotype-details:header");
    window_cx.simulate_click(details_header.center(), gpui::Modifiers::none());
    draw_visual(window_cx);
    view.update(window_cx, |view, _| {
        assert!(!view.lab_editor.phenotype_details_open);
    });
    assert!(
        window_cx
            .debug_bounds("lab-phenotype-detail-source:root")
            .is_none()
    );

    // Plain genome without PHN1 keeps an honest neutral default preview/state.
    let plain = vitagene_genome_lab::assemble(PLAIN_ASM).expect("plain assembly");
    let plain_ref = GenomeRefV1::new(plain.isa_version, Digest::from_bytes(plain.digest));
    view.update(window_cx, |view, cx| {
        view.genome_lab
            .load_genome(Some(plain_ref), &plain.bytes)
            .expect("load plain genome")
            .expect("new draft");
        view.sync_lab_editor(cx);
        cx.notify();
    });
    draw_visual(window_cx);
    let preview = debug_rect(window_cx, "lab-phenotype-preview");
    assert!((width(&preview) - 64.0).abs() <= 1.0);
    let plain_model = PhenotypeBlockModel::from_genome(&plain.genome);
    assert_eq!(plain_model.source, PhenotypeBlockSource::DefaultNoCassette);
    assert!(!plain_model.cassette_present);
    let details_header = debug_rect(window_cx, "lab-phenotype-details:header");
    window_cx.simulate_click(details_header.center(), gpui::Modifiers::none());
    draw_visual(window_cx);
    assert!(
        window_cx
            .debug_bounds("lab-phenotype-detail-cassette:root")
            .is_some()
    );
}

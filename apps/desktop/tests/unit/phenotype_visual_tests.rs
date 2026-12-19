//! Desktop phenotype UI/rendering tests (VIT-84).

use super::*;

use gpui::{TestApp, TestAppWindow};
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

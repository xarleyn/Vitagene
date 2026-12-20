use crate::*;
use vitagene_protocol::Digest;
use vitagene_protocol::sim_v2_queries::{
    PhenotypeResultV1, VISUAL_PHENOTYPE_PALETTE_VERSION, VISUAL_PHENOTYPE_SCHEMA_VERSION,
    VisualPhenotypeV1,
};

fn phenotype(snapshot: SnapshotRefV1, cell_id: u64, pigment: u8) -> PhenotypeResultV1 {
    PhenotypeResultV1 {
        snapshot,
        genome: GenomeRefV1::new(1, Digest::from_bytes([pigment; 32])),
        cell_id: Some(cell_id),
        cassette_present: true,
        phenotype: VisualPhenotypeV1 {
            schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
            palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
            rgb8: [pigment, 100, 100],
            wall_thickness_q16: 0,
            wall_waviness_q16: 0,
            shape_class: 0,
            shape_param_q16: 0,
            phenotype_digest: [pigment; 32],
        },
    }
}

#[test]
fn conjugation_retires_cached_and_pending_phenotypes_for_the_same_cell() {
    let mut app = gpui::TestApp::new();
    let mut window = app.open_window(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(1))
    });
    window.update(|rt, _, _| {
        let frame = demo_world::DemoWorld::new(1).build_frame(1, 0, 0, SimState::Paused, 1, 1);
        let cell = frame.cells[0].cell_id;
        let refresh = |rt: &mut DesktopRuntime, tick, pigment| {
            let snapshot = SnapshotRefV1 {
                world_epoch: frame.world_epoch,
                branch_id: frame.branch_id,
                tick,
                revision: tick,
                snapshot_token: None,
            };
            let result = phenotype(snapshot.clone(), cell, pigment);
            rt.request_genome_view(&result.genome);
            rt.request_selected_phenotype(snapshot, cell);
            result
        };
        let reply = |rt: &mut DesktopRuntime, request_id, result| {
            rt.handle_v2_reply(
                V2Reply {
                    request_id,
                    result: Ok(V2BridgeResult::Phenotype(Box::new(result))),
                },
                Instant::now(),
            );
        };
        let first = refresh(rt, 0, 10);
        let first_id = rt.phenotype_ui.selected_request.unwrap();
        reply(rt, first_id, first);
        refresh(rt, 1, 10);
        assert!(rt.phenotype_ui.selected_request.is_none());
        assert_eq!(
            rt.selected_phenotype_block(cell).unwrap().visual.rgb8[0],
            10
        );

        let second = refresh(rt, 2, 20);
        assert!(rt.phenotype_ui.selected.is_none());
        let second_id = rt.phenotype_ui.selected_request.unwrap();
        let third = refresh(rt, 3, 30);
        let third_id = rt.phenotype_ui.selected_request.unwrap();
        assert_ne!(third_id, second_id);
        reply(rt, second_id, second);
        assert!(rt.phenotype_ui.selected.is_none());
        assert_eq!(rt.phenotype_ui.selected_request, Some(third_id));
        reply(rt, third_id, third);
        assert_eq!(
            rt.selected_phenotype_block(cell).unwrap().visual.rgb8[0],
            30
        );

        // A correlated LatestVisual reply may already see the next genome.
        let fourth = refresh(rt, 4, 40);
        let fourth_id = rt.phenotype_ui.selected_request.unwrap();
        let mut later = fourth.snapshot.clone();
        later.tick += 1;
        later.revision += 1;
        reply(rt, fourth_id, phenotype(later, cell, 50));
        assert!(rt.phenotype_ui.selected.is_none());
        assert!(rt.phenotype_ui.selected_request.is_none());
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

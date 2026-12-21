//! PHN1 phenotype + default phenotype smoke test for the headless VFX path
//! (VIT-166): a real `ViewFrame` built with a PHN1-derived `PhenotypeVisual`
//! feeds the VFX descriptors, and a death ghost keeps the PHN1 colour/genome
//! while a default cell keeps the neutral palette ghost.

use vitagene_render::fx::*;
use vitagene_render::math::{ScreenRect, Vec2};
use vitagene_render::{
    Camera, LodConfig, PHENOTYPE_PALETTE_VERSION, PhenotypeLoci, PhenotypeVisual, RenderBond,
    RenderCell, ViewSize, WorldSnapshot, build_view_frame, phenotype_rgb8,
};

fn clock(now_ms: u64, tick: u64, paused: bool) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused,
    }
}

fn phn1_visual() -> PhenotypeVisual {
    // Same loci as the desktop PHN1 fixture:
    // `NONCODING PHN1 WARM 0.5 COOL 0.25 DARK 0.125 SAT 0.75 WALL 0.5
    //  WAVINESS 0.25 SHAPE Lobed PARAM 2`.
    let loci = PhenotypeLoci {
        pigment_warm: 32_768,
        pigment_cool: 16_384,
        pigment_dark: 8_192,
        pigment_sat: 49_152,
        wall_thickness: 32_768,
        wall_waviness: 16_384,
        shape_class: 2,
        shape_param: 2,
    };
    PhenotypeVisual::from_loci(&loci)
}

#[test]
fn default_and_phn1_phenotype_feed_view_frame_and_vfx_descriptors() {
    let phn1 = phn1_visual();
    assert_eq!(phn1.palette_version, PHENOTYPE_PALETTE_VERSION);
    assert_eq!(
        phn1.rgb8,
        phenotype_rgb8(&PhenotypeLoci {
            pigment_warm: 32_768,
            pigment_cool: 16_384,
            pigment_dark: 8_192,
            pigment_sat: 49_152,
            wall_thickness: 32_768,
            wall_waviness: 16_384,
            shape_class: 2,
            shape_param: 2,
        })
    );
    assert_ne!(phn1.color(), PhenotypeVisual::default().color());
    let phn1_color = phn1.color();

    let snapshot = WorldSnapshot {
        tick: 1,
        cells: vec![
            RenderCell::from_world(1, 12.0, 0.0, 2.0, 0, 1.0),
            RenderCell::from_world(2, 18.0, 0.0, 2.0, 0, 1.0).with_phenotype(Some(phn1)),
        ],
        bonds: vec![RenderBond::from_strength(7, 1, 2, 0, 1.0)],
        field_layers: Vec::new(),
    };
    let camera = Camera::new(15.0, 0.0, 10.0);
    let frame = build_view_frame(
        &snapshot,
        &camera,
        ViewSize::new(400.0, 300.0),
        &LodConfig::default(),
    );
    assert_eq!(frame.cells.len(), 2);
    assert_eq!(
        frame.phenotype_palette_version,
        Some(PHENOTYPE_PALETTE_VERSION)
    );
    let default_cell = frame.cells.iter().find(|cell| cell.id == 1).unwrap();
    let phn1_cell = frame.cells.iter().find(|cell| cell.id == 2).unwrap();
    assert!(default_cell.phenotype.is_none());
    let phenotype = phn1_cell.phenotype.as_ref().expect("PHN1 cell phenotype");
    assert_eq!(phenotype.color, phn1_color);
    assert!(!phn1_cell.phenotype_boundary().unwrap().is_empty());
    assert!(phn1_cell.screen_radius > 0.0);

    let mut death_default =
        FxDeathEvent::with_pose(1, FxDeathCause::DamageLimitExceeded, 12.0, 0.0, 2.0);
    death_default.genome = Some([0x11; 32]);
    let mut death_phn1 = FxDeathEvent::with_pose(2, FxDeathCause::Environmental, 18.0, 0.0, 2.0);
    death_phn1.color = Some(phn1_color);
    death_phn1.genome = Some([0xAB; 32]);

    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest_batch([
        FxEvent::at(
            1,
            1,
            FxEventKind::Attack(FxAttackEvent {
                source_cell: 1,
                target_cell: 2,
                kind: FxAttackKind::Puncture,
                damage_applied_raw: 20_000,
                ..FxAttackEvent::default()
            }),
        ),
        FxEvent::at(
            1,
            2,
            FxEventKind::Damage(FxDamageEvent {
                target_cell: 2,
                kind: FxDamageKind::Toxin,
                requested_raw: 20_000,
                applied_raw: 20_000,
                ..FxDamageEvent::default()
            }),
        ),
        FxEvent::at(
            1,
            3,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(7), 1, 20_000)),
        ),
        FxEvent::at(
            1,
            4,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 7, 3, 5_000)),
        ),
        FxEvent::at(1, 5, FxEventKind::Death(death_default)),
        FxEvent::at(1, 6, FxEventKind::Death(death_phn1.clone())),
    ]);
    let output = timeline.update(
        clock(50, 2, false),
        &frame,
        FxUpdateOptions {
            selected_cell: Some(2),
            ..FxUpdateOptions::default()
        },
    );
    assert!(output.unavailable.is_empty());
    assert_eq!(output.instances.len(), 6);
    for instance in &output.instances {
        assert!(instance.progress.is_finite());
        assert!(instance.alpha.is_finite());
        assert!(!instance.short_description.is_empty());
        assert!(!instance.aria_text.is_empty());
    }
    let death_descriptors: Vec<_> = output
        .instances
        .iter()
        .filter_map(|instance| match &instance.descriptor {
            FxDescriptor::Death(death) => Some(death),
            _ => None,
        })
        .collect();
    assert_eq!(death_descriptors.len(), 2);
    let phn1_ghost = death_descriptors
        .iter()
        .find(|death| death.cause == FxDeathCause::Environmental)
        .unwrap();
    assert_eq!(phn1_ghost.ghost.color, phn1_color);
    assert_eq!(phn1_ghost.ghost.genome, Some([0xAB; 32]));
    assert!(phn1_ghost.ghost.center_screen.x > 200.0);
    let default_ghost = death_descriptors
        .iter()
        .find(|death| death.cause == FxDeathCause::DamageLimitExceeded)
        .unwrap();
    assert_eq!(default_ghost.ghost.color, FxPalette::v1().death_ghost);
    assert_eq!(default_ghost.ghost.genome, Some([0x11; 32]));
    assert!(!default_ghost.persistent_marker);

    let transfer = output
        .instances
        .iter()
        .find_map(|instance| match &instance.descriptor {
            FxDescriptor::Transfer(transfer) => Some(transfer),
            _ => None,
        })
        .unwrap();
    let cell1 = frame.cell(1).expect("cell 1 in frame");
    let cell2 = frame.cell(2).expect("cell 2 in frame");
    assert_eq!(
        transfer.line_start,
        Vec2::new(cell1.screen_x, cell1.screen_y)
    );
    assert_eq!(transfer.line_end, Vec2::new(cell2.screen_x, cell2.screen_y));
    assert!(transfer.line_end.x > transfer.line_start.x);
    assert!(transfer.direction.x > 0.99);
    assert_eq!(transfer.glyph, "F");

    // After the selected Environmental death animation ends the PHN1 ghost
    // remains as the static persistent marker.
    let late = timeline.update(
        clock(350, 2, false),
        &frame,
        FxUpdateOptions {
            selected_cell: Some(2),
            ..FxUpdateOptions::default()
        },
    );
    let late_ghost = late
        .instances
        .iter()
        .find_map(|instance| match &instance.descriptor {
            FxDescriptor::Death(death) if death.cause == FxDeathCause::Environmental => Some(death),
            _ => None,
        })
        .expect("persistent PHN1 death ghost");
    assert!(late_ghost.persistent_marker);
    assert_eq!(late_ghost.ghost.color, phn1_color);
    assert_eq!(late_ghost.ghost.genome, Some([0xAB; 32]));
    assert_eq!(late_ghost.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));

    // The same PHN1 frame also works in reduced-motion static mode.
    let mut reduced = FxTimeline::new(FxConfig {
        reduced_motion: true,
        ..FxConfig::default()
    });
    reduced.set_clock(clock(0, 1, false));
    reduced.ingest_batch([
        FxEvent::at(
            1,
            1,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(7), 2, 20_000)),
        ),
        FxEvent::at(1, 2, FxEventKind::Death(death_phn1)),
    ]);
    let reduced_output = reduced.update(
        clock(10, 1, false),
        &frame,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 400.0, 300.0)),
            selected_cell: Some(2),
            ..FxUpdateOptions::default()
        },
    );
    assert_eq!(reduced_output.instances.len(), 2);
    assert!(
        reduced_output
            .instances
            .iter()
            .all(|instance| { instance.reduced_motion && instance.alpha == 1.0 })
    );
}

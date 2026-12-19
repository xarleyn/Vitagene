//! Headless tests for VIT-116: v2.1 debugger transport correlation/stale/
//! throttle, VM/Regulation/Energy/TraceV2 state and rendering, v1 fallback,
//! honest Unavailable gaps, i18n parity, palette and window smoke.

use super::*;

use std::time::Duration;

use gpui::{TestApp, TestAppWindow};
use vitagene_protocol::sim::{
    GenomeRefV1, SimErrorCode, SimErrorV1, SnapshotRefV1, SubscriptionId, TraceSubscriptionV1,
};
use vitagene_protocol::sim_v2_queries::{
    ActionIntentPayloadV1, CellVmViewV1, SimV2GeneState, SimV2PromoterReason, SimV2VmFault,
    TraceEntryV2,
};
use vitagene_protocol::{BranchId, Digest};

use crate::command_palette::{PaletteAction, PaletteContext, build_palette_entries};
use crate::debugger_v2::{
    format_fuel, format_register_value, is_unsupported_debug_error, memory_hex_rows,
    memory_word_rows, vm_fields_consistent,
};
use crate::demo_world::DemoWorld;
use crate::field_layers::{
    FIELD_LAYER_CHANNELS, FIELD_MAX_TILES_PER_REQUEST, field_range_tile_count,
    field_tile_range_for_world,
};
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::sim_bridge::{BridgeConfig, V2BridgeError, V2BridgeResult, V2Reply};
use crate::ui_session::{FocusRegion, InspectorSection, PanelLayout, UiSession};

const TEST_BRANCH: BranchId = BranchId::from_bytes(*b"debug-vit116-br1");

fn test_snapshot(tick: u64, revision: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 0,
        branch_id: TEST_BRANCH,
        tick,
        revision,
        snapshot_token: None,
    }
}

fn open_demo_desktop(cell_count: usize) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(cell_count))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_demo_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn inject_frame(
    view: &mut VitageneDesktop,
    world: &DemoWorld,
    frame_id: u64,
    tick: u64,
    revision: u64,
    state: SimState,
) -> Arc<SimFrameV1> {
    let frame = Arc::new(world.build_frame(frame_id, tick, revision, state, 1, 1));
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

fn test_vm(snapshot: SnapshotRefV1, cell_id: u64) -> CellVmViewV1 {
    CellVmViewV1 {
        snapshot,
        cell_id,
        vm_tick: 12,
        ip: 5,
        active_gene: Some(1),
        halted: false,
        stop_reason: None,
        flags: 0x05,
        registers: (0..16).map(|i| i * 65_536 - 32_768).collect(),
        memory: (0..64).map(|i| (i * 3) as u8).collect(),
        fuel_q16_16: 65_536,
        faults: 1,
        last_fault: Some(SimV2VmFault::InvalidAddress),
        gene_count: 2,
        gene_states: vec![SimV2GeneState::NotReached, SimV2GeneState::Executing],
        promoter_reasons: vec![
            SimV2PromoterReason::NoConditions,
            SimV2PromoterReason::AllConditionsSatisfied,
        ],
        epigenome: vec![0b11],
    }
}

fn test_v2_entry(sequence: u64, cell_id: u64) -> TraceEntryV2 {
    TraceEntryV2 {
        sequence,
        tick: 4,
        cell_id,
        genome: GenomeRefV1::new(1, Digest::from_bytes([0xAB; 32])),
        gene_index: 0,
        ip_before: 3,
        ip_after: 4,
        instruction_word: 0x4000_0001,
        flags_before: 0,
        flags_after: 1,
        fuel_before: 512,
        fuel_after: 256,
        budget_before: 32,
        budget_after: 31,
        energy_before_q16_16: 2_000,
        energy_after_q16_16: 1_800,
        register_deltas: Vec::new(),
        memory_deltas: Vec::new(),
        intent: Some(ActionIntentPayloadV1::Absorb {
            channel: 2,
            amount: 120,
        }),
        fault: None,
        promoter_reason: SimV2PromoterReason::AllConditionsSatisfied,
        hit_count: 7,
    }
}

#[test]
fn debugger_v2_real_bridge_cell_vm_trace_v2_and_stale_correlation() {
    let dir = std::env::temp_dir().join(format!("vitagene-debugger-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp repo dir");
    let bridge = SimBridge::spawn_living_scenario_with_config(BridgeConfig {
        repository_path: Some(dir.clone()),
        ..BridgeConfig::default()
    })
    .expect("living bridge spawns");

    let mut initial = None;
    for _ in 0..400 {
        if let Some(delivery) = bridge.poll_frame() {
            initial = Some(delivery.frame);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let frame = initial.expect("initial living frame");
    let cell_id = frame.cells.first().expect("living frame has cells").cell_id;
    let snapshot = SnapshotRefV1 {
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: frame.tick,
        revision: frame.revision,
        snapshot_token: None,
    };

    let request_id = bridge
        .v2_query_cell_vm(snapshot.clone(), cell_id)
        .expect("enqueue GetCellVm");
    let stale_tick = SnapshotRefV1 {
        tick: snapshot.tick.saturating_add(9_999),
        ..snapshot.clone()
    };
    let stale_request = bridge
        .v2_query_cell_vm(stale_tick, cell_id)
        .expect("enqueue stale GetCellVm");
    let bad_trace_request = bridge
        .v2_query_trace_v2(snapshot.clone(), SubscriptionId(999_999), 16, None)
        .expect("enqueue GetTraceV2 with unknown subscription");

    let mut collected: Vec<V2Reply> = Vec::new();
    for _ in 0..1000 {
        collected.extend(bridge.take_v2_results());
        let have_all = [request_id, stale_request, bad_trace_request]
            .iter()
            .all(|id| collected.iter().any(|reply| reply.request_id == *id));
        if have_all {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let reply = collected
        .iter()
        .find(|reply| reply.request_id == request_id)
        .expect("GetCellVm reply correlated by request_id");
    let view = match &reply.result {
        Ok(V2BridgeResult::CellVm(view)) => (**view).clone(),
        other => panic!("unexpected GetCellVm reply: {other:?}"),
    };
    assert_eq!(view.cell_id, cell_id);
    assert_eq!(view.snapshot, snapshot);
    assert_eq!(view.registers.len(), 16);
    assert_eq!(view.memory.len(), 64);
    assert_eq!(view.gene_states.len(), usize::from(view.gene_count));
    assert_eq!(view.promoter_reasons.len(), usize::from(view.gene_count));
    assert!(view.flags & !0x07 == 0);
    assert!(vm_fields_consistent(&view), "DTO fixed lengths consistent");
    assert!(
        view.stop_reason.is_none(),
        "host honestly leaves stop_reason None"
    );
    assert!(memory_word_rows(&view.memory).is_some());
    assert!(memory_hex_rows(&view.memory).is_some());
    assert!(format_fuel(view.fuel_q16_16).contains("raw"));
    assert!(format_register_value(view.registers[0]).contains("raw"));

    let stale_reply = collected
        .iter()
        .find(|reply| reply.request_id == stale_request)
        .expect("stale reply correlated");
    match &stale_reply.result {
        Err(error) => {
            assert!(
                error.is_core(SimErrorCode::StaleSnapshot)
                    || error.is_core(SimErrorCode::StaleEpoch),
                "expected stale snapshot/epoch, got {}",
                error.code_name()
            );
        }
        other => panic!("stale snapshot query must not succeed: {other:?}"),
    }

    let bad_trace = collected
        .iter()
        .find(|reply| reply.request_id == bad_trace_request)
        .expect("unknown subscription reply correlated");
    match &bad_trace.result {
        Err(error) => assert!(
            error.is_core(SimErrorCode::NotFound) || is_unsupported_debug_error(error),
            "expected NotFound/unsupported, got {}",
            error.code_name()
        ),
        other => panic!("unknown subscription must not succeed: {other:?}"),
    }

    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn debugger_v2_ui_throttle_stale_and_trace_v2_fallback() {
    let world = DemoWorld::new(4);
    let (mut app, mut window) = open_demo_desktop(4);
    window.update(|view, _window, cx| {
        let frame0 = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
        let cell_id = frame0.cells[0].cell_id;
        view.select_cell(cell_id);
        // Drop the initial background query state to drive the v2 query path
        // deterministically without racing the demo worker.
        view.debugger_v2.reset_vm();
        view.maybe_query_cell_vm();
        let pending = view
            .debugger_v2
            .vm_pending
            .clone()
            .expect("paused selection issues GetCellVm immediately");
        assert_eq!(pending.cell_id, cell_id);

        // Stale reply with a different tick is dropped, not rendered.
        let stale_vm = test_vm(test_snapshot(99, 99), cell_id);
        view.handle_vm_v2_reply(V2Reply {
            request_id: pending.request_id,
            result: Ok(V2BridgeResult::CellVm(Box::new(stale_vm))),
        });
        assert!(view.debugger_v2.vm_view.is_none());
        assert_eq!(view.debugger_v2.vm_stale_dropped, 1);

        // Fresh query + matching reply applies; summary reflects live data.
        view.maybe_query_cell_vm();
        let pending = view
            .debugger_v2
            .vm_pending
            .clone()
            .expect("retry after stale drop");
        let snapshot = SnapshotRefV1 {
            world_epoch: frame0.world_epoch,
            branch_id: frame0.branch_id,
            tick: frame0.tick,
            revision: frame0.revision,
            snapshot_token: None,
        };
        let vm = test_vm(snapshot, cell_id);
        view.handle_vm_v2_reply(V2Reply {
            request_id: pending.request_id,
            result: Ok(V2BridgeResult::CellVm(Box::new(vm))),
        });
        assert_eq!(
            view.debugger_v2.vm_view.as_ref().map(|view| view.cell_id),
            Some(cell_id)
        );

        // Running frames before the 30-tick window do not issue duplicates.
        inject_frame(view, &world, 2, 1, 1, SimState::Running);
        view.maybe_query_cell_vm();
        assert!(view.debugger_v2.vm_pending.is_none());
        inject_frame(view, &world, 3, 29, 29, SimState::Running);
        view.maybe_query_cell_vm();
        assert!(view.debugger_v2.vm_pending.is_none());
        // Paused/step frame refreshes immediately.
        inject_frame(view, &world, 4, 1, 1, SimState::Paused);
        view.maybe_query_cell_vm();
        assert!(view.debugger_v2.vm_pending.is_some());
        view.debugger_v2.reset_vm();

        // TraceV2 unsupported reply falls back to the v1 GetTrace request.
        view.live_debugger.mode = TraceMode::Instructions;
        view.live_debugger.subscription = Some(TraceSubscriptionV1 {
            subscription_id: SubscriptionId(9),
            capacity: 64,
        });
        view.live_debugger.subscription_cell = Some(cell_id);
        let trace_snapshot = SnapshotRefV1 {
            world_epoch: frame0.world_epoch,
            branch_id: frame0.branch_id,
            tick: frame0.tick,
            revision: frame0.revision,
            snapshot_token: None,
        };
        let trace_key =
            crate::debugger_v2::TraceQueryKey::from_snapshot(&trace_snapshot, SubscriptionId(9));
        view.debugger_v2
            .begin_trace_v2_request(555, &trace_key, false);
        let unsupported = V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            retryable: false,
            detail: "demo source".to_owned(),
        });
        view.handle_trace_v2_reply(V2Reply {
            request_id: 555,
            result: Err(unsupported),
        });
        assert_eq!(view.debugger_v2.trace_v2_supported, Some(false));
        assert!(
            view.debugger_v2
                .trace_v2_fallback_reason
                .as_deref()
                .unwrap()
                .contains("CheckpointUnavailable")
        );
        assert!(
            view.live_debugger.page_request.is_some() || view.live_debugger.last_error.is_some(),
            "v1 GetTrace fallback attempted"
        );
        cx.notify();
    });
    window.draw();
    close_demo_desktop(&mut app, window);
}

#[test]
fn debugger_v2_inspector_vm_regulation_energy_render_and_gaps() {
    let world = DemoWorld::new(4);
    let (mut app, mut window) = open_demo_desktop(4);
    window.update(|view, _window, cx| {
        let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
        let cell_id = frame.cells[0].cell_id;
        view.select_cell(cell_id);
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        let vm = test_vm(snapshot.clone(), cell_id);
        assert!(vm.stop_reason.is_none(), "DTO gap stays honest");
        view.ui.visual.dev_mode = true;
        view.debugger_v2.vm_view = Some(vm);
        view.debugger_v2.vm_last_error = None;
        view.debugger_v2.vm_pending = None;

        let hud = view.hud();
        let vm_summary = view.inspector_section_summary(&hud, InspectorSection::Vm);
        assert!(vm_summary.contains("12") && vm_summary.contains("5"));
        let reg_summary = view.inspector_section_summary(&hud, InspectorSection::Regulation);
        assert!(reg_summary.contains("2") && reg_summary.contains("G1"));
        let energy_summary = view.inspector_section_summary(&hud, InspectorSection::Energy);
        assert!(energy_summary.contains("65536"));
        assert!(!vm_summary.contains('⟦'));
        assert!(!reg_summary.contains('⟦'));
        assert!(!energy_summary.contains('⟦'));

        // TraceV2 entries + capacity/dropped summary and rendering.
        view.live_debugger.mode = TraceMode::Full;
        view.debugger_v2.trace_v2_supported = Some(true);
        view.debugger_v2.trace_v2_capacity = Some(128);
        view.debugger_v2.trace_v2_dropped_count = Some(2);
        view.debugger_v2.trace_v2_entries = vec![test_v2_entry(1, cell_id)];
        let debugger_summary = view.inspector_section_summary(&hud, InspectorSection::LiveDebugger);
        assert!(debugger_summary.contains("1 entries"));
        assert!(
            crate::debugger_v2::format_trace_v2_entry(&test_v2_entry(1, cell_id))
                .contains("Absorb { channel: 2, amount: 120 }")
        );

        // RU summary rendering has no missing/fallback markers.
        view.ui.language = Language::Ru;
        let ru_vm = view.inspector_section_summary(&hud, InspectorSection::Vm);
        let ru_reg = view.inspector_section_summary(&hud, InspectorSection::Regulation);
        let ru_energy = view.inspector_section_summary(&hud, InspectorSection::Energy);
        for text in [&ru_vm, &ru_reg, &ru_energy] {
            assert!(!text.contains("⟦"), "RU summary fallback: {text}");
        }
        view.ui.language = Language::En;

        // Honest gaps: missing VM view -> Unavailable, not invented numbers.
        view.debugger_v2.reset_vm();
        let hud = view.hud();
        let empty_vm = view.inspector_section_summary(&hud, InspectorSection::Vm);
        assert!(empty_vm.contains("unavailable"));
        let empty_reg = view.inspector_section_summary(&hud, InspectorSection::Regulation);
        assert!(empty_reg.contains("unavailable"));
        let empty_energy = view.inspector_section_summary(&hud, InspectorSection::Energy);
        assert!(empty_energy.contains("unavailable"));

        // Inconsistent DTO lengths are detected and never zero-filled.
        let mut broken = test_vm(snapshot, cell_id);
        broken.registers.truncate(3);
        broken.memory.truncate(10);
        broken.gene_states.truncate(1);
        broken.epigenome.clear();
        assert!(!vm_fields_consistent(&broken));
        view.debugger_v2.vm_view = Some(broken);
        cx.notify();
    });
    window.draw();
    close_demo_desktop(&mut app, window);
}

#[test]
fn debugger_v2_i18n_parity_palette_and_field_channel_limits() {
    catalog_parity_report().expect("EN/RU catalog parity");
    let keys = [
        "inspector.section.vm",
        "inspector.section.regulation",
        "inspector.section.energy",
        "inspector.summary.vm",
        "inspector.summary.regulation",
        "inspector.summary.energy",
        "debugger.v2.query",
        "debugger.v2.pending",
        "debugger.v2.stop_reason_unavailable",
        "debugger.v2.registers",
        "debugger.v2.memory",
        "debugger.v2.fuel",
        "debugger.v2.epigenome",
        "debugger.v2.gene_states",
        "debugger.v2.gene_row",
        "debugger.v2.energy_fuel",
        "debugger.v2.energy_trace",
        "debugger.v2.energy_ledger",
        "debugger.v2.energy_ledger_unavailable",
        "debugger.v2.trace_status",
        "debugger.v2.trace_fallback",
        "debugger.v2.sensors_unavailable",
        "debugger.v2.action_resolution_unavailable",
        "palette.action.focus_vm",
        "palette.action.focus_regulation",
        "palette.action.focus_energy",
    ];
    for key in keys {
        for lang in Language::ALL {
            let value = tr(lang, key);
            assert!(
                !value.contains("⟦missing:") && !value.contains("⟦EN fallback:"),
                "{key} missing/fallback for {lang:?}: {value}"
            );
        }
    }

    let layout = PanelLayout::default();
    let paused = PaletteContext::new(SimState::Paused, true, false, true, false);
    for lang in Language::ALL {
        let entries = build_palette_entries(paused, &layout, lang);
        for (id, section) in [
            ("settings.debugger_vm", InspectorSection::Vm),
            ("settings.debugger_regulation", InspectorSection::Regulation),
            ("settings.debugger_energy", InspectorSection::Energy),
        ] {
            let entry = entries.iter().find(|entry| entry.id == id).expect(id);
            assert_eq!(
                entry.action,
                Some(PaletteAction::FocusInspectorSection(section))
            );
            assert!(entry.is_executable());
        }
    }
    let entries = build_palette_entries(paused, &layout, Language::En);
    assert!(
        crate::command_palette::filter_entries(&entries, "energy debugger")
            .iter()
            .any(|entry| entry.id == "settings.debugger_energy")
    );

    // Palette focus action expands/focuses the inspector section and closes
    // any overlay without mutating the world.
    let (mut app, mut window) = open_demo_desktop(2);
    window.update(|view, _window, cx| {
        view.ui.open_overlay(Overlay::CommandPalette);
        view.ui
            .set_inspector_section_collapsed(InspectorSection::Vm, true);
        view.invoke_palette_action(
            PaletteAction::FocusInspectorSection(InspectorSection::Vm),
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Inspector);
        assert_eq!(view.ui.inspector_section_focus, InspectorSection::Vm);
        assert!(!view.ui.is_inspector_section_collapsed(InspectorSection::Vm));
    });
    close_demo_desktop(&mut app, window);

    // Field channel list matches protocol ids 0..=6 and ranges stay <=256 tiles.
    assert_eq!(
        FIELD_LAYER_CHANNELS
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4, 5, 6]
    );
    for cell_side in [64u32, 256, 512, 1024] {
        let range = field_tile_range_for_world(cell_side, 3, 0).expect("valid range");
        let count = field_range_tile_count(&range);
        assert!(count >= 1 && count <= FIELD_MAX_TILES_PER_REQUEST as u64);
        assert!(range.validate().is_ok());
    }
    assert!(field_tile_range_for_world(2048, 0, 0).is_err());

    // Legacy 11-char inspector_sections mask still restores; new sections keep
    // their defaults.
    let mut session = UiSession::default();
    session
        .restore_local("version=1\ninspector_sections=11111111111\n")
        .expect("legacy mask accepted");
    assert!(session.is_inspector_section_collapsed(InspectorSection::Unavailable));
    assert!(!session.is_inspector_section_collapsed(InspectorSection::Vm));

    // Key layout/UI smoke with all new sections expanded.
    let (mut app, mut window) = open_demo_desktop(2);
    window.update(|view, window, cx| {
        let world = DemoWorld::new(2);
        let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
        let cell_id = frame.cells[0].cell_id;
        view.select_cell(cell_id);
        view.ui.expand_all_inspector_sections();
        view.ui.focus.set(FocusRegion::Inspector);
        view.ui.inspector_section_focus = InspectorSection::Selection;
        window.focus(&view.focus_handle, cx);
        let before = view.ui.inspector_section_focus;
        view.on_root_key_down(
            &gpui::KeyDownEvent {
                keystroke: gpui::Keystroke {
                    modifiers: gpui::Modifiers::none(),
                    key: "down".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            window,
            cx,
        );
        assert_ne!(view.ui.inspector_section_focus, before);
        for section in [
            InspectorSection::Vm,
            InspectorSection::Regulation,
            InspectorSection::Energy,
        ] {
            assert_eq!(InspectorSection::from_id(section.id()), Some(section));
            assert!(!tr(Language::En, section.label_key()).contains("⟦"));
            assert!(!tr(Language::Ru, section.label_key()).contains("⟦"));
        }
        cx.notify();
    });
    window.draw();
    close_demo_desktop(&mut app, window);
}

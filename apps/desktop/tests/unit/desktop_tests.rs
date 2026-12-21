//! GPUI `test-support` tests for the desktop shell: window smoke, keyboard
//! focus/gesture routing, mouse picking, non-color status/empty/error states,
//! and `GetCell` retry correlation.

use super::*;

use std::time::Duration;
use std::time::Instant;

use gpui::{
    Keystroke, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, ScrollSource,
    TestApp, TestAppWindow, TouchPhase, point, px,
};
use vitagene_protocol::sim::{
    BreakpointHitEventV1, BreakpointId, BreakpointSpecKindV1, DisassemblyInstructionV1,
    GenomeRefV1, GenomeResultV1, SimErrorCode, SimEventPayloadV1, SimEventV1, SubscriptionId,
    TraceDroppedEventV1, TraceEntryV1, TracePageV1, TraceSubscriptionV1,
};
use vitagene_protocol::{BranchId, Digest, WorldId};

use crate::demo_world::{DemoWorld, WORLD_BOUNDS};
use crate::sim_bridge::{BridgeConfig, PendingFlags, QueryReply};
use vitagene_render::{
    CellColorMode, CellLifecycleStatus, FieldRange, FieldScale, RenderFieldLayer, ViewSize,
    WorldRect, contains_role_class_label, genome_palette_slot,
};

fn open_desktop(cell_count: usize) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(cell_count))
    });
    // Deterministic tests never poll the bridge worker: frames are injected
    // directly through `accept_delivery`, so no animation frame callback races
    // with the test.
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

fn with_desktop(cell_count: usize, f: impl FnOnce(&mut TestAppWindow<VitageneDesktop>)) {
    let (mut app, mut window) = open_desktop(cell_count);
    f(&mut window);
    close_desktop(&mut app, window);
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

fn set_test_bounds(view: &VitageneDesktop) {
    let mut shared = view.shared.borrow_mut();
    shared.has_bounds = true;
    shared.bounds = Bounds {
        origin: point(px(100.0), px(100.0)),
        size: size(px(800.0), px(600.0)),
    };
    shared.view_size = ViewSize::new(800.0, 600.0);
}

fn key_event(key: &str, modifiers: Modifiers, is_held: bool) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: None,
        },
        is_held,
        prefer_character_input: false,
    }
}

fn key_up_event(key: &str) -> KeyUpEvent {
    KeyUpEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_string(),
            key_char: None,
        },
    }
}

fn key_down(
    view: &mut VitageneDesktop,
    window: &mut Window,
    cx: &mut Context<VitageneDesktop>,
    key: &str,
    modifiers: Modifiers,
) {
    view.on_root_key_down(&key_event(key, modifiers, false), window, cx);
}

fn key_up(
    view: &mut VitageneDesktop,
    window: &mut Window,
    cx: &mut Context<VitageneDesktop>,
    key: &str,
) {
    view.on_root_key_up(&key_up_event(key), window, cx);
}

fn mouse_down_event(
    position: Point<Pixels>,
    button: MouseButton,
    modifiers: Modifiers,
) -> MouseDownEvent {
    MouseDownEvent {
        button,
        position,
        modifiers,
        click_count: 1,
        first_mouse: false,
    }
}

fn mouse_up_event(
    position: Point<Pixels>,
    button: MouseButton,
    modifiers: Modifiers,
) -> MouseUpEvent {
    MouseUpEvent {
        button,
        position,
        modifiers,
        click_count: 1,
    }
}

fn mouse_move_event(
    position: Point<Pixels>,
    pressed_button: Option<MouseButton>,
) -> MouseMoveEvent {
    MouseMoveEvent {
        position,
        pressed_button,
        modifiers: Modifiers::none(),
    }
}

fn scroll_event(position: Point<Pixels>, lines_y: f32, control: bool) -> ScrollEvent {
    ScrollEvent {
        position,
        delta: ScrollDelta::Lines(Point { x: 0.0, y: lines_y }),
        modifiers: Modifiers {
            control,
            ..Modifiers::none()
        },
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    }
}

fn base_status(source: &'static str, state: SimState) -> BridgeStatus {
    BridgeStatus {
        source_label: source,
        checkpoint_support: crate::sim_bridge::CheckpointSupport::Unavailable(
            "test status".to_owned(),
        ),
        state,
        pending: PendingFlags::default(),
        speed_numerator: 1,
        speed_denominator: 1,
        tick: 0,
        revision: 0,
        world_id: None,
        branch_id: None,
        world_epoch: None,
        subscription: None,
        last_frame_id: None,
        frames_published: 0,
        frames_delivered: 0,
        coalesced_frames: 0,
        frame_gap_count: 0,
        host_publication: Default::default(),
        stale_frames: 0,
        invalid_frames: 0,
        resync_requests: 0,
        command_errors: 0,
        last_error: None,
        worker_stopped: false,
    }
}

fn retryable_error() -> SimErrorV1 {
    SimErrorV1 {
        code: SimErrorCode::Busy,
        retryable: true,
        detail: "worker busy".to_string(),
    }
}

fn non_retryable_error() -> SimErrorV1 {
    SimErrorV1 {
        code: SimErrorCode::NotFound,
        retryable: false,
        detail: "cell unavailable".to_string(),
    }
}

fn valid_cell_details(snapshot: SnapshotRefV1, cell: &FrameCellV1) -> CellDetailsV1 {
    CellDetailsV1 {
        snapshot,
        cell_id: cell.cell_id,
        genome: GenomeRefV1::new(1, Digest::from_bytes([0x11; 32])),
        x_q16_16: cell.x_q16_16,
        y_q16_16: cell.y_q16_16,
        vx_q16_16: cell.vx_q16_16,
        vy_q16_16: cell.vy_q16_16,
        orientation_q16_16: 0,
        radius_q16_16: cell.radius_q16_16,
        energy_q16_16: cell.energy_q16_16,
        integrity_q16_16: 65_536,
        phenotype_q16_16: 0,
        age_ticks: 12,
        birth_depth: 1,
        bond_ids: Vec::new(),
    }
}

#[test]
fn gpui_test_support_opens_and_draws_desktop_window() {
    let (mut app, mut window) = open_desktop(8);
    assert_eq!(app.windows().len(), 1);
    window.update(|view, window, _cx| {
        assert!(view.focus_handle.is_focused(window));
        // The test seam uses the explicit synthetic source and starts paused.
        assert_eq!(view.bridge.source_label(), "SYNTHETIC DEMO");
        let status = view.bridge.status();
        assert_eq!(status.state, SimState::Paused);
        let visual = VitageneDesktop::state_visual(&status);
        assert_eq!(visual.label, "PAUSED");
        assert_eq!(visual.glyph, "‖");
    });
    // Re-render after layout so the viewport prepaint path runs with bounds.
    window.draw();
    close_desktop(&mut app, window);
}

#[test]
fn status_visuals_are_not_color_only_and_empty_error_states_are_explicit() {
    let paused = VitageneDesktop::state_visual(&base_status("SYNTHETIC DEMO", SimState::Paused));
    let running = VitageneDesktop::state_visual(&base_status("SYNTHETIC DEMO", SimState::Running));
    let stepping =
        VitageneDesktop::state_visual(&base_status("SYNTHETIC DEMO", SimState::Stepping));
    let restoring =
        VitageneDesktop::state_visual(&base_status("SYNTHETIC DEMO", SimState::Restoring));
    let error = VitageneDesktop::state_visual(&base_status("SYNTHETIC DEMO", SimState::Error));
    let pending = {
        let mut status = base_status("SYNTHETIC DEMO", SimState::Paused);
        status.pending.starting = true;
        VitageneDesktop::state_visual(&status)
    };
    // Every state carries a distinct text label and glyph, and transient/error
    // states additionally use a dashed border.
    assert_eq!(paused.label, "PAUSED");
    assert_eq!(running.label, "RUNNING");
    assert_eq!(stepping.label, "STEPPING");
    assert_eq!(restoring.label, "RESTORING");
    assert_eq!(error.label, "ERROR");
    assert_eq!(pending.label, "STARTING…");
    let glyphs = [
        paused.glyph,
        running.glyph,
        stepping.glyph,
        restoring.glyph,
        error.glyph,
        pending.glyph,
    ];
    for (index, glyph) in glyphs.iter().enumerate() {
        assert!(!glyph.is_empty());
        assert!(glyphs.iter().skip(index + 1).all(|other| other != glyph));
    }
    assert!(pending.dashed && restoring.dashed && error.dashed);
    assert!(!paused.dashed && !running.dashed && !stepping.dashed);

    let synthetic =
        VitageneDesktop::source_visual(&base_status("SYNTHETIC DEMO", SimState::Paused));
    assert_eq!(synthetic.glyph, "◇");
    assert!(synthetic.text.contains("SYNTHETIC DEMO"));
    assert!(synthetic.text.contains("NOT SIM CORE"));
    assert!(synthetic.dashed);
    let live = VitageneDesktop::source_visual(&base_status(
        "VITAGENE SCHEDULER · HEADLESS CORE",
        SimState::Running,
    ));
    assert_eq!(live.glyph, "◆");
    assert!(live.text.contains("LIVE"));
    assert!(!live.dashed);
    assert_ne!(synthetic.glyph, live.glyph);

    let live_sel = VitageneDesktop::selection_visual(true, false);
    let stale_sel = VitageneDesktop::selection_visual(true, true);
    let dead_sel = VitageneDesktop::selection_visual(false, false);
    assert_ne!(live_sel.glyph, stale_sel.glyph);
    assert_ne!(live_sel.glyph, dead_sel.glyph);
    assert_ne!(stale_sel.glyph, dead_sel.glyph);
    assert!(live_sel.label.contains("LIVE"));
    assert!(stale_sel.label.contains("STALE"));
    assert!(dead_sel.label.contains("DEAD") && dead_sel.label.contains("NOT IN CURRENT FRAME"));
    assert!(stale_sel.dashed && dead_sel.dashed && !live_sel.dashed);

    let (no_frame_title, no_frame_detail) = VitageneDesktop::inspector_empty_state(false, 0);
    let (empty_title, empty_detail) = VitageneDesktop::inspector_empty_state(true, 0);
    let (no_selection_title, no_selection_detail) = VitageneDesktop::inspector_empty_state(true, 8);
    assert!(no_frame_title.contains("NO FRAME"));
    assert!(no_frame_detail.contains("no cells"));
    assert!(empty_title.contains("0 CELLS"));
    assert!(empty_detail.contains("no cells"));
    assert_eq!(no_selection_title, "No selection");
    assert!(no_selection_detail.contains("Click a cell"));
    assert_ne!(no_frame_title, empty_title);
    assert_ne!(empty_title, no_selection_title);

    let empty_notice = VitageneDesktop::empty_world_notice(true, 0).unwrap();
    assert!(empty_notice.contains("EMPTY FRAME") && empty_notice.contains("0 cells"));
    assert!(VitageneDesktop::empty_world_notice(false, 0).is_none());
    assert!(VitageneDesktop::empty_world_notice(true, 3).is_none());
    assert!(VitageneDesktop::empty_world_notice(false, 0).is_none());

    let hover_no_frame = VitageneDesktop::hover_status_text(false, 0, None);
    let hover_empty = VitageneDesktop::hover_status_text(true, 0, None);
    let hover_cell = VitageneDesktop::hover_status_text(true, 3, Some(7));
    assert!(hover_no_frame.contains("NO FRAME"));
    assert!(hover_empty.contains("EMPTY FRAME") && hover_empty.contains("0 CELLS"));
    assert!(hover_cell.contains("CELL #7"));

    let mut with_error = base_status("VITAGENE SCHEDULER · HEADLESS CORE", SimState::Running);
    with_error.last_error = Some(retryable_error());
    let notice = VitageneDesktop::bridge_error_notice(&with_error).unwrap();
    assert!(notice.contains("⚠ ERROR") && notice.contains("Busy") && notice.contains("retryable"));

    let mut stopped = base_status("VITAGENE SCHEDULER · HEADLESS CORE", SimState::Running);
    stopped.worker_stopped = true;
    let notice = VitageneDesktop::bridge_error_notice(&stopped).unwrap();
    assert!(notice.contains("⚠ NO CONNECTION") && notice.contains("last valid frame"));

    let mut error_state = base_status("VITAGENE SCHEDULER · HEADLESS CORE", SimState::Error);
    error_state.last_error = None;
    let notice = VitageneDesktop::bridge_error_notice(&error_state).unwrap();
    assert!(notice.contains("⚠ ERROR") && notice.contains("error state"));

    assert!(
        VitageneDesktop::bridge_error_notice(&base_status("SYNTHETIC DEMO", SimState::Paused))
            .is_none()
    );
}

#[test]
fn keyboard_space_toggles_on_release_and_space_drag_consumes_toggle() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, window, cx| {
            inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            window.focus(&view.focus_handle, cx);
            assert!(view.focus_handle.is_focused(window));

            // Short Space press: toggles Play on key release.
            key_down(view, window, cx, "space", Modifiers::none());
            assert!(view.space_down && view.space_toggle_armed);
            assert!(!view.space_dragging);
            key_up(view, window, cx, "space");
            assert!(!view.space_down && !view.space_toggle_armed);
            let status = view.bridge.status();
            assert!(
                status.pending.starting || status.state == SimState::Running,
                "Space release should issue Play, got {status:?}"
            );
        });
    });

    with_desktop(8, |window| {
        window.update(|view, window, cx| {
            inject_frame(view, &world, 2, 0, 0, SimState::Paused);
            set_test_bounds(view);
            window.focus(&view.focus_handle, cx);
            assert!(view.bridge.status().can_play());

            let start = point(px(100.0 + 300.0), px(100.0 + 250.0));
            let end = point(px(100.0 + 356.0), px(100.0 + 282.0));
            let before = view.shared.borrow().camera.center();

            key_down(view, window, cx, "space", Modifiers::none());
            assert!(view.space_down && view.space_toggle_armed);
            view.on_viewport_mouse_down_left(
                &mouse_down_event(start, MouseButton::Left, Modifiers::none()),
                window,
                cx,
            );
            assert!(view.space_dragging && !view.space_toggle_armed);
            let drag = view.drag.as_ref().expect("drag state");
            assert_eq!(drag.mode, DragMode::Pan);
            assert!(drag.space_pan);

            view.on_viewport_mouse_move(
                &mouse_move_event(end, Some(MouseButton::Left)),
                window,
                cx,
            );
            view.on_viewport_mouse_up_left(
                &mouse_up_event(end, MouseButton::Left, Modifiers::none()),
                window,
                cx,
            );
            assert!(view.drag.is_none());
            let after = view.shared.borrow().camera.center();
            assert!(
                (after.x - before.x).abs() > 1.0 && (after.y - before.y).abs() > 1.0,
                "Space+drag must pan the camera: {before:?} -> {after:?}"
            );

            // Releasing Space after a Space+drag must not toggle Play/Pause.
            key_up(view, window, cx, "space");
            assert!(!view.space_down && !view.space_dragging);
            let status = view.bridge.status();
            assert_eq!(status.state, SimState::Paused);
            assert!(!status.pending.starting);
        });
    });
}

#[test]
fn keyboard_f_home_zero_escape_and_focus_guard() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, window, cx| {
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            window.focus(&view.focus_handle, cx);
            assert!(view.focus_handle.is_focused(window));

            let cell = frame.cells[0];
            view.select_cell(cell.cell_id);
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(cell.cell_id)
            );

            // F focuses the selection and raises zoom to at least FOCUS_MIN_ZOOM.
            {
                let mut shared = view.shared.borrow_mut();
                shared.camera.set_center(Vec2::new(-999.0, -999.0));
                shared.camera.set_zoom(0.5);
            }
            key_down(view, window, cx, "f", Modifiers::none());
            {
                let shared = view.shared.borrow();
                let center = shared.camera.center();
                let target_x = fixed_to_f32(cell.x_q16_16);
                let target_y = fixed_to_f32(cell.y_q16_16);
                assert!((center.x - target_x).abs() < 1e-3);
                assert!((center.y - target_y).abs() < 1e-3);
                assert!(shared.camera.zoom() >= FOCUS_MIN_ZOOM);
            }

            // Home fits the current frame bounds with 4% padding.
            key_down(view, window, cx, "home", Modifiers::none());
            {
                let shared = view.shared.borrow();
                let bounds = frame_world_bounds(&frame);
                let expected_center = bounds.center();
                let center = shared.camera.center();
                assert!((center.x - expected_center.x).abs() < 1e-2);
                assert!((center.y - expected_center.y).abs() < 1e-2);
                let expected_zoom = (800.0 * 0.92 / bounds.width())
                    .min(600.0 * 0.92 / bounds.height())
                    .clamp(0.02, 64.0);
                assert!((shared.camera.zoom() - expected_zoom).abs() < 1e-2);
            }

            // 0 resets zoom to 1x.
            view.shared.borrow_mut().camera.set_zoom(3.0);
            key_down(view, window, cx, "0", Modifiers::none());
            assert!((view.shared.borrow().camera.zoom() - 1.0).abs() < 1e-6);

            // Esc clears selection and query state; a second Esc is a safe no-op.
            key_down(view, window, cx, "escape", Modifiers::none());
            assert!(view.shared.borrow().selection.is_none());
            assert!(view.pending_cell_query.is_none());
            assert!(view.cell_details.is_none());
            assert!(view.last_cell_query_error.is_none());
            let camera_before_second_esc = view.shared.borrow().camera.center();
            let zoom_before_second_esc = view.shared.borrow().camera.zoom();
            key_down(view, window, cx, "escape", Modifiers::none());
            assert!(view.shared.borrow().selection.is_none());
            assert_eq!(
                view.shared.borrow().camera.center(),
                camera_before_second_esc
            );
            assert_eq!(view.shared.borrow().camera.zoom(), zoom_before_second_esc);

            // Control-modified shortcuts are ignored by the root handler.
            view.select_cell(cell.cell_id);
            view.shared.borrow_mut().camera.set_zoom(2.0);
            key_down(
                view,
                window,
                cx,
                "0",
                Modifiers {
                    control: true,
                    ..Modifiers::none()
                },
            );
            assert!((view.shared.borrow().camera.zoom() - 2.0).abs() < 1e-6);
            assert!(view.shared.borrow().selection.is_some());

            // Focus guard: when focus leaves the lab root, shortcuts are ignored.
            let other_focus = cx.focus_handle();
            window.focus(&other_focus, cx);
            assert!(!view.focus_handle.is_focused(window));
            key_down(view, window, cx, "0", Modifiers::none());
            key_down(view, window, cx, "escape", Modifiers::none());
            key_down(view, window, cx, "space", Modifiers::none());
            assert!((view.shared.borrow().camera.zoom() - 2.0).abs() < 1e-6);
            assert!(view.shared.borrow().selection.is_some());
            assert!(!view.space_down && !view.space_toggle_armed);

            // Refocusing the lab root restores shortcut handling.
            window.focus(&view.focus_handle, cx);
            key_down(view, window, cx, "0", Modifiers::none());
            assert!((view.shared.borrow().camera.zoom() - 1.0).abs() < 1e-6);
        });
    });
}

#[test]
fn mouse_picking_ctrl_wheel_and_pan_paths_work_on_rendered_viewport() {
    let world = DemoWorld::new(40);
    with_desktop(40, |window| {
        let frame = {
            let mut injected = None;
            window.update(|view, _, _| {
                injected = Some(inject_frame(view, &world, 1, 0, 0, SimState::Paused));
            });
            injected.unwrap()
        };
        // Draw after injecting so `WorldViewport::prepaint` builds the picking
        // index from the deterministic injected frame (polling stays disabled).
        window.draw();

        window.update(|view, window, cx| {
            let (cell_id, screen_pos) = {
                let shared = view.shared.borrow();
                assert!(shared.has_bounds);
                assert!(shared.view_size.is_valid());
                let frame = shared.frame.as_ref().expect("viewport frame");
                let cell = frame
                    .cells
                    .iter()
                    .find(|cell| cell.screen_x > 0.0 && cell.screen_y > 0.0)
                    .expect("a visible viewport cell");
                let bounds = shared.bounds;
                let x = bounds.origin.x.as_f32() + cell.screen_x;
                let y = bounds.origin.y.as_f32() + cell.screen_y;
                (cell.id, point(px(x), px(y)))
            };
            assert!(
                frame.cells.iter().any(|cell| cell.cell_id == cell_id),
                "picked cell must belong to the injected frame"
            );

            // Hover picks through the render index.
            view.on_viewport_mouse_move(
                &mouse_move_event(screen_pos, None),
                window,
                cx,
            );
            assert_eq!(view.shared.borrow().hover, Some(cell_id));

            // LMB click selects the cell and schedules GetCell.
            view.on_viewport_mouse_down_left(
                &mouse_down_event(screen_pos, MouseButton::Left, Modifiers::none()),
                window,
                cx,
            );
            view.on_viewport_mouse_up_left(
                &mouse_up_event(screen_pos, MouseButton::Left, Modifiers::none()),
                window,
                cx,
            );
            assert_eq!(
                view.shared.borrow().selection.as_ref().map(SelectionState::cell_id),
                Some(cell_id)
            );
            assert!(view.pending_cell_query.is_some());
            assert!(view.cell_details.is_none());

            // Ctrl+LMB on the selected cell removes selection.
            view.on_viewport_mouse_down_left(
                &mouse_down_event(screen_pos, MouseButton::Left, Modifiers::none()),
                window,
                cx,
            );
            view.on_viewport_mouse_up_left(
                &mouse_up_event(
                    screen_pos,
                    MouseButton::Left,
                    Modifiers {
                        control: true,
                        ..Modifiers::none()
                    },
                ),
                window,
                cx,
            );
            assert!(view.shared.borrow().selection.is_none());

            // Middle-button drag pans the camera.
            let bounds = view.shared.borrow().bounds;
            let center_pos = bounds.center();
            let after_pan_pos = point(center_pos.x + px(24.0), center_pos.y + px(-12.0));
            let before_pan = view.shared.borrow().camera.center();
            view.on_viewport_mouse_down_middle(
                &mouse_down_event(center_pos, MouseButton::Middle, Modifiers::none()),
                window,
                cx,
            );
            view.on_viewport_mouse_move(
                &mouse_move_event(after_pan_pos, Some(MouseButton::Middle)),
                window,
                cx,
            );
            view.on_viewport_mouse_up_middle(
                &mouse_up_event(after_pan_pos, MouseButton::Middle, Modifiers::none()),
                window,
                cx,
            );
            assert!(view.drag.is_none());
            let after_pan = view.shared.borrow().camera.center();
            assert_ne!(before_pan, after_pan);

            // Wheel zooms to cursor; Ctrl+wheel applies a 0.25x step factor.
            let zoom_pos = bounds.center();
            view.reset_zoom(cx);
            assert!((view.shared.borrow().camera.zoom() - 1.0).abs() < 1e-6);
            view.on_viewport_scroll(&scroll_event(zoom_pos, 1.0, false), window, cx);
            let normal_zoom = view.shared.borrow().camera.zoom();
            view.reset_zoom(cx);
            assert!((view.shared.borrow().camera.zoom() - 1.0).abs() < 1e-6);
            view.on_viewport_scroll(&scroll_event(zoom_pos, 1.0, true), window, cx);
            let ctrl_zoom = view.shared.borrow().camera.zoom();
            assert!(normal_zoom > 1.0 && ctrl_zoom > 1.0);
            let normal_steps = normal_zoom.ln();
            let ctrl_steps = ctrl_zoom.ln();
            assert!(
                ((ctrl_steps / normal_steps) - 0.25).abs() < 1e-3,
                "Ctrl+wheel should scale wheel steps by 0.25: normal {normal_zoom}, ctrl {ctrl_zoom}"
            );
        });
    });
}

#[test]
fn getcell_retry_preserves_selection_is_bounded_and_recovers() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, _| {
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let first_cell = frame.cells[0];
            let second_cell = frame.cells[1];
            let t0 = Instant::now();

            view.select_cell(first_cell.cell_id);
            let selection_before = view
                .shared
                .borrow()
                .selection
                .clone()
                .expect("selection after click");
            let selection_ref = selection_before.reference.clone();
            let pending = view
                .pending_cell_query
                .clone()
                .expect("initial GetCell request");
            assert_eq!(pending.attempt, 1);
            let query_key = (
                pending.snapshot.tick,
                pending.snapshot.revision,
                pending.cell_id,
            );
            assert_eq!(query_key, (frame.tick, frame.revision, first_cell.cell_id));

            // First retryable failure: schedule attempt 2, keep selection/cache clean.
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Err(retryable_error()),
                },
                t0,
            );
            assert!(view.pending_cell_query.is_none());
            assert!(view.cell_details.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(|s| &s.reference),
                Some(&selection_ref)
            );
            let retry = view.pending_cell_query_retry.expect("scheduled retry");
            assert_eq!(retry.key, query_key);
            assert_eq!(retry.next_attempt, 2);
            assert_eq!(
                retry.not_before,
                t0 + VitageneDesktop::cell_query_retry_delay(1)
            );

            // Before backoff expiry, no duplicate query is sent.
            view.maybe_query_cell_details(t0 + Duration::from_millis(1));
            assert!(view.pending_cell_query.is_none());
            assert_eq!(
                view.pending_cell_query_retry
                    .map(|retry| retry.next_attempt),
                Some(2)
            );

            // At backoff expiry, attempt 2 is sent once; selection is unchanged.
            view.maybe_query_cell_details(retry.not_before + Duration::from_millis(1));
            let pending2 = view.pending_cell_query.clone().expect("retry request");
            assert_eq!(pending2.attempt, 2);
            assert_ne!(pending2.request_id, pending.request_id);
            assert_eq!(pending2.snapshot, pending.snapshot);
            assert!(view.pending_cell_query_retry.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(first_cell.cell_id)
            );

            // Second retryable failure schedules attempt 3; third exhausts budget.
            let t1 = retry.not_before + Duration::from_millis(1);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending2.request_id,
                    result: Err(retryable_error()),
                },
                t1,
            );
            let retry2 = view.pending_cell_query_retry.expect("second retry");
            assert_eq!(retry2.next_attempt, 3);
            view.maybe_query_cell_details(retry2.not_before + Duration::from_millis(1));
            let pending3 = view.pending_cell_query.clone().expect("third request");
            assert_eq!(pending3.attempt, MAX_CELL_QUERY_ATTEMPTS);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending3.request_id,
                    result: Err(retryable_error()),
                },
                retry2.not_before + Duration::from_millis(1),
            );
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());
            assert_eq!(
                view.last_cell_query_error.as_ref().map(|e| e.code),
                Some(SimErrorCode::Busy)
            );
            assert!(view.cell_details.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(first_cell.cell_id)
            );

            // Bounded: no further request for the exhausted snapshot key.
            view.maybe_query_cell_details(Instant::now() + Duration::from_secs(60));
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());

            // Changing selection resets correlation; a late reply for the old
            // request is ignored and cannot corrupt the new selection.
            view.select_cell(second_cell.cell_id);
            let pending_new = view
                .pending_cell_query
                .clone()
                .expect("new selection query");
            assert_eq!(pending_new.cell_id, second_cell.cell_id);
            assert_ne!(pending_new.request_id, pending3.request_id);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending3.request_id,
                    result: Err(retryable_error()),
                },
                Instant::now(),
            );
            assert!(view.pending_cell_query.is_some());
            assert!(view.last_cell_query_error.is_none());
            assert!(view.cell_details.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(second_cell.cell_id)
            );

            // A valid reply for the current request caches details, clears error
            // state and never resets the selection.
            let details = valid_cell_details(pending_new.snapshot.clone(), &second_cell);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending_new.request_id,
                    result: Ok(SimReplyResultV1::Cell(details.clone())),
                },
                Instant::now(),
            );
            let cached = view.cell_details.as_ref().expect("cached details");
            assert_eq!(cached.details, details);
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());
            assert!(view.last_cell_query_error.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(second_cell.cell_id)
            );
            let hud = view.hud();
            let selected = hud.selected.as_ref().expect("selected HUD state");
            assert!(selected.details.as_ref().is_some_and(|d| d.matches_current));
            assert!(selected.query_note.contains("live committed snapshot"));

            // Once cached for this snapshot, no duplicate query is issued.
            view.maybe_query_cell_details(Instant::now() + Duration::from_secs(1));
            assert!(view.pending_cell_query.is_none());
        });
    });
}

#[test]
fn getcell_non_retryable_error_is_terminal_until_selection_or_frame_changes() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, _| {
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let cell_id = frame.cells[0].cell_id;
            view.select_cell(cell_id);
            let pending = view.pending_cell_query.clone().expect("initial query");
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Err(non_retryable_error()),
                },
                Instant::now(),
            );
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());
            assert_eq!(
                view.last_cell_query_error.as_ref().map(|e| e.code),
                Some(SimErrorCode::NotFound)
            );
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(cell_id)
            );
            let hud = view.hud();
            let selected = hud.selected.as_ref().unwrap();
            assert!(selected.query_note.contains("GetCell error"));
            assert!(
                selected
                    .query_error
                    .as_ref()
                    .is_some_and(|text| text.contains("non-retryable"))
            );

            // Non-retryable failure is not retried for the same snapshot.
            view.maybe_query_cell_details(Instant::now() + Duration::from_secs(10));
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());

            // The next committed frame with the same selection starts a fresh query.
            let frame2 = inject_frame(view, &world, 2, 1, 1, SimState::Paused);
            assert!(frame2.cells.iter().any(|cell| cell.cell_id == cell_id));
            view.maybe_query_cell_details(Instant::now());
            let pending_new = view
                .pending_cell_query
                .clone()
                .expect("fresh query for new frame");
            assert_eq!(pending_new.snapshot.tick, 1);
            assert_eq!(pending_new.attempt, 1);
            assert!(view.last_cell_query_error.is_none());
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(SelectionState::cell_id),
                Some(cell_id)
            );
        });
    });
}

#[test]
fn world_rect_constant_is_still_valid_for_empty_frame_bounds() {
    // Sanity guard for the empty-frame fallback used by Home/Fit.
    assert!(WORLD_BOUNDS.is_valid());
}

#[test]
fn genome_viewer_and_live_debugger_state_are_headless_and_honest() {
    assert!(DEBUGGER_UNAVAILABLE_ROWS.len() >= 4);
    for (label_key, value_key) in DEBUGGER_UNAVAILABLE_ROWS {
        for language in Language::ALL {
            let value = tr(language, value_key);
            let label = tr(language, label_key);
            assert!(!value.contains("⟦missing:"));
            assert!(!value.contains("⟦EN fallback:"));
            assert!(!label.contains("⟦missing:"));
            assert!(!label.contains("⟦EN fallback:"));
            assert!(!label.is_empty());
        }
        assert_eq!(tr(Language::En, value_key), "Unavailable in v1");
    }
    let labels: Vec<String> = DEBUGGER_UNAVAILABLE_ROWS
        .iter()
        .map(|(label_key, _)| tr(Language::En, label_key))
        .collect();
    assert!(labels.iter().any(|l| l.contains("GetCellVm")));
    assert!(labels.iter().any(|l| l.contains("Sensors")));
    assert!(labels.iter().any(|l| l.contains("ActionResolution")));
    assert!(labels.iter().any(|l| l.contains("Regulation")));

    assert!(TraceMode::Off.filter(7).is_none());
    let summary = TraceMode::Summary.filter(7).unwrap();
    assert_eq!(summary.cell_ids, vec![7]);
    assert!(
        !summary.include_registers && !summary.include_memory_writes && !summary.include_intents
    );
    let instructions = TraceMode::Instructions.filter(7).unwrap();
    assert!(
        !instructions.include_registers
            && !instructions.include_memory_writes
            && !instructions.include_intents
    );
    let changes = TraceMode::StateChanges.filter(7).unwrap();
    assert!(changes.include_registers && changes.include_memory_writes);
    assert!(!changes.include_intents);
    let full = TraceMode::Full.filter(7).unwrap();
    assert!(full.include_registers && full.include_memory_writes && full.include_intents);

    for kind in BreakpointSpecKindV1::ALL {
        let spec = breakpoint_spec_for_kind(*kind, 42);
        assert_eq!(spec.cell_id(), 42);
        assert_eq!(spec.kind(), *kind);
        assert!(format_breakpoint_spec(&spec).contains("cell 42"));
    }
    assert_eq!(
        genome_preview_hex(&[0x56, 0x47, 0x45, 0x4E, 0x01], 3),
        "56 47 45 …"
    );
    assert_eq!(genome_preview_hex(&[0xAB, 0xCD], 8), "AB CD");

    let (mut app, mut window) = open_desktop(4);
    let world = DemoWorld::new(4);
    window.update(|view, window, cx| {
        let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
        let cell_id = frame.cells[0].cell_id;
        view.select_cell(cell_id);
        assert_eq!(view.selected_cell_id(), Some(cell_id));
        assert!(view.genome_view.genome.is_none());
        assert!(view.genome_view.last_error.is_none());

        let genome = GenomeRefV1::new(1, Digest::from_bytes([0x42; 32]));
        view.apply_genome_result(GenomeResultV1 {
            genome: genome.clone(),
            genome_bytes: vec![0x56, 0x47, 0x45, 0x4E, 0x01, 0x00],
        });
        view.apply_disassembly_result(
            genome.clone(),
            vec![DisassemblyInstructionV1 {
                address: 0,
                raw_word: 0x3400_0000,
                mnemonic: "LOAD".to_string(),
                operands: "R0, #1".to_string(),
            }],
        );
        assert_eq!(view.genome_view.bytes_len, Some(6));
        assert!(
            view.genome_view
                .bytes_preview
                .starts_with("56 47 45 4E 01 00")
        );
        assert_eq!(view.genome_view.instructions.len(), 1);
        assert_eq!(view.genome_view.genome.as_ref(), Some(&genome));

        let entry = TraceEntryV1 {
            sequence: 1,
            tick: 2,
            cell_id,
            genome: genome.clone(),
            gene_index: 0,
            ip_before: 0,
            instruction_word: 0x3400_0000,
            flags_before: 0,
            flags_after: 0,
            fuel_before: 1000,
            fuel_after: 900,
            energy_before_q16_16: 1000,
            energy_after_q16_16: 900,
            register_deltas: Vec::new(),
            memory_deltas: Vec::new(),
            intent: Some(13),
            fault: None,
        };
        view.live_debugger.mode = TraceMode::Instructions;
        view.live_debugger.subscription = Some(TraceSubscriptionV1 {
            subscription_id: SubscriptionId(9),
            capacity: 64,
        });
        view.live_debugger.subscription_cell = Some(cell_id);
        view.live_debugger.pages_in_refresh = 0;
        let page = TracePageV1 {
            subscription_id: SubscriptionId(9),
            world_epoch: 0,
            branch_id: BranchId::from_bytes(*b"branch-000000001"),
            capacity: 64,
            dropped_count: 3,
            entries: vec![entry.clone()],
            next_cursor: None,
        };
        view.apply_trace_page(page);
        assert_eq!(view.live_debugger.entries.len(), 1);
        assert_eq!(view.live_debugger.dropped_count, 3);
        assert_eq!(view.live_debugger.pages_in_refresh, 0);

        // Breakpoint add/remove correlation updates the persistent list.
        let spec = BreakpointSpecV1::Fault { cell_id };
        view.live_debugger.pending_debug.push((
            77,
            PendingDebugAction::AddBreakpoint {
                spec,
                enabled: true,
            },
        ));
        view.handle_debug_reply(DebugReply {
            request_id: 77,
            result: Ok(Some(SimReplyResultV1::Breakpoint(
                vitagene_protocol::sim::BreakpointResultV1 {
                    breakpoint_id: BreakpointId(5),
                },
            ))),
        });
        assert_eq!(view.live_debugger.breakpoints.len(), 1);
        assert_eq!(view.live_debugger.breakpoints[0].id, BreakpointId(5));
        view.live_debugger.pending_debug.push((
            78,
            PendingDebugAction::RemoveBreakpoint {
                breakpoint_id: BreakpointId(5),
            },
        ));
        view.handle_debug_reply(DebugReply {
            request_id: 78,
            result: Ok(None),
        });
        assert!(view.live_debugger.breakpoints.is_empty());

        // Events update hit/drop state; other DTO gaps stay explicit.
        view.handle_debug_event(SimEventV1 {
            world_id: WorldId::from_bytes(*b"vitagene-genesis"),
            branch_id: BranchId::from_bytes(*b"branch-000000001"),
            world_epoch: 0,
            tick: 2,
            sequence: 1,
            payload: SimEventPayloadV1::BreakpointHit(BreakpointHitEventV1 {
                breakpoint_id: BreakpointId(5),
                cell_id,
                gene_index: 0,
                ip: 0,
                hit_tick: 2,
            }),
        });
        view.handle_debug_event(SimEventV1 {
            world_id: WorldId::from_bytes(*b"vitagene-genesis"),
            branch_id: BranchId::from_bytes(*b"branch-000000001"),
            world_epoch: 0,
            tick: 2,
            sequence: 2,
            payload: SimEventPayloadV1::TraceDropped(TraceDroppedEventV1 {
                subscription_id: SubscriptionId(9),
                dropped_count: 4,
                oldest_available_sequence: 2,
            }),
        });
        assert_eq!(view.live_debugger.last_breakpoint_hit.unwrap().hit_tick, 2);
        assert_eq!(
            view.live_debugger.last_trace_dropped.unwrap().dropped_count,
            4
        );
        assert_eq!(view.live_debugger.dropped_count, 4);
        assert!(!view.has_pending_debug_work());

        // Explicit demo-backend debug commands fail honestly (no fake trace).
        let before = view.live_debugger.last_error.clone();
        view.send_set_breakpoint(spec, true);
        assert!(view.has_pending_debug_work());
        assert_eq!(view.live_debugger.last_error, before);
        let _ = cx;
        let _ = window;
    });
    window.draw();
    close_desktop(&mut app, window);
}

fn test_field_snapshot(tick: u64, include_reserved: bool) -> WorldSnapshot {
    let make_layer =
        |id: u32, field_id: u16, layer: u16, tick: u64, scale: FieldScale| RenderFieldLayer {
            id,
            bounds: WorldRect::new(-100.0, -100.0, 100.0, 100.0),
            width: 2,
            height: 1,
            values: vec![0, 255],
            opacity: 0.5,
            field_id,
            layer,
            channel: 3,
            units: "mg/L".to_string(),
            range: FieldRange::new(0, 65_536),
            scale,
            derived: true,
            tick,
        };
    let mut snapshot = WorldSnapshot::new(tick);
    snapshot.field_layers = vec![
        make_layer(1, 30, 0, tick, FieldScale::Absolute),
        make_layer(2, 10, 0, tick, FieldScale::Absolute),
        make_layer(3, 20, 1, tick, FieldScale::Absolute),
    ];
    if include_reserved {
        snapshot
            .field_layers
            .push(make_layer(4, 99, 0, tick, FieldScale::Relative));
    }
    snapshot
}

#[test]
fn field_overlay_hud_reports_unavailable_and_limits_metadata_layers() {
    let world = DemoWorld::new(2);
    let frame = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    let empty_snapshot = WorldSnapshot::new(0);

    // Current SimFrameV1 v1 has no field tiles: honest Unavailable, no pixels
    // while the live GetField v2 reply is pending/absent.
    let empty = VitageneDesktop::field_overlay_hud(Some(&frame), Some(&empty_snapshot));
    assert!(!empty.available);
    assert!(empty.legends.is_empty());
    assert!(empty.status.contains("GetField"));
    assert!(empty.source_note.contains("metadata") || empty.source_note.contains("zero"));

    // Tiles present without metadata are still unavailable (no fabricated range/units).
    let mut with_tiles = frame.clone();
    with_tiles
        .field_tiles
        .push(vitagene_protocol::dto::FieldTileV1::zeros(1, 0, 0, 0));
    with_tiles.summary.field_tile_count = 1;
    let tile_state = VitageneDesktop::field_overlay_hud(Some(&with_tiles), Some(&empty_snapshot));
    assert!(!tile_state.available);
    assert!(tile_state.status.contains("1 field tile(s) present"));
    assert!(tile_state.status.contains("metadata"));
    assert!(tile_state.status.contains("GetField"));

    // Metadata-backed snapshot: Absolute scale, legend fields, 1-2 layer limit.
    let snapshot = test_field_snapshot(5, false);
    let planned = VitageneDesktop::field_overlay_hud(None, Some(&snapshot));
    assert!(planned.available);
    assert_eq!(planned.max_layers, 2);
    assert_eq!(planned.legends.len(), 2);
    assert_eq!(planned.skipped_due_to_limit, 1);
    assert_eq!(planned.legends[0].field_id, 10);
    assert_eq!(planned.legends[1].field_id, 20);
    assert_eq!(planned.legends[0].scale_label, "ABSOLUTE");
    assert!(planned.legends[0].format_line().contains("mg/L"));
    assert!(planned.legends[0].format_line().contains("RANGE"));
    assert!(planned.legends[0].format_line().contains("DERIVED YES"));

    // A stale layer tick is marked in the legend, not silently blended.
    let mut stale_snapshot = snapshot.clone();
    stale_snapshot.tick = 9;
    let stale = VitageneDesktop::field_overlay_hud(None, Some(&stale_snapshot));
    assert!(stale.legends[0].stale);
    assert!(stale.legends[0].format_metadata().contains("STALE"));

    // Reserved scales are reported unavailable, never rendered as if Absolute.
    let with_reserved = test_field_snapshot(5, true);
    let reserved = VitageneDesktop::field_overlay_hud(None, Some(&with_reserved));
    assert!(reserved.available);
    assert_eq!(reserved.legends.len(), 2);
    assert!(!reserved.unavailable.is_empty());
    assert!(
        reserved
            .unavailable
            .iter()
            .any(|line| line.contains("99/0"))
    );
    assert!(
        reserved
            .unavailable
            .iter()
            .any(|line| line.contains("reserved"))
    );
}

#[test]
fn field_layer_history_drops_edits_before_carrying_pixels_to_another_revision() {
    with_desktop(2, |window| {
        let world = DemoWorld::new(2);
        window.update(|view, _, _| {
            let seed_layer = |view: &mut VitageneDesktop, frame: &SimFrameV1| {
                let key = FieldRequestKey {
                    world_epoch: frame.world_epoch,
                    branch_id: frame.branch_id,
                    tick: frame.tick,
                    revision: frame.revision,
                    field_id: 0,
                };
                let mut layer = test_field_snapshot(frame.tick, false)
                    .field_layers
                    .remove(0);
                layer.id = u32::from(key.field_id);
                layer.field_id = key.field_id;
                assert!(view.field_layers.apply_layer(key, layer));
                view.frames
                    .set_field_layers(view.field_layers.selected_layers());
                view.field_layers.mark_pending(123, 1);
            };

            let first = inject_frame(view, &world, 1, 7, 10, SimState::Running);
            seed_layer(view, &first);
            inject_frame(view, &world, 2, 9, 12, SimState::Running);
            assert_eq!(view.frames.current_snapshot.field_layers[0].tick, 7);
            assert!(view.field_layers.has_pending(123));

            let edit = inject_frame(view, &world, 3, 9, 13, SimState::Paused);
            assert!(view.frames.current_snapshot.field_layers.is_empty());
            assert!(view.frames.previous_snapshot.field_layers.is_empty());
            assert!(view.field_layers.selected_layers().is_empty());
            assert!(!view.field_layers.has_pending(123));
            assert_eq!(view.field_layers.selected, [0, 1]);

            seed_layer(view, &edit);
            inject_frame(view, &world, 4, 12, 17, SimState::Running);
            assert!(view.frames.current_snapshot.field_layers.is_empty());
            assert!(view.field_layers.layers.is_empty());
        });
    });
}

#[test]
fn field_overlay_hud_names_the_rectangular_grid_and_pixel_limit() {
    let mut snapshot = test_field_snapshot(5, false);
    snapshot.field_layers.truncate(1);
    snapshot.field_layers[0].width = 513;
    snapshot.field_layers[0].height = 512;
    for language in [Language::Ru, Language::En] {
        let hud = VitageneDesktop::field_overlay_hud_for(language, None, Some(&snapshot));
        assert!(!hud.available);
        assert!(hud.status.contains("513×512"), "{}", hud.status);
        assert!(hud.status.contains("262144"), "{}", hud.status);
        assert!(hud.legends.is_empty());
    }
}

#[test]
fn cell_color_modes_are_headless_deterministic_and_non_color() {
    let (mut app, mut window) = open_desktop(4);
    let world = DemoWorld::new(4);
    window.update(|view, _window, cx| {
        let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
        let cell_id = frame.cells[0].cell_id;
        view.set_color_mode(CellColorMode::GenomeHash, cx);
        view.select_cell(cell_id);
        assert_eq!(view.color_mode, CellColorMode::GenomeHash);
        assert_eq!(view.shared.borrow().color_mode, CellColorMode::GenomeHash);

        // Before GetCell: genome digest is unavailable, never guessed from kind.
        let hud = view.hud();
        let initial = hud.selected_visual.as_ref().expect("selected visual style");
        assert!(!initial.available);
        assert!(initial.label.contains("GENOME Unavailable"));
        assert_eq!(initial.pattern.label(), "dashed ring");
        assert!(!contains_role_class_label(&initial.label));
        assert!(!hud.field_overlay.available);
        assert!(hud.field_overlay.status.contains("GetField"));
        assert!(hud.field_overlay.status.contains("UNAVAILABLE"));

        // Committed GetCell details supply digest + integrity for the selected cell.
        let snapshot = SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        };
        let details = valid_cell_details(snapshot.clone(), &frame.cells[0]);
        let digest = *details.genome.digest.as_bytes();
        view.cell_details = Some(CachedCellDetails { snapshot, details });
        view.refresh_selected_genome_slot();
        let expected_slot = genome_palette_slot(&digest, 1);
        assert_eq!(
            view.shared.borrow().selected_genome_slot,
            Some((cell_id, expected_slot))
        );

        let genome_hud = view.hud();
        let genome_style = genome_hud.selected_visual.as_ref().unwrap();
        assert!(genome_style.available);
        assert!(genome_style.label.contains("GENOME 11111111"));
        assert!(genome_style.label.contains("palette v1"));
        assert_eq!(genome_style.palette_version, 1);
        assert_eq!(genome_style.pattern.label(), "solid");

        // Explicit mode switches are UI-local and update shared viewport state.
        view.set_color_mode(CellColorMode::EnergyRawEmax, cx);
        assert_eq!(view.color_mode, CellColorMode::EnergyRawEmax);
        assert_eq!(
            view.shared.borrow().color_mode,
            CellColorMode::EnergyRawEmax
        );
        let energy = view.hud();
        let energy_style = energy.selected_visual.as_ref().unwrap();
        assert!(!energy_style.available);
        assert!(energy_style.label.contains("E_max Unavailable"));
        assert!(energy_style.label.contains("raw"));
        assert_eq!(energy_style.pattern.label(), "dashed ring");

        view.set_color_mode(CellColorMode::DamageVsMutation, cx);
        let damage = view.hud();
        let damage_style = damage.selected_visual.as_ref().unwrap();
        assert!(damage_style.available);
        assert!(damage_style.label.contains("DAMAGE"));
        assert!(damage_style.label.contains("integrity raw 65536"));
        assert!(
            damage_style
                .secondary_label
                .as_deref()
                .unwrap()
                .contains("MUTATION Unavailable")
        );

        view.set_color_mode(CellColorMode::ObservedBehavior, cx);
        let behavior = view.hud();
        let behavior_style = behavior.selected_visual.as_ref().unwrap();
        assert!(!behavior_style.available);
        assert!(behavior_style.label.contains("Unavailable"));
        assert!(behavior_style.label.contains("roles are never inferred"));
        assert!(!contains_role_class_label(&behavior_style.label));

        // Non-color lifecycle status: unknown is explicit, never inferred.
        let lifecycle = CellLifecycleStatus::Unknown;
        assert!(!lifecycle.is_available());
        assert!(lifecycle.label().contains("Unavailable"));
        assert!(!lifecycle.glyph().is_empty());
        assert_eq!(CellLifecycleStatus::default(), CellLifecycleStatus::Unknown);
    });
    window.draw();
    close_desktop(&mut app, window);
}

#[test]
fn bond_visual_hud_reports_honest_unavailable_channels() {
    let world = DemoWorld::new(6);
    let frame = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    let hud = VitageneDesktop::bond_overlay_hud(Some(&frame));
    assert_eq!(hud.bond_count, frame.bonds.len());
    assert!(hud.strain_note.contains("not physical tension"));
    for line in hud.availability.lines() {
        assert!(
            line.contains("Unavailable"),
            "bond channel must be explicit in v1: {line}"
        );
    }
    assert!(hud.availability.tension.contains("strain"));
    assert!(hud.availability.signal.contains("EMIT/RECEIVE"));
    assert!(hud.availability.transport.contains("TRANSFER"));
}

#[test]
fn cpu_field_renderimage_path_prepaints_valid_layers_and_honors_limit() {
    let (mut app, mut window) = open_desktop(2);
    let snapshot = Arc::new(test_field_snapshot(5, true));
    window.update(|view, _window, _cx| {
        view.frames.previous_snapshot = Arc::clone(&snapshot);
        view.frames.current_snapshot = snapshot;
        view.frames.current_frame = None;
    });
    window.draw();
    window.update(|view, _window, _cx| {
        let shared = view.shared.borrow();
        // 3 valid layers + 1 reserved; only the first 2 valid layers render.
        assert_eq!(shared.field_legends.len(), 2);
        assert_eq!(shared.field_skipped_due_to_limit, 1);
        assert_eq!(shared.field_unavailable.len(), 1);
        assert!(shared.field_unavailable[0].contains("99/0"));
        assert_eq!(shared.field_legends[0].field_id, 10);
        assert_eq!(shared.field_legends[1].field_id, 20);
        // Both images must already match their legends in this frame.
        assert_eq!(shared.field_images.len(), 2);
        for legend in &shared.field_legends {
            let image = &shared.field_images[&(legend.field_id, legend.layer)];
            assert_eq!(image.tick, legend.tick);
        }
    });
    close_desktop(&mut app, window);
}

#[test]
fn selection_rebinds_to_each_accepted_frame_and_stays_live_until_absent() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, _| {
            let frame0 = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let cell_id = frame0.cells[0].cell_id;
            view.select_cell(cell_id);
            assert_eq!(
                view.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .unwrap()
                    .reference
                    .tick,
                0
            );

            // A running frame advances the selection reference/cell/bond count
            // instead of leaving the reference on the click-time snapshot.
            let frame1 = inject_frame(view, &world, 2, 30, 30, SimState::Running);
            let expected = *frame1
                .cells
                .iter()
                .find(|cell| cell.cell_id == cell_id)
                .expect("selected cell present in live frame");
            let selection = view.shared.borrow().selection.clone().unwrap();
            assert_eq!(selection.reference.tick, 30);
            assert_eq!(selection.reference.revision, 30);
            assert_eq!(selection.reference.cell_id, cell_id);
            assert_eq!(selection.frame_id, 2);
            assert_eq!(selection.frame_state, SimState::Running);
            assert_eq!(selection.cell, expected);
            assert_eq!(selection.bond_count, cell_bond_count(&frame1, cell_id));

            let hud = view.hud();
            let selected = hud.selected.as_ref().expect("live selection");
            assert!(selected.current_present);
            assert!(!selected.stale);
            assert_eq!(selected.cell.energy_q16_16, expected.energy_q16_16);
            let live = VitageneDesktop::selection_visual(selected.current_present, selected.stale);
            assert_eq!(live.glyph, "✓");
            assert!(live.label.contains("LIVE"));
            assert!(!live.dashed);

            // Absence in a later frame is the only source of a STALE/DEAD cue;
            // the previous snapshot data is retained for display.
            let mut absent = world.build_frame(3, 60, 60, SimState::Running, 1, 1);
            absent.cells.retain(|cell| cell.cell_id != cell_id);
            absent.summary.cell_count = absent.cells.len() as u32;
            view.accept_delivery(
                FrameDelivery {
                    frame: Arc::new(absent),
                    gap: None,
                },
                true,
                Instant::now(),
            );
            let hud = view.hud();
            let selected = hud.selected.as_ref().expect("absent selection kept");
            assert!(!selected.current_present);
            assert!(selected.stale);
            assert_eq!(selected.cell, expected);
            let dead = VitageneDesktop::selection_visual(selected.current_present, selected.stale);
            assert!(dead.label.contains("DEAD") && dead.dashed);
        });
    });
}

#[test]
fn hud_uses_live_energy_and_cached_genome_with_periodic_refresh_label() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, cx| {
            view.set_color_mode(CellColorMode::GenomeHash, cx);
            let frame0 = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let cell_id = frame0.cells[0].cell_id;
            view.select_cell(cell_id);

            let pending = view.pending_cell_query.clone().expect("initial query");
            let mut details = valid_cell_details(pending.snapshot.clone(), &frame0.cells[0]);
            details.integrity_q16_16 = 42_000;
            details.energy_q16_16 = 1;
            details.genome = GenomeRefV1::new(1, Digest::from_bytes([0x2A; 32]));
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Ok(SimReplyResultV1::Cell(details.clone())),
                },
                Instant::now(),
            );

            // Advance the live frame without issuing a new GetCell yet.
            let frame1 = inject_frame(view, &world, 2, 5, 5, SimState::Running);
            let live_cell = *frame1
                .cells
                .iter()
                .find(|cell| cell.cell_id == cell_id)
                .unwrap();
            let hud = view.hud();
            let selected = hud.selected.as_ref().unwrap();
            assert!(selected.current_present);
            assert!(!selected.stale);
            assert_eq!(selected.cell.energy_q16_16, live_cell.energy_q16_16);
            let cached_rel = selected.details.as_ref().expect("cached details");
            assert!(!cached_rel.matches_current);
            assert!(selected.query_note.contains("periodic refresh"));
            assert!(!selected.query_note.contains("frame advanced"));
            assert!(!selected.query_note.contains("cached snapshot"));

            // Energy/ring come from the live frame; genome digest and integrity
            // come from the latest cached GetCell details.
            let input = VitageneDesktop::selected_visual_input(selected);
            assert_eq!(input.energy_q16_16, Some(live_cell.energy_q16_16));
            assert_eq!(input.genome_digest, Some(*details.genome.digest.as_bytes()));
            assert_eq!(input.integrity_q16_16, Some(42_000));
            let visual = hud.selected_visual.as_ref().expect("selected visual");
            assert!(visual.label.contains("GENOME 2A2A2A2A"));
        });
    });
}

#[test]
fn getcell_refresh_skips_while_running_and_is_immediate_on_pause_step() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, _| {
            let frame0 = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let cell_id = frame0.cells[0].cell_id;
            view.select_cell(cell_id);

            let mut queried_ticks = Vec::new();
            let pending = view.pending_cell_query.clone().expect("initial request");
            queried_ticks.push(pending.snapshot.tick);
            let details = valid_cell_details(pending.snapshot.clone(), &frame0.cells[0]);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Ok(SimReplyResultV1::Cell(details)),
                },
                Instant::now(),
            );

            for tick in 1..=90u64 {
                inject_frame(view, &world, tick + 1, tick, tick, SimState::Running);
                view.maybe_query_cell_details(Instant::now());
                assert!(
                    view.pending_cell_query.is_none(),
                    "running frames must not issue GetCell (it would race the host snapshot)"
                );
                assert!(view.pending_cell_query_retry.is_none());
                assert!(view.last_cell_query_error.is_none());
            }
            assert_eq!(queried_ticks, vec![0]);

            // A racing GetCell reply from before Play that returns StaleSnapshot
            // while the world is running is dropped silently (no retry banner,
            // no inspector jitter).
            let running_frame = inject_frame(view, &world, 95, 91, 91, SimState::Running);
            view.pending_cell_query = Some(PendingCellQuery {
                request_id: 777,
                cell_id,
                snapshot: SnapshotRefV1 {
                    world_epoch: running_frame.world_epoch,
                    branch_id: running_frame.branch_id,
                    tick: 90,
                    revision: 90,
                    snapshot_token: None,
                },
                attempt: 1,
            });
            view.handle_query_reply(
                QueryReply {
                    request_id: 777,
                    result: Err(SimErrorV1 {
                        code: SimErrorCode::StaleSnapshot,
                        retryable: true,
                        detail: "snapshot does not match committed state".to_owned(),
                    }),
                },
                Instant::now(),
            );
            assert!(view.pending_cell_query.is_none());
            assert!(view.pending_cell_query_retry.is_none());
            assert!(view.last_cell_query_error.is_none());
            let hud = view.hud();
            let selected = hud.selected.as_ref().expect("selection retained");
            assert!(selected.query_error.is_none());
            assert!(
                selected
                    .query_note
                    .contains("periodic refresh pauses while running")
            );
            assert!(!selected.query_note.contains("GETCELL RETRY"));

            // Paused and stepping frames fetch the exact snapshot immediately.
            let paused = inject_frame(view, &world, 96, 92, 92, SimState::Paused);
            view.maybe_query_cell_details(Instant::now());
            let pending = view
                .pending_cell_query
                .clone()
                .expect("paused frame queries immediately");
            assert_eq!(pending.snapshot.tick, 92);
            let cell = paused
                .cells
                .iter()
                .find(|cell| cell.cell_id == cell_id)
                .unwrap();
            let details = valid_cell_details(pending.snapshot.clone(), cell);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Ok(SimReplyResultV1::Cell(details)),
                },
                Instant::now(),
            );

            let stepping = inject_frame(view, &world, 97, 93, 93, SimState::Stepping);
            view.maybe_query_cell_details(Instant::now());
            let pending = view
                .pending_cell_query
                .clone()
                .expect("step frame queries immediately");
            assert_eq!(pending.snapshot.tick, 93);
            let cell = stepping
                .cells
                .iter()
                .find(|cell| cell.cell_id == cell_id)
                .unwrap();
            let details = valid_cell_details(pending.snapshot.clone(), cell);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Ok(SimReplyResultV1::Cell(details)),
                },
                Instant::now(),
            );
            assert!(view.pending_cell_query.is_none());
        });
    });
}

#[test]
fn inspector_section_summaries_are_data_derived_and_defaults_collapse_verbose_blocks() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _window, _cx| {
            view.ui.visual.dev_mode = true;
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            let cell = frame.cells[0];
            view.select_cell(cell.cell_id);

            // Entering cell mode folds world controls and the debugger.
            for section in [
                InspectorSection::Camera,
                InspectorSection::VisualEncoding,
                InspectorSection::LiveDebugger,
                InspectorSection::FrameSource,
                InspectorSection::FieldOverlays,
                InspectorSection::Bonds,
                InspectorSection::Unavailable,
            ] {
                assert!(
                    view.ui.is_inspector_section_collapsed(section),
                    "{} should default collapsed",
                    section.id()
                );
            }
            for section in [
                InspectorSection::Selection,
                InspectorSection::GetCell,
                InspectorSection::SimFrame,
                InspectorSection::GenomeViewer,
            ] {
                assert!(
                    !view.ui.is_inspector_section_collapsed(section),
                    "{} should default expanded",
                    section.id()
                );
            }

            let hud = view.hud();
            let selected = hud.selected.as_ref().expect("selected cell view");
            let energy = format!("{:.3}", selected.cell.energy_q16_16 as f32 / 65_536.0);
            let selection = view.inspector_section_summary(&hud, InspectorSection::Selection);
            assert!(selection.contains("6"));
            assert!(selection.contains(&energy));

            let getcell = view.inspector_section_summary(&hud, InspectorSection::GetCell);
            assert!(getcell.contains("query in flight"));
            assert!(getcell.contains(&format!("1/{}", MAX_CELL_QUERY_ATTEMPTS)));

            let simframe = view.inspector_section_summary(&hud, InspectorSection::SimFrame);
            assert!(simframe.contains(&format!("0x{:04X}", cell.visual_flags)));
            assert!(simframe.contains(&format!("{} bond(s)", selected.bond_count)));

            let camera = view.inspector_section_summary(&hud, InspectorSection::Camera);
            assert!(camera.contains(&format!("{:.2}×", hud.zoom)));

            let source = view.inspector_section_summary(&hud, InspectorSection::FrameSource);
            assert!(source.contains("SYNTHETIC DEMO FALLBACK"));
            assert!(source.contains("8 live cells"));

            let visual = view.inspector_section_summary(&hud, InspectorSection::VisualEncoding);
            assert!(visual.contains(&format!("palette v{CELL_PALETTE_VERSION}")));

            let fields = view.inspector_section_summary(&hud, InspectorSection::FieldOverlays);
            assert!(fields.contains("UNAVAILABLE"));
            assert!(fields.contains(&format!(
                "limit {}/{}",
                hud.field_overlay.max_layers, MAX_FIELD_OVERLAY_LAYERS
            )));

            let bonds = view.inspector_section_summary(&hud, InspectorSection::Bonds);
            assert!(bonds.contains(&format!("{} bond(s)", hud.bond_overlay.bond_count)));
            assert!(bonds.contains("/4 channels"));

            let genome = view.inspector_section_summary(&hud, InspectorSection::GenomeViewer);
            assert!(genome.contains("no genome loaded") || genome.contains("pending"));

            let debugger = view.inspector_section_summary(&hud, InspectorSection::LiveDebugger);
            assert!(debugger.contains("0 entries"));
            assert!(debugger.contains("0 breakpoints"));

            let unavailable = view.inspector_section_summary(&hud, InspectorSection::Unavailable);
            assert!(unavailable.contains(&DEBUGGER_UNAVAILABLE_ROWS.len().to_string()));

            // A committed GetCell reply changes the summary to live + field count.
            let pending = view.pending_cell_query.clone().expect("initial query");
            let details = valid_cell_details(pending.snapshot.clone(), &cell);
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Ok(SimReplyResultV1::Cell(details)),
                },
                Instant::now(),
            );
            let hud = view.hud();
            let live = view.inspector_section_summary(&hud, InspectorSection::GetCell);
            assert!(live.contains("live snapshot"));
            assert!(live.contains(&GETCELL_DETAIL_FIELDS.to_string()));

            // RU summaries use the Russian catalog.
            view.ui.language = Language::Ru;
            let ru = view.inspector_section_summary(&hud, InspectorSection::Selection);
            assert!(ru.contains("метрик"));
            assert!(!ru.contains("⟦"));
        });
        window.draw();
    });
}

#[test]
fn inspector_energy_scale_and_reference_identity_are_not_inferred_from_appearance() {
    let raw = (5.6961_f64 * 65_536.0).round() as i32;
    let ratio = DesktopRuntime::energy_fraction(raw, Some(16 * 65_536)).unwrap();
    assert!((ratio - 0.35600625).abs() < 0.000001);
    assert_eq!(DesktopRuntime::energy_fraction(raw, None), None);
    assert_eq!(DesktopRuntime::energy_fraction(raw, Some(0)), None);
    let arbitrary = GenomeRefV1::new(1, Digest::from_bytes([0x11; 32]));
    assert!(DesktopRuntime::inspector_reference_name(Language::En, &arbitrary).is_none());
}

#[test]
fn inspector_crosses_the_world_cell_boundary_once_and_preserves_manual_layout() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, _, cx| {
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            view.ui.visual.dev_mode = false;
            let world_sections = view.visible_inspector_sections();
            assert_eq!(
                world_sections,
                [
                    InspectorSection::VisualEncoding,
                    InspectorSection::FieldOverlays,
                    InspectorSection::Bonds,
                    InspectorSection::Camera
                ]
            );
            let saved = view.ui.inspector_sections.mask();
            view.select_cell(frame.cells[0].cell_id);
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::VisualEncoding)
            );
            assert_eq!(view.ui.inspector_sections.mask(), saved);
            assert_eq!(
                view.visible_inspector_sections()[..2],
                [InspectorSection::Selection, InspectorSection::GenomeViewer]
            );
            view.toggle_inspector_section(InspectorSection::Camera, cx);
            view.select_cell(frame.cells[1].cell_id);
            assert!(
                !view
                    .ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );
            assert_eq!(view.ui.inspector_section_focus, InspectorSection::Camera);
            view.clear_selection_inner(cx);
            assert_eq!(view.visible_inspector_sections(), world_sections);
            assert!(
                !view
                    .ui
                    .is_inspector_section_collapsed(InspectorSection::VisualEncoding)
            );
            view.select_cell(frame.cells[0].cell_id);
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );
        });
        window.draw();
    });
}

#[test]
fn inspector_critical_notices_stay_visible_and_keyboard_toggles_sections() {
    let world = DemoWorld::new(8);
    with_desktop(8, |window| {
        window.update(|view, window, cx| {
            view.ui.visual.dev_mode = true;
            let frame = inject_frame(view, &world, 1, 0, 0, SimState::Paused);
            set_test_bounds(view);
            window.focus(&view.focus_handle, cx);
            assert!(view.focus_handle.is_focused(window));
            let cell = frame.cells[0];
            view.select_cell(cell.cell_id);

            // Trigger a GetCell retryable error, collapse everything, and check
            // the critical notice is still reported outside the sections.
            let pending = view.pending_cell_query.clone().expect("initial query");
            view.handle_query_reply(
                QueryReply {
                    request_id: pending.request_id,
                    result: Err(retryable_error()),
                },
                Instant::now(),
            );
            view.ui.collapse_all_inspector_sections();
            let hud = view.hud();
            let notices = view.inspector_critical_notices(&hud);
            assert!(
                notices
                    .iter()
                    .any(|notice| notice.contains("GETCELL RETRY") && notice.contains("Busy"))
            );
            assert!(hud.selected.is_some(), "selection status stays available");

            // Genome and debugger errors are also surfaced as critical notices.
            view.genome_view.last_error = Some("GetGenome: Busy · genome busy".to_string());
            view.live_debugger.last_error = Some("GetTrace: Busy · trace busy".to_string());
            let hud = view.hud();
            let notices = view.inspector_critical_notices(&hud);
            assert!(notices.iter().any(|notice| notice.contains("GetGenome")));
            assert!(notices.iter().any(|notice| notice.contains("GetTrace")));

            // Keyboard: focus Inspector, move with arrows, toggle with Enter.
            view.ui.focus.set(FocusRegion::Inspector);
            view.ui.inspector_section_focus = InspectorSection::Camera;
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );
            key_down(view, window, cx, "down", Modifiers::none());
            assert_eq!(
                view.ui.inspector_section_focus,
                InspectorSection::FrameSource
            );
            key_down(view, window, cx, "up", Modifiers::none());
            assert_eq!(view.ui.inspector_section_focus, InspectorSection::Camera);
            let alt = Modifiers {
                alt: true,
                ..Modifiers::none()
            };
            let before_move = view.visible_inspector_sections();
            key_down(view, window, cx, "down", alt);
            assert_ne!(before_move, view.visible_inspector_sections());
            assert_eq!(view.ui.inspector_section_focus, InspectorSection::Camera);
            key_down(view, window, cx, "up", alt);
            assert_eq!(before_move, view.visible_inspector_sections());
            key_down(view, window, cx, "enter", Modifiers::none());
            assert!(
                !view
                    .ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::Selection),
                "sections keep independent collapse state"
            );
            key_down(view, window, cx, "enter", Modifiers::none());
            assert!(
                view.ui
                    .is_inspector_section_collapsed(InspectorSection::Camera)
            );

            // Enter does not toggle sections when another focus region is active.
            view.ui.focus.set(FocusRegion::Viewport);
            let before = view.ui.inspector_sections.clone();
            key_down(view, window, cx, "enter", Modifiers::none());
            assert_eq!(view.ui.inspector_sections, before);

            // Expand/collapse all controls manipulate every section; the
            // inspector still renders with all sections collapsed.
            view.ui.collapse_all_inspector_sections();
            assert!(
                InspectorSection::ALL
                    .iter()
                    .all(|section| view.ui.is_inspector_section_collapsed(*section))
            );
            view.ui.expand_all_inspector_sections();
            assert!(
                InspectorSection::ALL
                    .iter()
                    .all(|section| !view.ui.is_inspector_section_collapsed(*section))
            );
            view.ui.collapse_all_inspector_sections();
            cx.notify();
        });
        window.draw();
    });
}

#[test]
fn modal_backdrop_click_outside_dismisses_and_inside_stays_open() {
    let (mut app, mut window) = open_desktop(2);
    let size = window.update(|_, window, _| window.viewport_size());
    assert!(
        size.width > px(760.0) && size.height > px(100.0),
        "test viewport too small for centered modal test: {size:?}"
    );

    // Clicking the dimmed backdrop outside the centered card closes Settings.
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
    });
    window.draw();
    window.simulate_click(point(px(2.0), px(2.0)), MouseButton::Left);
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(
            view.ui.overlay,
            Overlay::None,
            "outside click must dismiss modal"
        );
    });

    // Clicking inside the card must not dismiss it (shield stops propagation).
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
    });
    window.draw();
    let inside = point(size.width / 2.0, size.height / 2.0);
    window.simulate_click(inside, MouseButton::Left);
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(
            view.ui.overlay,
            Overlay::Settings,
            "inside click must keep modal open"
        );
    });

    // Works for other overlays too (World Wizard card).
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::WorldWizard);
        cx.notify();
    });
    window.draw();
    window.simulate_click(point(px(2.0), px(2.0)), MouseButton::Left);
    window.draw();
    window.update(|view, _, _| assert_eq!(view.ui.overlay, Overlay::None));

    close_desktop(&mut app, window);
}

#[test]
fn modal_blocks_viewport_scroll_zoom_until_dismissed() {
    let (mut app, mut window) = open_desktop(2);
    window.update(|view, _, cx| {
        set_test_bounds(view);
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
    });
    window.draw();
    let scroll_pos = point(px(400.0), px(300.0));
    let delta = point(px(0.0), px(-120.0));

    let zoom_before = window.update(|view, _, _| view.shared.borrow().camera.zoom());
    window.simulate_scroll(scroll_pos, delta);
    window.draw();
    let zoom_with_modal = window.update(|view, _, _| view.shared.borrow().camera.zoom());
    assert!(
        (zoom_with_modal - zoom_before).abs() < 1e-6,
        "modal must block viewport zoom (before {zoom_before}, after {zoom_with_modal})"
    );

    // Same position after closing the modal zooms the world (proves the
    // scroll path itself is live and the guard is what suppressed it).
    window.update(|view, _, cx| {
        view.close_overlay(cx);
    });
    window.draw();
    window.simulate_scroll(scroll_pos, delta);
    window.draw();
    let zoom_after = window.update(|view, _, _| view.shared.borrow().camera.zoom());
    assert!(
        (zoom_after - zoom_with_modal).abs() > 1e-4,
        "viewport should zoom once modal is closed (before {zoom_with_modal}, after {zoom_after})"
    );

    close_desktop(&mut app, window);
}

#[test]
fn field_layer_real_bridge_getfield_returns_live_light_and_nutrients() {
    let dir = std::env::temp_dir().join(format!("vitagene-field-layer-{}", std::process::id()));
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
    let snapshot = SnapshotRefV1 {
        world_epoch: frame.world_epoch,
        branch_id: frame.branch_id,
        tick: frame.tick,
        revision: frame.revision,
        snapshot_token: None,
    };
    let config = bridge.world_configuration(&frame).expect("current world");
    let grid = field_layers::FieldGrid::from_geometry(&config.geometry);
    assert_eq!((grid.width, grid.height), (96, 96));
    let range = grid.tile_range(0, 0).unwrap();
    let req_light = bridge
        .v2_query_field(
            snapshot.clone(),
            0,
            0,
            0,
            0,
            range.max_chunk_x,
            range.max_chunk_y,
            FIELD_QUERY_PAGE_LIMIT,
            None,
        )
        .expect("enqueue GetField light");
    let req_nutrients = bridge
        .v2_query_field(
            snapshot,
            1,
            0,
            0,
            0,
            range.max_chunk_x,
            range.max_chunk_y,
            FIELD_QUERY_PAGE_LIMIT,
            None,
        )
        .expect("enqueue GetField nutrients");

    let mut collected: Vec<V2Reply> = Vec::new();
    for _ in 0..800 {
        collected.extend(bridge.take_v2_results());
        let have_both = [req_light, req_nutrients]
            .iter()
            .all(|id| collected.iter().any(|reply| reply.request_id == *id));
        if have_both {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    for (request_id, field_id) in [(req_light, 0u16), (req_nutrients, 1u16)] {
        let reply = collected
            .iter()
            .find(|reply| reply.request_id == request_id)
            .expect("field reply correlated");
        let result = match &reply.result {
            Ok(V2BridgeResult::FieldTiles(result)) => (**result).clone(),
            other => panic!("unexpected GetField reply: {other:?}"),
        };
        assert_eq!(result.field_id, field_id);
        assert_eq!(result.tiles.len(), 4, "96x96 field in four clipped tiles");
        assert!(!result.catalog.is_empty(), "field catalog attached");
        assert!(
            result
                .catalog
                .iter()
                .any(|entry| entry.field_id == field_id),
            "catalog contains requested layer"
        );
        let layer = grid
            .render_layer(&result)
            .expect("tiles convert to render layer");
        assert_eq!(layer.width, 96);
        assert_eq!(layer.height, 96);
        assert_eq!(layer.bounds, WorldRect::new(0.0, 0.0, 768.0, 768.0));
        assert_eq!(layer.values.len(), 96 * 96);
        assert_eq!(layer.field_id, field_id);
        assert_eq!(layer.tick, frame.tick);
        let plan = build_field_overlays_from_render_layers(&[layer], frame.tick, 2);
        assert!(
            plan.has_active(),
            "heatmap plan active for field {field_id}"
        );
        assert_eq!(plan.active[0].legend.field_id, field_id);
        assert_eq!(
            plan.active[0].rgba.len(),
            96 * 96 * 4,
            "CPU RGBA8 heatmap generated"
        );
    }

    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gap_banner_auto_hides_after_timeout() {
    let t = Instant::now();
    assert!(!gap_banner_expired(None, t));
    assert!(!gap_banner_expired(
        Some(t),
        t + GAP_BANNER_AUTO_HIDE - Duration::from_millis(1)
    ));
    assert!(gap_banner_expired(Some(t), t + GAP_BANNER_AUTO_HIDE));
}

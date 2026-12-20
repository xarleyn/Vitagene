//! VIT-120 desktop navigation tests: viewport minimap geometry/density/click
//! mapping/DPR/compact/reduced-motion, jump-to-cell parsing/search, follow
//! selection tracking/stop semantics, i18n parity, palette and render smoke.

use super::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Keystroke, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, TestApp, TestAppWindow,
    point, px, size,
};
use vitagene_protocol::sim::{
    FrameCellV1, FrameKindV1, FrameSummaryV1, SIM_FRAME_SCHEMA_VERSION_V1, SimFrameV1, SimState,
};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_render::{Camera, ViewSize, WorldRect, fixed_from_f32};

use crate::command_palette::{
    PaletteAction, PaletteContext, PaletteMode, build_palette_entries, filter_entries,
};
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::ui_session::{PanelLayout, UiSession};

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.01,
        "expected {expected}, got {actual}"
    );
}

fn test_cell(id: u64, x: f32, y: f32) -> FrameCellV1 {
    FrameCellV1 {
        cell_id: id,
        render_id: id,
        x_q16_16: fixed_from_f32(x),
        y_q16_16: fixed_from_f32(y),
        vx_q16_16: 0,
        vy_q16_16: 0,
        radius_q16_16: fixed_from_f32(2.0),
        energy_q16_16: fixed_from_f32(0.8),
        kind: 0,
        visual_flags: 0,
        phenotype_color_index: 0,
    }
}

fn test_frame(frame_id: u64, tick: u64, revision: u64, cells: Vec<FrameCellV1>) -> SimFrameV1 {
    let mut cells = cells;
    cells.sort_by_key(|cell| cell.cell_id);
    let cell_count = cells.len() as u32;
    SimFrameV1 {
        schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
        frame_id,
        frame_kind: FrameKindV1::Full,
        base_frame_id: None,
        world_id: WorldId::from_bytes(*b"vitagene-nav-tst"),
        branch_id: BranchId::from_bytes(*b"nav-test-branch1"),
        world_epoch: 7,
        revision,
        tick,
        summary: FrameSummaryV1 {
            cell_count,
            bond_count: 0,
            field_tile_count: 0,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
            sim_time_q32_32: 0,
            median_birth_depth_q16_16: None,
            max_birth_depth: 1,
        },
        cells,
        bonds: Vec::new(),
        field_tiles: Vec::new(),
    }
}

fn inject_frame(view: &mut VitageneDesktop, frame: SimFrameV1) {
    view.accept_delivery(
        FrameDelivery {
            frame: Arc::new(frame),
            gap: None,
        },
        false,
        Instant::now(),
    );
}

fn open_nav_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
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

fn close_nav_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn nav_key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn send_key(
    view: &mut VitageneDesktop,
    window: &mut Window,
    cx: &mut Context<VitageneDesktop>,
    key: &str,
    modifiers: Modifiers,
) {
    view.on_root_key_down(&nav_key_event(key, modifiers), window, cx);
}

fn ctrl_shift() -> Modifiers {
    Modifiers {
        control: true,
        shift: true,
        ..Modifiers::none()
    }
}

fn set_minimap_screen_bounds(view: &VitageneDesktop, origin_x: f32, origin_y: f32, w: f32, h: f32) {
    let mut shared = view.shared.borrow_mut();
    shared.minimap_bounds = Bounds {
        origin: point(px(origin_x), px(origin_y)),
        size: size(px(w), px(h)),
    };
    shared.has_minimap_bounds = true;
}

#[test]
fn minimap_geometry_click_mapping_and_camera_clamp() {
    let bounds = WorldRect::new(-100.0, -50.0, 100.0, 50.0);
    let (x, y) = minimap_world_to_map(bounds, 200.0, 100.0, Vec2::new(-100.0, 50.0));
    assert_close(x, 0.0);
    assert_close(y, 0.0);
    let (x, y) = minimap_world_to_map(bounds, 200.0, 100.0, Vec2::new(100.0, -50.0));
    assert_close(x, 200.0);
    assert_close(y, 100.0);
    let (x, y) = minimap_world_to_map(bounds, 200.0, 100.0, Vec2::new(0.0, 0.0));
    assert_close(x, 100.0);
    assert_close(y, 50.0);

    // Pointer -> world mapping is exact and clamped to the world bounds.
    let world = minimap_map_to_world(bounds, 200.0, 100.0, Vec2::new(25.0, 25.0));
    assert_close(world.x, -75.0);
    assert_close(world.y, 25.0);
    let clamped = minimap_map_to_world(bounds, 200.0, 100.0, Vec2::new(-500.0, 900.0));
    assert_close(clamped.x, -100.0);
    assert_close(clamped.y, -50.0);
    let clamped = minimap_map_to_world(bounds, 200.0, 100.0, Vec2::new(900.0, -500.0));
    assert_close(clamped.x, 100.0);
    assert_close(clamped.y, 50.0);

    // Recentering keeps zoom and clamps the camera centre to world bounds.
    let mut camera = Camera::new(10.0, 20.0, 2.5);
    assert!(minimap_recenter_camera(
        &mut camera,
        bounds,
        200.0,
        100.0,
        Vec2::new(25.0, 25.0)
    ));
    assert_close(camera.center().x, -75.0);
    assert_close(camera.center().y, 25.0);
    assert_close(camera.zoom(), 2.5);
    assert!(minimap_recenter_camera(
        &mut camera,
        bounds,
        200.0,
        100.0,
        Vec2::new(-999.0, 999.0)
    ));
    assert_close(camera.center().x, -100.0);
    assert_close(camera.center().y, -50.0);
    assert!(!minimap_recenter_camera(
        &mut camera,
        bounds,
        200.0,
        100.0,
        Vec2::new(-999.0, 999.0)
    ));
}

#[test]
fn minimap_density_binning_is_deterministic_and_bounded() {
    let bounds = WorldRect::new(-100.0, -100.0, 100.0, 100.0);
    let points = vec![
        Vec2::new(-100.0, 100.0),
        Vec2::new(100.0, -100.0),
        Vec2::new(0.0, 0.0),
        Vec2::new(0.0, 0.0),
        Vec2::new(f32::NAN, 1.0),
    ];
    let density = MinimapDensity::from_points(bounds, points.clone());
    assert_eq!(density.bins_x, MINIMAP_BINS_X);
    assert_eq!(density.bins_y, MINIMAP_BINS_Y);
    assert_eq!(density.counts.len(), MINIMAP_BINS_X * MINIMAP_BINS_Y);
    assert_eq!(density.total_cells, 4);
    assert_eq!(density.max_bin, 2);
    assert_eq!(density.at(0, 0), 1);
    assert_eq!(density.at(MINIMAP_BINS_X - 1, MINIMAP_BINS_Y - 1), 1);
    assert_eq!(density.at(MINIMAP_BINS_X / 2, MINIMAP_BINS_Y / 2), 2);
    assert_eq!(density.at(999, 999), 0);
    assert_eq!(
        density
            .non_empty_bins()
            .map(|(_, _, count)| count)
            .sum::<u32>(),
        4
    );

    // Input order never affects the binned counts.
    let mut reversed = points.clone();
    reversed.reverse();
    let density_reversed = MinimapDensity::from_points(bounds, reversed);
    assert_eq!(density, density_reversed);

    // Frame aggregation includes every committed cell and no host state.
    let frame = test_frame(
        1,
        10,
        1,
        vec![test_cell(1, -20.0, 10.0), test_cell(2, 30.0, -15.0)],
    );
    let frame_density = MinimapDensity::from_frame(&frame, frame_world_bounds(&frame));
    assert_eq!(frame_density.total_cells, 2);
    assert_eq!(
        frame_density
            .non_empty_bins()
            .map(|(_, _, count)| count)
            .sum::<u32>(),
        2
    );
    assert!(frame_density.bounds.contains(Vec2::new(-20.0, 10.0)));
    assert!(frame_density.bounds.contains(Vec2::new(30.0, -15.0)));

    let empty = MinimapDensity::empty(WorldRect::default());
    assert_eq!(empty.total_cells, 0);
    assert_eq!(empty.max_bin, 0);
    assert!(empty.bounds.is_valid());
    assert!(empty.non_empty_bins().next().is_none());
}

#[test]
fn minimap_uses_physical_extents_across_migration_and_extinction() {
    let mut grid = vitagene_protocol::snapshot_v2::WorldGeometryV2 {
        width_cells: 1024,
        height_cells: 512,
        cell_size_raw: fixed_from_f32(0.5),
        chunk_size: 16,
        boundary_toroidal: false,
        spatial_cell_size_raw: fixed_from_f32(1.0),
    };
    let bounds = physical_world_bounds(&grid).unwrap();
    assert_eq!(bounds, WorldRect::new(0.0, 0.0, 512.0, 256.0));
    grid.boundary_toroidal = true;
    assert_eq!(physical_world_bounds(&grid), Some(bounds));
    let mut frame = test_frame(1, 1, 1, vec![test_cell(1, 128.0, 192.0)]);
    for (x, bin_x) in [(128.0, 12), (384.0, 36)] {
        frame.cells[0].x_q16_16 = fixed_from_f32(x);
        let density = MinimapDensity::from_frame(&frame, bounds);
        assert_eq!(density.at(bin_x, 8), 1);
        assert_eq!(density.bounds, bounds);
    }
    let empty = MinimapDensity::from_frame(&test_frame(2, 2, 2, vec![]), bounds);
    assert_eq!(empty.bounds, bounds);
    assert_eq!(empty.total_cells, 0);
    grid.width_cells = u32::MAX;
    assert!(physical_world_bounds(&grid).is_none());
    grid.width_cells = 0;
    assert!(physical_world_bounds(&grid).is_none());
}

fn four_groups() -> SimFrameV1 {
    let mut cells = Vec::new();
    for x in [176.0, 336.0] {
        for y in [176.0, 336.0] {
            for i in 0..32 {
                let mut cell = test_cell(
                    cells.len() as u64 + 1,
                    x - 10.0 + 4.0 * (i % 6) as f32,
                    y - 10.0 + 4.0 * (i / 6) as f32,
                );
                cell.radius_q16_16 = fixed_from_f32(1.0);
                cells.push(cell);
            }
        }
    }
    test_frame(1, 0, 0, cells)
}

#[test]
fn overview_refits_current_groups_on_resize_and_keeps_them_clear_of_the_map() {
    let frame = four_groups();
    let mut shared = SharedViewport::new();
    shared.has_bounds = true;
    shared.view_size = ViewSize::new(1260.0, 832.0);
    assert!(shared.fit_bounds(frame_world_bounds(&frame), 0.10));
    shared.layout_camera();
    let original = shared.camera;
    assert_close(original.zoom(), 3.325);
    shared.view_size = ViewSize::new(600.0, 600.0);
    shared.has_minimap_bounds = true;
    shared.minimap_bounds = Bounds {
        origin: point(px(481.0), px(17.0)),
        size: size(px(102.0), px(102.0)),
    };
    shared.layout_camera();
    for cell in &frame.cells {
        let position = Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16));
        let p = shared.camera.world_to_screen(position, shared.view_size);
        let r = shared.camera.zoom();
        assert!(p.x - r >= 0.0 && p.x + r <= 600.0);
        assert!(p.y - r >= 0.0 && p.y + r <= 600.0);
        assert!(p.x + r < 481.0 || p.y - r > 119.0);
    }
    let resized = shared.camera;
    let migrated = WorldRect::new(100.0, 100.0, 500.0, 500.0);
    shared.update_overview_bounds(migrated);
    shared.layout_camera();
    assert_eq!(
        shared.camera, resized,
        "movement alone must not move the camera"
    );
    shared.has_minimap_bounds = false;
    shared.view_size = ViewSize::new(720.0, 480.0);
    shared.layout_camera();
    assert_eq!(shared.camera.center(), migrated.center());
    assert_close(shared.camera.zoom(), 0.96);
    shared.mark_camera_manual();
    shared.camera.pan_by_screen_delta(15.0, 20.0);
    let manual = shared.camera;
    shared.view_size = ViewSize::new(1260.0, 832.0);
    shared.layout_camera();
    assert_eq!(shared.camera, manual);
}

#[test]
fn focus_and_follow_zoom_once_and_home_restores_overview_without_losing_selection() {
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        let mut frame = four_groups();
        inject_frame(view, frame.clone());
        view.select_cell(1);
        view.shared.borrow_mut().camera.set_zoom(0.5);
        view.focus_selection(cx);
        assert_close(view.shared.borrow().camera.zoom(), 12.0);
        view.shared.borrow_mut().camera.set_zoom(20.0);
        view.focus_selection(cx);
        assert_close(view.shared.borrow().camera.zoom(), 20.0);
        view.shared.borrow_mut().camera.set_zoom(1.0);
        view.toggle_follow_selection(cx);
        assert_close(view.shared.borrow().camera.zoom(), 12.0);
        view.shared.borrow_mut().camera.set_zoom(3.0);
        frame.frame_id += 1;
        frame.tick += 1;
        frame.revision += 1;
        frame.cells[0].x_q16_16 = fixed_from_f32(180.0);
        inject_frame(view, frame.clone());
        assert_close(view.shared.borrow().camera.zoom(), 3.0);
        assert_close(view.shared.borrow().camera.center_x(), 180.0);
        send_key(view, window, cx, "home", Modifiers::none());
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());
        assert_eq!(view.selected_cell_id(), Some(1));
        let center = frame_world_bounds(&frame).center();
        assert_eq!(view.shared.borrow().camera.center(), center);
        frame.frame_id += 1;
        frame.tick += 1;
        frame.revision += 1;
        inject_frame(view, frame);
        assert_eq!(view.shared.borrow().camera.center(), center);
    });
    close_nav_desktop(&mut app, window);
}

#[test]
fn minimap_layout_adapts_to_dpr_compact_and_reduced_motion() {
    let world = WORLD_BOUNDS;
    let normal = minimap_layout(1280.0, 800.0, 1.0, 1.0, false, world);
    assert!(!normal.compact);
    assert!(normal.animations_enabled);
    assert!(normal.width_px >= MINIMAP_MIN_WIDTH_PX);
    assert!(normal.width_px <= MINIMAP_MAX_WIDTH_PX);
    assert!(normal.height_px > 0.0);
    assert_eq!(
        normal.physical_width_px,
        (normal.width_px * 1.0).round() as u32
    );

    // DPR snaps the minimap to whole physical pixels while keeping logical size.
    let hidpi = minimap_layout(1280.0, 800.0, 1.0, 2.0, false, world);
    assert!((hidpi.width_px - normal.width_px).abs() < 1.0);
    assert_eq!(
        hidpi.physical_width_px,
        (hidpi.width_px * 2.0).round() as u32
    );
    assert_eq!(
        hidpi.physical_height_px,
        (hidpi.height_px * 2.0).round() as u32
    );
    assert!(hidpi.physical_width_px >= normal.physical_width_px * 2 - 2);

    // Small windows switch to the compact layout and stay inside the viewport.
    let compact = minimap_layout(640.0, 420.0, 1.0, 1.0, false, world);
    assert!(compact.compact);
    assert!(compact.width_px <= 112.0 + 0.01);
    assert!(compact.height_px <= 420.0 * 0.34 + 0.01);
    let tiny = minimap_layout(240.0, 180.0, 1.0, 1.0, false, world);
    assert!(tiny.compact);
    // Allow up to one physical device pixel of rounding from DPR snapping.
    assert!(tiny.width_px <= 240.0 * 0.34 + 1.0);
    assert!(tiny.height_px <= 180.0 * 0.34 + 1.0);
    assert!(tiny.width_px > 0.0 && tiny.height_px > 0.0);
    // UI scale participates in the compact threshold and size.
    let scaled = minimap_layout(1280.0, 800.0, 2.0, 1.0, false, world);
    assert!(scaled.width_px > normal.width_px);

    // Reduced motion disables minimap animations explicitly.
    let reduced = minimap_layout(1280.0, 800.0, 1.0, 1.0, true, world);
    assert!(!reduced.animations_enabled);
    assert_close(reduced.width_px, normal.width_px);
}

#[test]
fn minimap_density_10k_cpu_budget_and_no_host_side_effects() {
    let mut cells = Vec::with_capacity(10_000);
    for index in 0..10_000u64 {
        let x = -600.0 + (index % 200) as f32 * 6.0;
        let y = -300.0 + (index / 200) as f32 * 6.0;
        cells.push(test_cell(index + 1, x, y));
    }
    let frame = test_frame(1, 10, 1, cells);
    let started = Instant::now();
    let density = MinimapDensity::from_frame(&frame, frame_world_bounds(&frame));
    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
    assert_eq!(density.total_cells, 10_000);
    assert!(
        elapsed_ms <= MINIMAP_UPDATE_BUDGET_MS,
        "minimap 10k density refresh took {elapsed_ms:.3} ms > {MINIMAP_UPDATE_BUDGET_MS} ms budget"
    );

    // The desktop path refreshes the minimap from the frame without issuing
    // host queries or changing bridge/world state.
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, _window, cx| {
        let before = view.bridge.status();
        let before_pending = before.pending_any();
        inject_frame(view, frame.clone());
        let after_inject = view.bridge.status();
        assert_eq!(after_inject.pending_any(), before_pending);
        assert_eq!(after_inject.state, before.state);
        assert_eq!(after_inject.tick, before.tick);
        assert_eq!(
            view.navigation
                .minimap_density
                .as_ref()
                .map(|d| d.total_cells),
            Some(10_000)
        );
        assert!(view.navigation.last_minimap_update_ms <= MINIMAP_UPDATE_BUDGET_MS);
        let stored = view.frames.current_frame.as_ref().unwrap().clone();
        assert_eq!(stored.as_ref(), &frame);
        view.toggle_minimap(cx);
        assert!(!view.ui.minimap_visible);
        view.toggle_minimap(cx);
        assert!(view.ui.minimap_visible);
        let after_toggle = view.bridge.status();
        assert_eq!(after_toggle.pending_any(), before_pending);
        assert_eq!(after_toggle.state, before.state);
        assert_eq!(after_toggle.tick, before.tick);
        cx.notify();
    });
    close_nav_desktop(&mut app, window);
}

#[test]
fn desktop_minimap_click_drag_recenter_and_toggle() {
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        inject_frame(
            view,
            test_frame(
                1,
                10,
                1,
                vec![
                    test_cell(1, -60.0, 40.0),
                    test_cell(2, 50.0, -30.0),
                    test_cell(3, 0.0, 0.0),
                ],
            ),
        );
        set_minimap_screen_bounds(view, 600.0, 300.0, 160.0, 100.0);
        {
            let mut shared = view.shared.borrow_mut();
            shared.view_size = ViewSize::new(800.0, 600.0);
            shared.camera = Camera::new(0.0, 0.0, 1.0);
        }
        let bounds = view.current_minimap_density().bounds;
        let expected = minimap_map_to_world(bounds, 160.0, 100.0, Vec2::new(40.0, 25.0));
        view.on_minimap_mouse_down(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(640.0), px(325.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            window,
            cx,
        );
        assert!(view.navigation.minimap_dragging);
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, expected.x);
        assert_close(center.y, expected.y);

        // Drag clamps to the world bounds and updates the camera live.
        view.on_minimap_mouse_move(
            &MouseMoveEvent {
                position: point(px(9999.0), px(-9999.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, bounds.max_x);
        assert_close(center.y, bounds.max_y);
        view.on_minimap_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(9999.0), px(-9999.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
            },
            window,
            cx,
        );
        assert!(!view.navigation.minimap_dragging);

        // Palette action + shortcut toggle the persisted UI preference.
        assert!(view.ui.minimap_visible);
        view.invoke_palette_action(PaletteAction::ToggleMinimap, cx);
        assert!(!view.ui.minimap_visible);
        send_key(view, window, cx, "m", ctrl_shift());
        assert!(view.ui.minimap_visible);
        send_key(view, window, cx, "m", ctrl_shift());
        assert!(!view.ui.minimap_visible);
        // Plain M is the primary hotkey; Ctrl+Shift+M stays as an alias.
        send_key(view, window, cx, "m", Modifiers::none());
        assert!(view.ui.minimap_visible);
        send_key(view, window, cx, "m", Modifiers::none());
        assert!(!view.ui.minimap_visible);
        cx.notify();
    });
    window.draw();
    close_nav_desktop(&mut app, window);
}

#[test]
fn cell_id_parsing_accepts_decimal_hex_and_rejects_invalid() {
    assert_eq!(parse_cell_id("42"), Some(42));
    assert_eq!(parse_cell_id(" 42 "), Some(42));
    assert_eq!(parse_cell_id("#42"), Some(42));
    assert_eq!(parse_cell_id("0x2A"), Some(42));
    assert_eq!(parse_cell_id("0X2a"), Some(42));
    assert_eq!(parse_cell_id("#0x2a"), Some(42));
    assert_eq!(parse_cell_id("2a"), Some(42));
    assert_eq!(parse_cell_id("0"), Some(0));
    assert_eq!(parse_cell_id("0xFFFFFFFFFFFFFFFF"), Some(u64::MAX));
    for invalid in [
        "",
        "   ",
        "#",
        "0x",
        "0X",
        "-1",
        "+1",
        "1.5",
        "12 34",
        "cell 1",
        "zz",
        "0xGG",
        "18446744073709551616",
        "0x10000000000000000",
    ] {
        assert_eq!(parse_cell_id(invalid), None, "input: {invalid:?}");
    }
}

#[test]
fn desktop_jump_to_cell_existing_missing_no_frame_and_palette_hex() {
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        // No frame yet: honest notice and selection untouched.
        assert!(!view.jump_to_cell_id(1, cx));
        let notice = view.navigation.notice.as_ref().expect("no-frame notice");
        assert!(notice.text.contains('1'));
        assert!(!notice.text.contains("⟦missing:"));
        assert!(view.shared.borrow().selection.is_none());

        inject_frame(
            view,
            test_frame(
                1,
                10,
                1,
                vec![
                    test_cell(1, -40.0, -10.0),
                    test_cell(2, 30.0, 15.0),
                    test_cell(3, 5.0, -5.0),
                ],
            ),
        );
        // Existing ID selects and centers the camera.
        assert!(view.jump_to_cell_id(2, cx));
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(2)
        );
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, 30.0);
        assert_close(center.y, 15.0);
        assert!(view.shared.borrow().camera.zoom() >= FOCUS_MIN_ZOOM);
        assert!(view.navigation.notice.is_none());

        // Missing ID leaves the current selection untouched and raises notice.
        assert!(!view.jump_to_cell_id(999, cx));
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(2)
        );
        let notice = view.navigation.notice.as_ref().expect("missing notice");
        assert!(notice.text.contains("999"));
        assert!(notice.text.contains("selection unchanged"));
        // RU localization of the same honest notice.
        view.ui.set_language(Language::Ru);
        assert!(!view.jump_to_cell_id(999, cx));
        let ru_notice = &view.navigation.notice.as_ref().unwrap().text;
        assert!(ru_notice.contains("999"));
        assert!(ru_notice.contains("выбор"));
        assert!(!ru_notice.contains("⟦missing:"));
        view.ui.set_language(Language::En);

        // Palette shortcut opens the dedicated cell-ID prompt; hex ID jumps.
        send_key(view, window, cx, "f", ctrl_shift());
        assert_eq!(view.ui.overlay, Overlay::CommandPalette);
        assert_eq!(view.ui.palette.mode, PaletteMode::GoToCell);
        assert!(view.ui.focus.focused() == FocusRegion::Overlay);
        for ch in ["0", "x", "3"] {
            send_key(view, window, cx, ch, Modifiers::none());
        }
        assert_eq!(view.ui.palette.query, "0x3");
        send_key(view, window, cx, "enter", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(3)
        );
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, 5.0);
        assert_close(center.y, -5.0);

        // Invalid input keeps the prompt open with an inline honest notice.
        send_key(view, window, cx, "f", ctrl_shift());
        for ch in ["z", "z"] {
            send_key(view, window, cx, ch, Modifiers::none());
        }
        send_key(view, window, cx, "enter", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::CommandPalette);
        assert_eq!(view.ui.palette.mode, PaletteMode::GoToCell);
        let notice = view.navigation.notice.as_ref().expect("invalid notice");
        assert!(notice.text.to_lowercase().contains("invalid"));
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(3)
        );
        send_key(view, window, cx, "escape", Modifiers::none());
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.palette.mode, PaletteMode::Filter);
        cx.notify();
    });
    window.draw();
    close_nav_desktop(&mut app, window);
}

#[test]
fn desktop_follow_tracks_moving_cell_and_stops_on_death_context_change_esc_and_selection() {
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        // Enabling follow without a selection raises an honest notice.
        view.toggle_follow_selection(cx);
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());
        let notice = view
            .navigation
            .notice
            .as_ref()
            .expect("no selection notice");
        assert!(!notice.text.contains("⟦missing:"));

        let mut frame = test_frame(
            1,
            10,
            1,
            vec![test_cell(1, -10.0, 0.0), test_cell(2, 20.0, 5.0)],
        );
        inject_frame(view, frame.clone());
        view.select_cell(1);
        view.toggle_follow_selection(cx);
        assert!(view.ui.follow_selection);
        assert_eq!(
            view.navigation.follow_target.as_ref().map(|t| t.cell_id),
            Some(1)
        );
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, -10.0);
        assert_close(center.y, 0.0);

        // Next accepted frame moves the cell: camera tracks it automatically.
        frame.frame_id = 2;
        frame.tick = 11;
        frame.revision = 2;
        frame.cells[0] = test_cell(1, 5.0, -8.0);
        inject_frame(view, frame.clone());
        let center = view.shared.borrow().camera.center();
        assert_close(center.x, 5.0);
        assert_close(center.y, -8.0);
        assert!(view.ui.follow_selection);

        // Selecting a different cell resets follow mode.
        view.select_cell(2);
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());

        // Re-enable follow on cell 1, then drop it from the frame -> dead stop.
        view.select_cell(1);
        view.toggle_follow_selection(cx);
        assert!(view.ui.follow_selection);
        let dead_frame = test_frame(3, 12, 3, vec![test_cell(2, 25.0, 6.0)]);
        inject_frame(view, dead_frame);
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(1),
            "dead cell selection stays inspectable"
        );
        let notice = view.navigation.notice.as_ref().expect("dead notice");
        assert!(notice.text.contains("Follow stopped"));
        assert!(notice.text.contains('1'));

        // Re-select cell 2, follow, then change world context -> context stop.
        let frame4 = test_frame(
            4,
            13,
            4,
            vec![test_cell(1, 5.0, -8.0), test_cell(2, 20.0, 5.0)],
        );
        inject_frame(view, frame4);
        view.select_cell(2);
        view.toggle_follow_selection(cx);
        assert!(view.ui.follow_selection);
        let mut context_frame = test_frame(
            5,
            14,
            5,
            vec![test_cell(1, 5.0, -8.0), test_cell(2, 20.0, 5.0)],
        );
        context_frame.world_epoch = 8;
        inject_frame(view, context_frame);
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());
        assert!(view.shared.borrow().selection.is_none());
        let notice = view.navigation.notice.as_ref().expect("context notice");
        assert!(notice.text.contains("Follow stopped"));
        assert!(notice.text.contains("Restore/Fork"));

        // Esc stops follow but preserves the selection; a second Esc clears it.
        let frame6 = test_frame(
            6,
            15,
            6,
            vec![test_cell(1, 5.0, -8.0), test_cell(2, 20.0, 5.0)],
        );
        // Keep the same world epoch as the accepted context frame.
        let frame6 = SimFrameV1 {
            world_epoch: 8,
            ..frame6
        };
        inject_frame(view, frame6);
        view.select_cell(2);
        view.toggle_follow_selection(cx);
        assert!(view.ui.follow_selection);
        send_key(view, window, cx, "escape", Modifiers::none());
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.follow_target.is_none());
        assert_eq!(
            view.shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id),
            Some(2)
        );
        let notice = view.navigation.notice.as_ref().expect("esc notice");
        assert!(notice.text.contains("selection kept"));
        send_key(view, window, cx, "escape", Modifiers::none());
        assert!(view.shared.borrow().selection.is_none());
        cx.notify();
    });
    window.draw();
    close_nav_desktop(&mut app, window);
}

#[test]
fn navigation_i18n_palette_shortcuts_progress_and_render_smoke() {
    catalog_parity_report().expect("EN/RU catalogs stay in parity");
    for key in [
        "palette.action.go_to_cell",
        "palette.action.go_to_cell_detail",
        "palette.action.toggle_minimap",
        "palette.action.toggle_minimap_detail",
        "palette.action.toggle_follow_selection",
        "palette.action.toggle_follow_selection_detail",
        "palette.goto_cell_title",
        "palette.goto_cell_prompt",
        "palette.goto_cell_hint",
        "inspector.go_to_cell",
        "inspector.follow_selection",
        "inspector.minimap_toggle",
        "minimap.title",
        "minimap.aria_label",
        "minimap.legend_density",
        "minimap.legend_view",
        "minimap.legend_selection",
        "minimap.follow",
        "minimap.static_reduced_motion",
        "viewport.follow_active",
        "navigation.notice.no_frame",
        "navigation.notice.cell_missing",
        "navigation.notice.invalid_cell_id",
        "navigation.notice.follow_no_selection",
        "navigation.notice.follow_no_frame",
        "navigation.notice.follow_dead",
        "navigation.notice.follow_context",
        "navigation.notice.follow_stopped_kept_selection",
    ] {
        for language in Language::ALL {
            let text = tr(language, key);
            assert!(
                !text.contains("⟦missing:") && !text.contains("⟦EN fallback:"),
                "key {key} missing in {language:?}: {text}"
            );
        }
        assert_ne!(tr(Language::En, key), tr(Language::Ru, key));
    }

    let layout = PanelLayout::default();
    let ctx = PaletteContext::new(SimState::Paused, true, false, true, false);
    for language in Language::ALL {
        let entries = build_palette_entries(ctx, &layout, language);
        for (id, action, shortcut) in [
            (
                "action.go_to_cell",
                PaletteAction::GoToCellPrompt,
                "Ctrl+Shift+F",
            ),
            ("action.toggle_minimap", PaletteAction::ToggleMinimap, "M"),
            (
                "action.toggle_follow_selection",
                PaletteAction::ToggleFollowSelection,
                "Ctrl+Shift+O",
            ),
        ] {
            let entry = entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing {id} in {language:?}"));
            assert_eq!(entry.action, Some(action));
            assert_eq!(entry.shortcut, Some(shortcut));
            assert!(entry.is_executable());
            assert!(!entry.label.contains("⟦missing:"));
        }
    }
    let en_entries = build_palette_entries(ctx, &layout, Language::En);
    assert!(
        filter_entries(&en_entries, "go to cell")
            .iter()
            .any(|entry| entry.id == "action.go_to_cell")
    );
    let ru_entries = build_palette_entries(ctx, &layout, Language::Ru);
    assert!(
        filter_entries(&ru_entries, "перейти")
            .iter()
            .any(|entry| entry.id == "action.go_to_cell")
    );
    assert!(
        filter_entries(&en_entries, "follow")
            .iter()
            .any(|entry| entry.id == "action.toggle_follow_selection")
    );
    assert!(
        filter_entries(&en_entries, "minimap")
            .iter()
            .any(|entry| entry.id == "action.toggle_minimap")
    );

    // UI-session persistence is versioned and backward compatible.
    let mut session = UiSession::new(Language::En);
    assert!(session.minimap_visible);
    assert!(!session.follow_selection);
    session.minimap_visible = false;
    session.follow_selection = true;
    let persisted = session.persist_local();
    assert!(persisted.starts_with("version=1\n"));
    assert!(persisted.contains("minimap_visible=false\n"));
    assert!(persisted.contains("follow_selection=true\n"));
    let mut restored = UiSession::new(Language::En);
    restored.restore_local(&persisted).unwrap();
    assert!(!restored.minimap_visible);
    assert!(restored.follow_selection);
    let mut legacy = UiSession::new(Language::En);
    legacy
        .restore_local("version=1\nlanguage=en\ncollapsed=000000\n")
        .unwrap();
    assert!(legacy.minimap_visible);
    assert!(!legacy.follow_selection);

    // Notice expiry is deterministic.
    let t = Instant::now();
    assert!(!navigation_notice_expired(None, t));
    assert!(!navigation_notice_expired(Some(t), t));
    assert!(!navigation_notice_expired(
        Some(t),
        t + NAVIGATION_NOTICE_AUTO_HIDE - Duration::from_millis(1)
    ));
    assert!(navigation_notice_expired(
        Some(t),
        t + NAVIGATION_NOTICE_AUTO_HIDE
    ));

    // Desktop render smoke: normal, compact/reduced-motion, GoToCell overlay,
    // RU locale, minimap hidden and follow active. Bounds are recorded by the
    // minimap element prepaint.
    let (mut app, mut window) = open_nav_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        inject_frame(
            view,
            test_frame(
                1,
                10,
                1,
                vec![test_cell(1, -20.0, 10.0), test_cell(2, 25.0, -5.0)],
            ),
        );
        cx.notify();
    });
    window.draw();
    window.update(|view, _window, cx| {
        assert!(view.shared.borrow().has_minimap_bounds);
        assert!(view.shared.borrow().minimap_bounds.size.width.as_f32() > 0.0);
        view.select_cell(1);
        view.toggle_follow_selection(cx);
        assert!(view.ui.follow_selection);
        cx.notify();
    });
    window.draw();
    window.update(|view, _window, cx| {
        view.open_go_to_cell_prompt(cx);
        cx.notify();
    });
    window.draw();
    window.update(|view, _window, cx| {
        view.ui.palette.cancel_go_to_cell();
        view.ui.close_overlay();
        view.ui.set_language(Language::Ru);
        view.ui.set_reduced_motion(true);
        view.ui.visual.set_scale_percent(200);
        cx.notify();
    });
    window.draw();
    window.update(|view, _window, cx| {
        view.toggle_minimap(cx);
        assert!(!view.ui.minimap_visible);
        cx.notify();
    });
    window.draw();
    close_nav_desktop(&mut app, window);
}

//! GPUI test-support only. No listener, disk copy or live network required.

use super::*;
use crate::lan::{LanMode, LanNode, LanSnapshot};

fn host(side: u8) -> LanSnapshot {
    LanSnapshot {
        mode: LanMode::Hosting,
        grid_side: side,
        code: "12345678".to_owned(),
        address: "192.168.10.11:47382".to_owned(),
        tick: 14,
        nodes: (1..=side.pow(2).max(1))
            .map(|region| LanNode {
                region,
                name: format!("PC-{region}"),
                local: region != 2,
                busy_us: 120_000,
                updates: u64::from(region == 2),
                ..LanNode::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn show(
    view: &Entity<DesktopRuntime>,
    cx: &mut VisualTestContext,
    snapshot: LanSnapshot,
    scale: u16,
) -> Value {
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.ui.set_language(Language::Ru);
            runtime.ui.visual.set_scale_percent(scale);
            runtime.ui.open_overlay(Overlay::Nexus);
            runtime.nexus.observe(snapshot);
            cx.notify();
        })
    });
    draw_tree(view, cx)
}

fn has_button(tree: &Value, label: &str) -> bool {
    nodes(tree)
        .values()
        .any(|node| node_role(node) == "Button" && node_label(node) == label)
}

#[test]
fn nexus_grid_preserves_centre_and_numbers_each_ring_in_two_dimensions() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.), px(576.)));
        let _ = draw_tree(&view, cx);
        for (side, scale) in [(3_u8, 100), (5, 150), (7, 150)] {
            let tree = show(&view, cx, host(side), scale);
            let count = nodes(&tree)
                .values()
                .filter(|node| {
                    node_role(node) == "Button" && node_label(node).contains(" · Строка ")
                })
                .count();
            assert_eq!(count, usize::from(side.pow(2)));
            let mid = side / 2 + 1;
            let centre =
                format!("Регион 1 · Центр · Этот компьютер · 12% · Строка {mid} · Столбец {mid}");
            let tile = named_control(&tree, "Button", &centre);
            assert_eq!(tile["aria"]["toggled"], "True");
            let first = (side - 2).pow(2) + 1;
            let outer = if side == 3 {
                "Исполнитель · PC-2"
            } else {
                "На ведущем · Этот компьютер"
            };
            named_control(
                &tree,
                "Button",
                &format!("Регион {first} · {outer} · 12% · Строка 1 · Столбец 1"),
            );
            let grid = cx.debug_bounds("nexus-grid").unwrap();
            let card = cx.debug_bounds("nexus-overlay").unwrap();
            let primary = cx.debug_bounds("nexus-cell-0").unwrap();
            let nw = cx.debug_bounds("nexus-cell-1").unwrap();
            let se = cx.debug_bounds("nexus-cell-8").unwrap();
            assert!(grid.size.width > px(0.) && grid.size.width <= card.size.width);
            assert!(grid.size.height < card.size.height);
            assert!((grid.size.width - grid.size.height).abs() <= px(1.));
            assert!((primary.center().x - grid.center().x).abs() <= px(1.));
            assert!((primary.center().y - grid.center().y).abs() <= px(1.));
            assert!(nw.origin.x < primary.origin.x && primary.origin.x < se.origin.x);
            assert!(nw.origin.y < primary.origin.y && primary.origin.y < se.origin.y);
            if side < 7 {
                let next = side + 2;
                named_control(&tree, "Button", &format!("Расширить до {next}×{next}"));
            } else {
                assert!(!has_button(&tree, "Расширить до 9×9"));
            }
        }
        let mut alone = host(7);
        alone.tick = 0;
        alone.nodes[1].local = true;
        let tree = show(&view, cx, alone, 150);
        named_control(&tree, "Status", &tr(Language::Ru, "nexus.grid.solo"));
        named_control(
            &tree,
            "Button",
            "Регион 2 · На ведущем · Этот компьютер · — · Строка 3 · Столбец 3",
        );
    });
}

#[test]
fn nexus_grid_selection_reveals_one_workers_measurements() {
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        let _ = show(&view, cx, host(3), 100);
        let worker = "Регион 2 · Исполнитель · PC-2 · 12% · Строка 1 · Столбец 1";
        tab_to_named(&view, cx, "Button", worker);
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            named_control(&tree, "Button", worker)["aria"]["toggled"],
            "True"
        );
        named_control(&tree, "Group", "Регион 2 · PC-2 · Обновления");
        named_control(
            &tree,
            "Group",
            "Регион 2 · В памяти исполнителя 0 Б · Обновлений за 1 с 1 · Полных загрузок за 1 с 0",
        );
        tap_key(cx, "right");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_label(&tree),
            Some("Регион 3 · На ведущем · Этот компьютер · 12% · Строка 1 · Столбец 2")
        );
        tap_key(cx, "home");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_label(&tree),
            Some("Регион 1 · Центр · Этот компьютер · 12% · Строка 2 · Столбец 2")
        );
    });
}

#[test]
fn nexus_expansion_asks_before_copying_and_blocks_reentry_during_work() {
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        let mut snapshot = host(0);
        let tree = show(&view, cx, snapshot.clone(), 100);
        let open = "Расширить до 3×3";
        let confirm = "Создать копию 3×3";
        assert!(!has_button(&tree, confirm));
        tab_to_named(&view, cx, "Button", open);
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        named_control(&tree, "Button", confirm);
        assert_eq!(
            focused_label(&tree),
            Some(tr(Language::Ru, "common.cancel").as_str())
        );
        tap_key(cx, "escape");
        let tree = draw_tree(&view, cx);
        assert_eq!(read_overlay(&view, cx), Overlay::Nexus);
        assert_eq!(focused_label(&tree), Some(open));
        assert!(!has_button(&tree, confirm));
        snapshot.expanding = true;
        let tree = show(&view, cx, snapshot.clone(), 100);
        named_control(&tree, "Status", &tr(Language::Ru, "nexus.expand.busy"));
        assert!(!has_button(&tree, open) && !has_button(&tree, confirm));
        snapshot.expanding = false;
        snapshot.expansion_error = Some("Недостаточно места для копии".into());
        let tree = show(&view, cx, snapshot.clone(), 100);
        named_control(&tree, "Alert", "Недостаточно места для копии");
        named_control(&tree, "Button", open);
        assert!(!has_button(&tree, confirm));
        snapshot.mode = LanMode::Working;
        let tree = show(&view, cx, snapshot, 100);
        assert!(!has_button(&tree, open) && !has_button(&tree, confirm));
    });
}

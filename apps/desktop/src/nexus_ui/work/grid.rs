//! Expanded worlds keep their centre at slot zero across successive rings.
//! The LAN service provides the same grid ordering used to submit work.

use super::*;
use vitagene_lan::grid_owner;

const CENTRE: (&str, &str, u32) = ("★", "nexus.grid.centre", CYAN);
const LOCAL: (&str, &str, u32) = ("◇", "nexus.grid.local", AMBER);
const WORKER: (&str, &str, u32) = ("●", "nexus.grid.worker", TEAL);

struct Grid<'a> {
    data: &'a LanSnapshot,
    lang: Language,
    inspected: usize,
    tile_width: f32,
}

impl Grid<'_> {
    fn tile(&self, x: u8, y: u8, cx: &mut Context<DesktopRuntime>) -> Stateful<Div> {
        let side = self.data.grid_side;
        let index = usize::from(grid_owner(x, y, side));
        let node = &self.data.nodes[index];
        let (symbol, role, accent) = if index == 0 {
            CENTRE
        } else if node.local {
            LOCAL
        } else {
            WORKER
        };
        let busy = if self.data.tick == 0 {
            "—".into()
        } else {
            load(node)
        };
        let position = tr_fmt(
            self.lang,
            "nexus.grid.position",
            &[&(y + 1).to_string(), &(x + 1).to_string()],
        );
        let label = format!(
            "{} · {} · {} · {busy} · {position}",
            region(node, self.lang),
            tr(self.lang, role),
            name(node, index, self.lang),
        );
        let key = format!("nexus-cell-{index}");
        let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let focus = handle.clone();
        let selected = self.inspected == index;
        let mut tile = stack()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || format!("nexus-cell-{index}"))
            .flex_1()
            .relative()
            .h_full()
            .gap_0()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(rgb(accent))
            .bg(rgb(BG))
            .when(selected, |d| {
                d.border_2().border_color(rgb(TEXT)).bg(rgb(PANEL))
            })
            .hover(|d| d.bg(rgb(LINE)))
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let mods = event.keystroke.modifiers;
                if mods.control || mods.platform || mods.alt {
                    return;
                }
                let (col, row) = match event.keystroke.key.as_str() {
                    "left" => (x.saturating_sub(1), y),
                    "right" => ((x + 1).min(side - 1), y),
                    "up" => (x, y.saturating_sub(1)),
                    "down" => (x, (y + 1).min(side - 1)),
                    "home" => (side / 2, side / 2),
                    _ => return,
                };
                let next = usize::from(grid_owner(col, row, side));
                let key = format!("nexus-cell-{next}");
                let handle = this.a11y_focus.borrow().control_handle(&key);
                if let Some(target) = handle {
                    window.focus(&target, cx);
                    this.nexus.inspected = next;
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus, cx);
                this.nexus.inspected = index;
                cx.notify();
            }));
        if self.data.tick != 0 && node.busy_us != 0 {
            let fraction = node.busy_us.min(WINDOW_US) as f32 / WINDOW_US as f32;
            tile = tile.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(relative(fraction))
                    .bg(rgb(accent))
                    .opacity(0.2),
            );
        }
        let caption = if self.tile_width >= 44.0 {
            format!("{symbol} {:02}", node.region)
        } else {
            format!("{symbol}{}", node.region)
        };
        tile = tile.child(
            text(caption, accent)
                .font_weight(FontWeight::BOLD)
                .whitespace_nowrap(),
        );
        if self.tile_width >= 44.0 {
            tile = tile.child(text(busy, TEXT));
        }
        if self.tile_width >= 90.0 {
            tile = tile.child(
                text(name(node, index, self.lang), MUTED)
                    .max_w(relative(0.9))
                    .truncate(),
            );
        }
        let tile =
            a11y_ui::a11y_style_control(tile, &handle, &key, gpui::Role::Button, label.clone())
                .aria_toggled(a11y_ui::toggled(selected));
        crate::shell::attach_tooltip(tile, label)
    }
}

pub(super) fn map(
    data: &LanSnapshot,
    viewport: gpui::Size<f32>,
    lang: Language,
    inspected: usize,
    cx: &mut Context<DesktopRuntime>,
) -> Div {
    let side = data.grid_side;
    if !matches!(side, 3 | 5 | 7) || data.nodes.len() != usize::from(side).pow(2) {
        return text(tr(lang, "nexus.no_nodes"), MUTED);
    }
    let inspected = if inspected < data.nodes.len() {
        inspected
    } else {
        0
    };
    // Reserve room for the sticky controls. Even a 7×7 map fits in a
    // 1024×576 window at 150% scaling without scrolling across its centre.
    let available = (viewport.width * 0.94).min(960.) - 72.;
    let size = (viewport.height * 0.92 - 92.)
        .clamp(224., 360.)
        .min(available.max(0.));
    let stacked = available < size + 300.;
    let grid = Grid {
        data,
        lang,
        inspected,
        tile_width: size / f32::from(side) - 2.0,
    };
    let mut chart = stack()
        .id("nexus-grid")
        .debug_selector(|| "nexus-grid".into())
        .flex_none()
        .size(scaled_rem(size))
        .gap(scaled_rem(2.0));
    for y in 0..side {
        let mut line = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(scaled_rem(2.0));
        for x in 0..side {
            line = line.child(grid.tile(x, y, cx));
        }
        chart = chart.child(line);
    }
    let legend = row().children(
        [CENTRE, LOCAL, WORKER]
            .map(|(symbol, key, color)| text(format!("{symbol} {}", tr(lang, key)), color)),
    );
    let mut details = stack()
        .child(legend)
        .child(text(tr(lang, "nexus.grid.help"), TEXT));
    if data.nodes.iter().all(|node| node.local) {
        let label = tr(lang, "nexus.grid.solo");
        details = details.child(
            text(label.clone(), AMBER)
                .id("nexus-grid-solo")
                .role(gpui::Role::Status)
                .aria_label(label),
        );
    }
    details = details.child(node_card(&data.nodes[inspected], inspected, data, lang));
    let layout = div()
        .flex()
        .min_w_0()
        .gap_3()
        .when(stacked, |d| d.flex_col().items_center())
        .child(chart)
        .child(
            details
                .when(!stacked, |d| d.flex_1())
                .when(stacked, |d| d.w_full()),
        );
    band()
        .child(heading(tr_fmt(
            lang,
            "nexus.grid.title",
            &[&format!("{side}×{side}")],
        )))
        .child(layout)
}

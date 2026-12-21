//! Vertical strips follow the scheduler's X ordering. Timing is observational.

use super::view::{band, heading, row, stack, text};
use super::*;
use crate::i18n::{sanitize_display, tr_fmt};
use crate::lan::LanNode;

const WINDOW_US: u64 = 1_000_000;

fn load(node: &LanNode) -> String {
    let percent = node.busy_us / (WINDOW_US / 100);
    if node.busy_us > 0 && percent == 0 {
        return "<1%".into();
    }
    format!("{percent}%")
}

fn name(node: &LanNode, index: usize, lang: Language) -> String {
    let name = sanitize_display(&node.name);
    if node.local {
        tr(lang, "nexus.local")
    } else if name.is_empty() {
        tr_fmt(lang, "nexus.node", &[&(index + 1).to_string()])
    } else {
        name
    }
}

fn region(index: usize, lang: Language) -> String {
    tr_fmt(lang, "nexus.region", &[&(index + 1).to_string()])
}

fn map(data: &LanSnapshot, width: f32, lang: Language) -> Div {
    let per_node = (width.min(960.0) * 0.94 - 60.0) / data.nodes.len() as f32;
    let strips = data.nodes.iter().enumerate().map(|(index, node)| {
        let accent = if node.local { CYAN } else { TEAL };
        let busy = if data.tick == 0 {
            "—".to_owned()
        } else {
            load(node)
        };
        let label = format!(
            "{} · {} · {}",
            region(index, lang),
            name(node, index, lang),
            busy
        );
        let fraction = node.busy_us.min(WINDOW_US) as f32 / WINDOW_US as f32;
        let mut strip = stack()
            .id(("nexus-region", index))
            .role(gpui::Role::Group)
            .aria_label(label)
            .flex_1()
            .relative()
            .h_full()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(rgb(accent))
            .rounded_sm()
            .bg(rgb(BG))
            .overflow_hidden();
        if data.tick != 0 && fraction > 0.0 {
            strip = strip.child(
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
        if per_node >= 24.0 {
            strip = strip.child(heading(format!("{:02}", index + 1)));
        }
        if per_node >= 46.0 {
            strip = strip.child(text(busy, accent).font_weight(FontWeight::BOLD));
        }
        if per_node >= 150.0 {
            strip = strip.child(
                text(name(node, index, lang), TEXT)
                    .max_w(relative(0.9))
                    .truncate(),
            );
        }
        strip
    });
    band()
        .child(heading(tr(lang, "nexus.map")))
        .child(
            div()
                .id("nexus-map")
                .debug_selector(|| "nexus-map".into())
                .flex()
                .min_w_0()
                .w_full()
                .h(scaled_rem(112.0))
                .gap(px(2.0))
                .children(strips),
        )
        .child(
            row()
                .justify_between()
                .child(text("0%", MUTED))
                .child(text("X", MUTED))
                .child(text("100%", MUTED)),
        )
        .child(text(tr(lang, "nexus.map.detail"), TEXT))
}

fn node_card(node: &LanNode, index: usize, data: &LanSnapshot, lang: Language) -> Div {
    let mut title = row();
    if data.mode == LanMode::Hosting {
        title = title.child(text(
            region(index, lang),
            if node.local { CYAN } else { TEAL },
        ));
    }
    title = title.child(heading(name(node, index, lang)).min_w_0());
    if data.tick == 0 {
        return band()
            .child(title)
            .child(text(tr(lang, "nexus.wait"), MUTED));
    }
    let traffic = format!("{} {}", node.bytes, tr(lang, "nexus.bytes"));
    let exchange = if node.local && node.roundtrip_us == 0 {
        "—".to_owned()
    } else {
        format!("{} {}", node.roundtrip_us, tr(lang, "nexus.us"))
    };
    let values = [
        ("nexus.busy", load(node)),
        ("nexus.vm", node.units_vm.to_string()),
        ("nexus.fields", node.units_fields.to_string()),
        ("nexus.physics", node.units_physics.to_string()),
        ("nexus.latency", exchange),
        ("nexus.traffic", traffic),
    ];
    let metrics = row()
        .gap_3()
        .children(values.into_iter().map(|(key, value)| {
            stack()
                .gap_1()
                .flex_grow(1.0)
                .child(text(tr(lang, key), MUTED))
                .child(heading(value))
        }));
    band().child(title).child(metrics)
}

pub(super) fn telemetry(data: &LanSnapshot, width: f32, lang: Language) -> Div {
    let mut panel = stack();
    if data.tick != 0 {
        panel = panel.child(heading(tr_fmt(
            lang,
            "nexus.tick",
            &[&data.tick.to_string()],
        )));
    }
    if data.mode == LanMode::Working {
        panel = panel.child(text(tr(lang, "nexus.worker.detail"), TEXT));
    }
    if data.nodes.is_empty() {
        return panel.child(text(tr(lang, "nexus.no_nodes"), MUTED));
    }
    if data.mode == LanMode::Hosting {
        panel = panel.child(map(data, width, lang));
    }
    panel.children(
        data.nodes
            .iter()
            .enumerate()
            .map(|(index, node)| node_card(node, index, data, lang)),
    )
}

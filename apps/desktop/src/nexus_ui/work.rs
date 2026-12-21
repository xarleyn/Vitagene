//! The map mirrors scheduler assignments. Timing is observational.

mod grid;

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

fn region(node: &LanNode, lang: Language) -> String {
    if node.region == 0 {
        return tr(lang, "nexus.slot.unassigned");
    }
    tr_fmt(lang, "nexus.region", &[&node.region.to_string()])
}

fn covered(node: &LanNode, mode: LanMode) -> bool {
    mode == LanMode::Hosting && node.local && node.region > 1
}

// A worker reports itself as local. Only the host can take over a vacant strip.
fn placement(node: &LanNode, mode: LanMode, lang: Language) -> (String, u32) {
    let (key, color) = if node.region == 0 {
        ("nexus.slot.unassigned", MUTED)
    } else if covered(node, mode) {
        ("nexus.slot.cover", AMBER)
    } else if mode == LanMode::Hosting && node.local {
        ("nexus.slot.primary", CYAN)
    } else if node.syncs > 0 {
        ("nexus.slot.sync", CYAN)
    } else if node.updates > 0 {
        ("nexus.slot.update", TEAL)
    } else if node.resident_bytes > 0 {
        ("nexus.slot.ready", TEAL)
    } else {
        ("nexus.slot.wait", MUTED)
    };
    (tr(lang, key), color)
}

fn byte_size(bytes: u64, lang: Language) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * KIB;
    const GIB: u64 = MIB * KIB;
    let (factor, unit) = match bytes {
        GIB.. => (GIB, "nexus.gib"),
        MIB.. => (MIB, "nexus.mib"),
        KIB.. => (KIB, "nexus.kib"),
        _ => return format!("{bytes} {}", tr(lang, "nexus.bytes")),
    };
    let mut value = format!("{:.1}", bytes as f64 / factor as f64);
    if lang == Language::Ru {
        value = value.replace('.', ",");
    }
    format!("{value} {}", tr(lang, unit))
}

fn strips(data: &LanSnapshot, width: f32, lang: Language) -> Div {
    let per_node = (width.min(960.0) * 0.94 - 60.0) / data.nodes.len() as f32;
    let strips = data.nodes.iter().enumerate().map(|(index, node)| {
        let (status, accent) = placement(node, data.mode, lang);
        let busy = if data.tick == 0 || node.region == 0 {
            "—".to_owned()
        } else {
            load(node)
        };
        let owner = name(node, index, lang);
        let label = if node.region == 0 {
            format!("{owner} · {status}")
        } else {
            format!("{} · {owner} · {busy} · {status}", region(node, lang))
        };
        let fraction = node.busy_us.min(WINDOW_US) as f32 / WINDOW_US as f32;
        let mut strip = stack()
            .id(("nexus-region", index))
            .debug_selector(move || format!("nexus-region-{index}"))
            .role(gpui::Role::Group)
            .aria_label(label)
            .gap_1()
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
        if data.tick != 0 && node.region != 0 && fraction > 0.0 {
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
        if per_node >= 24.0 && node.region != 0 {
            strip = strip.child(heading(format!("{:02}", node.region)));
        }
        if per_node >= 46.0 {
            strip = strip.child(text(busy, accent).font_weight(FontWeight::BOLD));
        }
        if per_node >= 150.0 {
            strip = strip.child(text(owner, TEXT).max_w(relative(0.9)).truncate());
        }
        if per_node >= 115.0 {
            strip = strip.child(text(status, accent).max_w(relative(0.9)).truncate());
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
    let (status, accent) = placement(node, data.mode, lang);
    let owner = name(node, index, lang);
    let slot = region(node, lang);
    let mut label = format!("{slot} · {owner}");
    let mut title = row()
        .child(text(slot.clone(), accent))
        .child(heading(owner).min_w_0());
    if node.region != 0 {
        label.push_str(&format!(" · {status}"));
        title = title.child(text(status, accent));
    }
    let mut card = band().child(
        title
            .id(("nexus-assignment", index))
            .role(gpui::Role::Group)
            .aria_label(label),
    );
    if node.region == 0 {
        return card;
    }
    if data.mode == LanMode::Hosting && node.local && data.nodes.len() == 1 {
        let label = tr(lang, "nexus.solo");
        return card.child(
            text(label.clone(), TEXT)
                .id("nexus-solo")
                .role(gpui::Role::Status)
                .aria_label(label),
        );
    }
    if covered(node, data.mode) {
        card = card.child(text(tr(lang, "nexus.slot.cover_detail"), TEXT));
    } else if !node.local || data.mode == LanMode::Working {
        let values = [
            ("nexus.resident", byte_size(node.resident_bytes, lang)),
            ("nexus.updates", node.updates.to_string()),
            ("nexus.syncs", node.syncs.to_string()),
        ];
        let mut summary = vec![slot];
        let mut storage = row().gap_3();
        for (key, value) in values {
            let label = tr(lang, key);
            summary.push(format!("{label} {value}"));
            storage = storage.child(row().child(text(label, MUTED)).child(heading(value)));
        }
        card = card.child(
            storage
                .id(("nexus-resident", index))
                .role(gpui::Role::Group)
                .aria_label(summary.join(" · ")),
        );
    }
    if data.tick == 0 {
        if data.grid_side != 0
            && data.mode == LanMode::Hosting
            && data.nodes.iter().all(|node| node.local)
        {
            return card;
        }
        return card.child(text(tr(lang, "nexus.wait"), MUTED));
    }
    let traffic = byte_size(node.bytes, lang);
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
    card.child(metrics)
}

pub(super) fn telemetry(
    data: &LanSnapshot,
    viewport: gpui::Size<f32>,
    lang: Language,
    inspected: usize,
    cx: &mut Context<DesktopRuntime>,
) -> Div {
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
        if data.grid_side != 0 {
            return panel.child(grid::map(data, viewport, lang, inspected, cx));
        }
        panel = panel.child(strips(data, viewport.width, lang));
    }
    panel.children(
        data.nodes
            .iter()
            .enumerate()
            .map(|(index, node)| node_card(node, index, data, lang)),
    )
}

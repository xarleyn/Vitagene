//! A new world requires an explicit confirmation for the displayed grid size.

use super::view::{band, heading, row, text};
use super::*;
use crate::i18n::tr_fmt;

pub(super) const OPEN: &str = "nexus-expand";
pub(super) const CANCEL: &str = "nexus-expansion-cancel";

impl Nexus {
    pub(super) fn expansion_target(&self) -> Option<u8> {
        if self.snapshot.mode != LanMode::Hosting || self.snapshot.expanding {
            return None;
        }
        match self.snapshot.grid_side {
            0 => Some(3),
            3 => Some(5),
            5 => Some(7),
            _ => None,
        }
    }

    pub(super) fn cancel_expansion(&mut self) {
        self.confirm_side = None;
        self.focus = Some(OPEN);
    }

    // Consume this confirmation even if the underlying world has changed.
    pub(super) fn confirm_expansion(&mut self, side: u8, epoch: Option<u64>) -> bool {
        self.confirm_side.take() == Some(side)
            && self.confirm_epoch == epoch
            && self.expansion_target() == Some(side)
    }
}

impl DesktopRuntime {
    pub(super) fn nexus_expansion(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        if self.nexus.snapshot.expanding {
            let label = tr(lang, "nexus.expand.busy");
            return band().child(
                text(label.clone(), CYAN)
                    .id("nexus-expansion-progress")
                    .role(gpui::Role::Status)
                    .aria_label(label),
            );
        }
        let Some(side) = self.nexus.expansion_target() else {
            return text(tr(lang, "nexus.expand.limit"), MUTED);
        };
        let size = format!("{side}×{side}");
        if self.nexus.confirm_side != Some(side) {
            return row()
                .child(Self::pill_button(
                    OPEN,
                    tr_fmt(lang, "nexus.expand.open", &[&size]),
                    true,
                    CYAN,
                    cx,
                    move |this, _, cx| {
                        if this.nexus.expansion_target() == Some(side) {
                            this.nexus.confirm_side = Some(side);
                            this.nexus.confirm_epoch = this.bridge.status().world_epoch;
                            this.nexus.focus = Some(CANCEL);
                            cx.notify();
                        }
                    },
                ))
                .child(text(tr(lang, "nexus.expand.hint"), MUTED));
        }
        let cancel = Self::pill_button(
            CANCEL,
            tr(lang, "common.cancel"),
            false,
            TEXT,
            cx,
            |this, _, cx| {
                this.nexus.cancel_expansion();
                cx.notify();
            },
        );
        if self.nexus.confirm_epoch != self.bridge.status().world_epoch {
            let label = tr(lang, "nexus.expand.changed");
            return band()
                .child(
                    text(label.clone(), AMBER)
                        .id("nexus-expansion-changed")
                        .role(gpui::Role::Alert)
                        .aria_label(label),
                )
                .child(cancel);
        }
        let actions = row().child(cancel).child(Self::pill_button(
            "nexus-expansion-confirm",
            tr_fmt(lang, "nexus.expand.confirm", &[&size]),
            true,
            AMBER,
            cx,
            move |this, _, cx| {
                this.nexus.observe(this.nexus.service.snapshot());
                if this
                    .nexus
                    .confirm_expansion(side, this.bridge.status().world_epoch)
                {
                    this.nexus.focus = Some(a11y_ui::OVERLAY_ROOT_KEY);
                    this.expand_nexus_world(cx);
                    this.nexus.observe(this.nexus.service.snapshot());
                }
                cx.notify();
            },
        ));
        band()
            .child(heading(tr_fmt(lang, "nexus.expand.title", &[&size])))
            .child(text(tr(lang, "nexus.expand.copy"), TEXT))
            .child(text(tr(lang, "nexus.expand.local"), AMBER))
            .child(actions)
    }
}

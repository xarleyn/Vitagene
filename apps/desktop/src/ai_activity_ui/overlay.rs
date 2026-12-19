#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn ai_activity_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.ai_activity;
        let status = self.bridge.status();
        let tabs = AiActivityTab::ALL
            .into_iter()
            .map(|tab| {
                let active = state.tab == tab;
                Self::compact_button(
                    match tab {
                        AiActivityTab::Activity => "ai-tab-activity",
                        AiActivityTab::Approvals => "ai-tab-approvals",
                        AiActivityTab::Agents => "ai-tab-agents",
                        AiActivityTab::Research => "ai-tab-research",
                        AiActivityTab::Quota => "ai-tab-quota",
                    },
                    format!(
                        "{} {} {}",
                        if active { "▸" } else { "·" },
                        tr(lang, tab.label_key()),
                        tab.index() + 1
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.ai_activity.select_tab(tab);
                        this.ai_activity_persist_prefs();
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let context_line = format!(
            "world={} · branch={} · epoch={} · tick {} · rev {} · host={} · {}",
            state
                .world_id
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .branch_id
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .world_epoch
                .map(|epoch| epoch.to_string())
                .unwrap_or_else(|| "—".to_owned()),
            status.tick,
            status.revision,
            status.state_label(),
            tr(
                lang,
                AiActivityState::policy_store_label_key(state.repo_available)
            )
        );
        let content = match state.tab {
            AiActivityTab::Activity => self.ai_activity_section(lang, cx),
            AiActivityTab::Approvals => self.ai_approvals_section(lang, cx),
            AiActivityTab::Agents => self.ai_agents_section(lang, cx),
            AiActivityTab::Research => self.ai_research_section(lang, cx),
            AiActivityTab::Quota => self.ai_quota_section(lang, cx),
        };
        let mut card = div()
            .id("ai-activity-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "ai.title"))
            .w(relative(0.92))
            .max_w(scaled_rem(1480.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "ai.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "ai.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "ai-refresh",
                                tr(lang, "ai.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.ai_activity_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "ai-close",
                                tr(lang, "common.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&context_line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "ai.local_only_badge")),
            );
        if let Some(banner) = self.ai_error_banner(lang) {
            card = card.child(banner);
        }
        if let Some(note) = state.status_note_key {
            card = card.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {}",
                tr(lang, "ai.status_note"),
                tr(lang, note)
            )));
        }
        self.modal_backdrop(
            cx,
            card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, state.focus.label_key()),
                tr(lang, "ai.hint")
            )))
            .child(content),
            |this, cx| this.close_overlay(cx),
        )
    }
}

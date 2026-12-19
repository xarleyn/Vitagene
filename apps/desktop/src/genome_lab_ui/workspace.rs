//! Shared Genome Lab 3-pane workspace (VIT-174).
//!
//! One layout renders in both the modal overlay and the detached editor window:
//! a compact navigation column on the left (GENES outline with PRIORITY/COST,
//! filterable ISA opcode palette, compact reference library and optional
//! outline), a height-filling editor center (`flex_1` / `min_h(0)`), and a
//! scrollable inspector on the right (phenotype, details, validation, problems).
//! On narrow widths the side panes collapse into toggleable drawers so code
//! stays readable with no horizontal overflow. Nothing here touches the
//! simulation, `SimBridge`, RNG or `state_hash`.

#[allow(unused_imports)]
use super::*;

/// Left navigation pane width in logical pixels at 100% UI scale.
pub(crate) const LAB_WORKSPACE_NAV_WIDTH_PX: f32 = 240.0;
/// Right inspector pane width in logical pixels at 100% UI scale.
pub(crate) const LAB_WORKSPACE_INSPECTOR_WIDTH_PX: f32 = 310.0;
/// Below this available workspace width the side panes collapse to drawers.
pub(crate) const LAB_WORKSPACE_NARROW_WIDTH_PX: f32 = 1000.0;
/// Reserved bottom slot height for the unified status bar (VIT-177).
pub(crate) const LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX: f32 = 24.0;
/// Maximum height of a collapsed side drawer on narrow widths.
pub(crate) const LAB_WORKSPACE_DRAWER_MAX_HEIGHT_PX: f32 = 260.0;
/// Overlay card width fraction of the main window viewport.
pub(crate) const LAB_WORKSPACE_OVERLAY_WIDTH_FRACTION: f32 = 0.9;
/// Overlay card height fraction of the main window viewport.
pub(crate) const LAB_WORKSPACE_OVERLAY_HEIGHT_FRACTION: f32 = 0.94;
/// Overlay card maximum width in logical pixels at 100% UI scale.
pub(crate) const LAB_WORKSPACE_OVERLAY_MAX_WIDTH_PX: f32 = 1320.0;
/// Overlay card maximum height in logical pixels at 100% UI scale.
pub(crate) const LAB_WORKSPACE_OVERLAY_MAX_HEIGHT_PX: f32 = 920.0;
/// Overlay card horizontal padding + border (left + right) at 100% UI scale.
pub(crate) const LAB_WORKSPACE_OVERLAY_HORIZONTAL_PADDING_PX: f32 = 28.0;
/// Detached window workspace horizontal padding (left + right) at 100% UI scale.
pub(crate) const LAB_WORKSPACE_DETACHED_HORIZONTAL_PADDING_PX: f32 = 24.0;

/// Which narrow-width side drawer is open (only one at a time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LabWorkspaceDrawer {
    #[default]
    Closed,
    Navigation,
    Inspector,
}

/// Pure layout decision shared by overlay and detached window tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LabWorkspaceLayout {
    pub(crate) narrow: bool,
    pub(crate) nav_width_px: Option<f32>,
    pub(crate) inspector_width_px: Option<f32>,
    pub(crate) status_slot_height_px: f32,
    pub(crate) center_min_width_px: f32,
}

impl LabWorkspaceLayout {
    /// Computes the 3-pane geometry for the available inner workspace width.
    pub(crate) fn for_width(available_width_px: f32, metrics: UiMetrics) -> Self {
        let available_width_px = available_width_px.max(0.0);
        let narrow = available_width_px < metrics.scaled(LAB_WORKSPACE_NARROW_WIDTH_PX);
        let status_slot_height_px = metrics.scaled(LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX);
        if narrow {
            Self {
                narrow: true,
                nav_width_px: None,
                inspector_width_px: None,
                status_slot_height_px,
                center_min_width_px: available_width_px,
            }
        } else {
            let nav_width_px = metrics.scaled(LAB_WORKSPACE_NAV_WIDTH_PX);
            let inspector_width_px = metrics.scaled(LAB_WORKSPACE_INSPECTOR_WIDTH_PX);
            Self {
                narrow: false,
                nav_width_px: Some(nav_width_px),
                inspector_width_px: Some(inspector_width_px),
                status_slot_height_px,
                center_min_width_px: (available_width_px - nav_width_px - inspector_width_px)
                    .max(0.0),
            }
        }
    }
}

/// Inner workspace width available inside the modal overlay card.
pub(crate) fn lab_overlay_available_width(viewport_width_px: f32, metrics: UiMetrics) -> f32 {
    let card_width = (viewport_width_px * LAB_WORKSPACE_OVERLAY_WIDTH_FRACTION)
        .min(metrics.scaled(LAB_WORKSPACE_OVERLAY_MAX_WIDTH_PX));
    (card_width - metrics.scaled(LAB_WORKSPACE_OVERLAY_HORIZONTAL_PADDING_PX)).max(0.0)
}

/// Inner workspace width available inside the detached editor window.
pub(crate) fn lab_detached_available_width(viewport_width_px: f32, metrics: UiMetrics) -> f32 {
    (viewport_width_px - metrics.scaled(LAB_WORKSPACE_DETACHED_HORIZONTAL_PADDING_PX)).max(0.0)
}

impl DesktopRuntime {
    pub(crate) fn toggle_lab_workspace_drawer(
        &mut self,
        drawer: LabWorkspaceDrawer,
        cx: &mut Context<Self>,
    ) {
        self.lab_editor.workspace_drawer = if self.lab_editor.workspace_drawer == drawer {
            LabWorkspaceDrawer::Closed
        } else {
            drawer
        };
        cx.notify();
    }

    fn lab_workspace_center(&self, tab: GenomeLabTab, cx: &mut Context<Self>) -> Stateful<Div> {
        let lang = self.ui.language;
        let body = match tab {
            GenomeLabTab::Editor => self.genome_lab_editor_tab(cx),
            GenomeLabTab::Explorer => self.genome_lab_explorer_tab(cx),
            GenomeLabTab::Compare => self.genome_lab_compare_tab(cx),
            GenomeLabTab::Sandbox => self.genome_lab_sandbox_tab(cx),
            GenomeLabTab::Apply => self.genome_lab_apply_tab(cx),
        };
        let pane = div()
            .id("lab-workspace-center")
            .debug_selector(|| "lab-workspace-center".into())
            .role(gpui::Role::Region)
            .aria_label(tr(lang, "lab.workspace.center"))
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .p_2();
        if tab == GenomeLabTab::Editor {
            pane.overflow_hidden().child(body)
        } else {
            pane.overflow_y_scroll().child(body)
        }
    }

    fn lab_workspace_nav_content(&self, tab: GenomeLabTab, cx: &mut Context<Self>) -> Div {
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .min_w(px(0.0))
            .child(self.lab_workspace_genes_section(cx))
            .child(self.lab_workspace_opcodes_section(cx))
            .child(self.reference_library(cx));
        if tab == GenomeLabTab::Editor
            && let Some(outline) = self.lab_editor_outline_panel(cx)
        {
            content = content.child(outline);
        }
        content
    }

    fn lab_workspace_inspector_content(&self, tab: GenomeLabTab, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let phenotype_model = self
            .genome_lab
            .compiled()
            .map(|assembled| PhenotypeBlockModel::from_genome(&assembled.genome))
            .unwrap_or_else(PhenotypeBlockModel::unavailable);
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .min_w(px(0.0))
            .child(self.phenotype_inspector_compact(lang, Some(&phenotype_model), cx))
            .child(self.lab_inspector_details(lang))
            .child(self.lab_validation_panel(cx));
        if tab == GenomeLabTab::Editor {
            content = content.child(self.lab_editor_problems_panel(cx));
        }
        content
    }

    fn lab_workspace_nav_pane(
        &self,
        tab: GenomeLabTab,
        layout: LabWorkspaceLayout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let width = layout.nav_width_px.unwrap_or(0.0);
        div()
            .id("lab-workspace-nav")
            .debug_selector(|| "lab-workspace-nav".into())
            .role(gpui::Role::Navigation)
            .aria_label(tr(lang, "lab.workspace.navigation"))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p_2()
            .border_r_1()
            .border_color(rgb(LINE))
            .child(self.lab_workspace_nav_content(tab, cx))
    }

    fn lab_workspace_inspector_pane(
        &self,
        tab: GenomeLabTab,
        layout: LabWorkspaceLayout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let width = layout.inspector_width_px.unwrap_or(0.0);
        div()
            .id("lab-workspace-inspector")
            .debug_selector(|| "lab-workspace-inspector".into())
            .role(gpui::Role::Complementary)
            .aria_label(tr(lang, "lab.workspace.inspector"))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p_2()
            .border_l_1()
            .border_color(rgb(LINE))
            .child(self.lab_workspace_inspector_content(tab, cx))
    }

    fn lab_workspace_nav_drawer(
        &self,
        tab: GenomeLabTab,
        metrics: UiMetrics,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        div()
            .id("lab-workspace-nav-drawer")
            .debug_selector(|| "lab-workspace-nav-drawer".into())
            .role(gpui::Role::Navigation)
            .aria_label(tr(lang, "lab.workspace.navigation"))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w(px(0.0))
            .max_h(px(metrics.scaled(LAB_WORKSPACE_DRAWER_MAX_HEIGHT_PX)))
            .overflow_y_scroll()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(self.lab_workspace_nav_content(tab, cx))
    }

    fn lab_workspace_inspector_drawer(
        &self,
        tab: GenomeLabTab,
        metrics: UiMetrics,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        div()
            .id("lab-workspace-inspector-drawer")
            .debug_selector(|| "lab-workspace-inspector-drawer".into())
            .role(gpui::Role::Complementary)
            .aria_label(tr(lang, "lab.workspace.inspector"))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w(px(0.0))
            .max_h(px(metrics.scaled(LAB_WORKSPACE_DRAWER_MAX_HEIGHT_PX)))
            .overflow_y_scroll()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(self.lab_workspace_inspector_content(tab, cx))
    }

    fn lab_workspace_status_slot(&self, layout: LabWorkspaceLayout) -> Stateful<Div> {
        let lang = self.ui.language;
        let draft_id = self
            .genome_lab
            .draft_id()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "—".to_string());
        let revision = self
            .genome_lab
            .revision()
            .map(|rev| rev.to_string())
            .unwrap_or_else(|| "—".to_string());
        let (state_glyph, state_text, state_color) = match self.genome_lab.draft_state() {
            Some(vitagene_genome_lab::DraftState::Editing) => {
                ("✎", tr(lang, "lab.state.editing"), AMBER)
            }
            Some(vitagene_genome_lab::DraftState::Valid) => {
                ("✓", tr(lang, "lab.state.valid"), TEAL)
            }
            Some(vitagene_genome_lab::DraftState::Invalid) => {
                ("⚠", tr(lang, "lab.state.invalid"), AMBER)
            }
            None => ("—", "—".to_string(), MUTED),
        };
        div()
            .id("lab-status-slot")
            .debug_selector(|| "lab-workspace-status-slot".into())
            .role(gpui::Role::Status)
            .aria_label(tr(lang, "lab.workspace.status_slot"))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .h(px(layout.status_slot_height_px))
            .min_w(px(0.0))
            .overflow_hidden()
            .px_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(div().min_w(px(0.0)).truncate().child(format!(
                "{} {draft_id} · {} {revision}",
                tr(lang, "lab.draft"),
                tr(lang, "lab.revision"),
            )))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(state_color))
                    .child(format!("{state_glyph} {state_text}")),
            )
    }

    /// Shared 3-pane Genome Lab workspace used by the modal overlay and the
    /// detached `GenomeEditorWindow`. `available_width_px` is the inner width
    /// after the surface's horizontal padding.
    pub(crate) fn genome_lab_workspace(
        &self,
        available_width_px: f32,
        tab: GenomeLabTab,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let lang = self.ui.language;
        let metrics = self.ui.metrics();
        let layout = LabWorkspaceLayout::for_width(available_width_px, metrics);
        let drawer = self.lab_editor.workspace_drawer;

        let mut root = div()
            .id("lab-workspace-root")
            .debug_selector(|| "lab-workspace-root".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .gap_2()
            .overflow_hidden();

        if layout.narrow {
            let nav_open = drawer == LabWorkspaceDrawer::Navigation;
            let inspector_open = drawer == LabWorkspaceDrawer::Inspector;
            let toggle_bar = div()
                .id("lab-workspace-drawer-bar")
                .debug_selector(|| "lab-workspace-drawer-bar".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .w_full()
                .min_w(px(0.0))
                .child(
                    Self::lab_compact_button(
                        "lab-workspace-toggle-nav",
                        format!("☰ {}", tr(lang, "lab.workspace.toggle_nav")),
                        nav_open,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.toggle_lab_workspace_drawer(LabWorkspaceDrawer::Navigation, cx);
                        },
                    )
                    .aria_expanded(nav_open)
                    .debug_selector(|| "lab-workspace-toggle-nav".into()),
                )
                .child(
                    Self::lab_compact_button(
                        "lab-workspace-toggle-inspector",
                        format!("☰ {}", tr(lang, "lab.workspace.toggle_inspector")),
                        inspector_open,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.toggle_lab_workspace_drawer(LabWorkspaceDrawer::Inspector, cx);
                        },
                    )
                    .aria_expanded(inspector_open)
                    .debug_selector(|| "lab-workspace-toggle-inspector".into()),
                );
            root = root.child(toggle_bar);
            match drawer {
                LabWorkspaceDrawer::Navigation => {
                    root = root.child(self.lab_workspace_nav_drawer(tab, metrics, cx));
                }
                LabWorkspaceDrawer::Inspector => {
                    root = root.child(self.lab_workspace_inspector_drawer(tab, metrics, cx));
                }
                LabWorkspaceDrawer::Closed => {}
            }
        }

        let mut row = div()
            .id("lab-workspace-row")
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .gap_2()
            .overflow_hidden();
        if !layout.narrow {
            row = row.child(self.lab_workspace_nav_pane(tab, layout, cx));
        }
        row = row.child(self.lab_workspace_center(tab, cx));
        if !layout.narrow {
            row = row.child(self.lab_workspace_inspector_pane(tab, layout, cx));
        }

        root.child(row)
            .child(self.lab_workspace_status_slot(layout))
    }
}

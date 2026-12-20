#[allow(unused_imports)]
use super::*;

use crate::genome_lab::{GenomeTemplateId, LabGuardKind, file_name_lossy};

fn sanitized_text(value: &str) -> String {
    crate::i18n::sanitize_display(value)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub(crate) enum LabPopup {
    #[default]
    Closed,
    File(usize),
    Templates(usize),
    Recent(usize),
    Status,
}

#[derive(Clone, Copy)]
enum FileAction {
    New,
    Open,
    Save,
    SaveAs,
    Import,
    Export,
    Cell,
    Templates,
    Recent,
    Close,
    Template(GenomeTemplateId),
    RecentFile(usize),
    Back,
}

const FILE_ACTIONS: [(FileAction, &str); 10] = [
    (FileAction::New, "lab.doc.new"),
    (FileAction::Open, "lab.doc.open"),
    (FileAction::Save, "lab.doc.save"),
    (FileAction::SaveAs, "lab.doc.save_as"),
    (FileAction::Import, "lab.doc.import_vgen"),
    (FileAction::Export, "lab.doc.export_vgen"),
    (FileAction::Cell, "lab.doc.import_cell"),
    (FileAction::Templates, "lab.doc.templates"),
    (FileAction::Recent, "lab.doc.recent"),
    (FileAction::Close, "lab.doc.close_tab"),
];

const MODES: [(GenomeLabTab, &str, &str); 5] = [
    (GenomeLabTab::Editor, "lab-tab-editor", "lab.chrome.editor"),
    (
        GenomeLabTab::Explorer,
        "lab-tab-explorer",
        "lab.chrome.explorer",
    ),
    (
        GenomeLabTab::Compare,
        "lab-tab-compare",
        "lab.chrome.compare",
    ),
    (
        GenomeLabTab::Sandbox,
        "lab-tab-sandbox",
        "lab.chrome.sandbox",
    ),
    (GenomeLabTab::Apply, "lab-tab-apply", "lab.chrome.apply"),
];

impl DesktopRuntime {
    pub(super) fn lab_doc_button(
        id: SharedString,
        label: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        active: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut DesktopRuntime, &mut Window, &mut Context<DesktopRuntime>) + 'static,
    ) -> Stateful<Div> {
        let tooltip: SharedString = tooltip.into();
        let key = id.to_string();
        let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let transient = key.starts_with("lab-file-item-") || key.starts_with("lab-start-");
        let focus_for_click = handle.clone();
        let selector = key.clone();
        let button = div()
            .id(id)
            .debug_selector(move || selector.clone())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .min_w(px(26.0))
            .px(px(6.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if !transient {
                    window.focus(&focus_for_click, cx);
                }
                cx.stop_propagation();
                on_click(this, window, cx);
            }))
            .child(div().min_w(px(0.0)).truncate().child(label.into()));
        let button = a11y_ui::a11y_style_control(
            button,
            &handle,
            &key,
            gpui::Role::Button,
            tooltip.to_string(),
        );
        attach_tooltip(lab_button_style(button, &key, active), tooltip)
    }

    fn activate_lab_file(&mut self, action: FileAction, cx: &mut Context<Self>) {
        self.lab_popup = LabPopup::Closed;
        match action {
            FileAction::New => self.genome_lab_new_empty_tab(cx),
            FileAction::Open => self.genome_lab_open_prompt(cx),
            FileAction::Save => self.genome_lab_file_save_action(cx),
            FileAction::SaveAs => self.genome_lab_save_as_action(cx),
            FileAction::Import => self.genome_lab_import_vgen_prompt(cx),
            FileAction::Export => self.genome_lab_export_prompt(cx),
            FileAction::Cell => self.genome_lab_import_selected_cell_action(cx),
            FileAction::Close => self.genome_lab_request_close_active_tab(cx),
            FileAction::Templates => self.lab_popup = LabPopup::Templates(0),
            FileAction::Recent => self.lab_popup = LabPopup::Recent(0),
            FileAction::Template(template) => self.genome_lab_new_from_template(template, cx),
            FileAction::RecentFile(index) => self.genome_lab_open_recent(index, cx),
            FileAction::Back => self.lab_popup = LabPopup::File(0),
        }
        cx.notify();
    }

    fn lab_file_entries(&self) -> Vec<(FileAction, String, String)> {
        let lang = self.ui.language;
        let back = || {
            (
                FileAction::Back,
                format!("‹ {}", tr(lang, "lab.chrome.back")),
                "Esc".to_owned(),
            )
        };
        match self.lab_popup {
            LabPopup::File(_) => FILE_ACTIONS
                .iter()
                .map(|&(action, key)| {
                    let mut text = tr(lang, key);
                    if matches!(action, FileAction::Templates | FileAction::Recent) {
                        text.push_str("   ›");
                    }
                    (action, text.clone(), text)
                })
                .collect(),
            LabPopup::Templates(_) => GenomeTemplateId::ALL
                .into_iter()
                .map(|template| {
                    let text = tr(lang, template.label_key());
                    (
                        FileAction::Template(template),
                        text,
                        template.suggested_file_name().to_string(),
                    )
                })
                .chain(std::iter::once(back()))
                .collect(),
            LabPopup::Recent(_) => self
                .ui
                .genome_editor_recent_files
                .iter()
                .take(crate::genome_lab::MAX_RECENT_FILES)
                .enumerate()
                .map(|(index, path)| {
                    (
                        FileAction::RecentFile(index),
                        sanitized_text(&file_name_lossy(path)),
                        sanitized_text(&path.to_string_lossy()),
                    )
                })
                .chain(std::iter::once(back()))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn toggle_file_menu(&mut self, cx: &mut Context<Self>) {
        self.lab_popup = match self.lab_popup {
            LabPopup::Closed | LabPopup::Status => LabPopup::File(0),
            _ => LabPopup::Closed,
        };
        cx.notify();
    }

    /// Capture before the focused text editor can consume popup navigation.
    pub(crate) fn lab_chrome_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        if self.lab_guard.is_some() || self.genome_lab.apply_state().open {
            return mods.control && matches!(key.as_str(), "s" | "o" | "n" | "w" | "tab");
        }
        if mods.alt && !mods.control && !mods.platform && !mods.shift {
            match key.as_str() {
                "f" => self.toggle_file_menu(cx),
                "i" => self.toggle_lab_status(cx),
                "1" | "2" | "3" | "4" | "5" => {
                    self.lab_popup = LabPopup::Closed;
                    let index = (key.as_bytes()[0] - b'1') as usize;
                    self.catalogue_genome_lab_tab(MODES[index].0, cx);
                }
                _ => return false,
            }
            return true;
        }
        if mods.control && !mods.platform && !mods.alt {
            match (mods.shift, key.as_str()) {
                (false, "n") => self.activate_lab_file(FileAction::New, cx),
                (false, "o") => self.activate_lab_file(FileAction::Open, cx),
                (false, "s") => self.activate_lab_file(FileAction::Save, cx),
                (true, "s") => self.activate_lab_file(FileAction::SaveAs, cx),
                (false, "w") => self.activate_lab_file(FileAction::Close, cx),
                (_, "tab") => {
                    self.lab_popup = LabPopup::Closed;
                    self.genome_lab_cycle_tab(!mods.shift, cx);
                }
                _ => return self.lab_popup != LabPopup::Closed,
            }
            return true;
        }
        if self.lab_popup == LabPopup::Closed {
            return false;
        }
        if self.lab_popup == LabPopup::Status {
            if matches!(key.as_str(), "escape" | "esc")
                && !self.lab_editor.problems.picker().is_open()
            {
                self.toggle_lab_status(cx);
            } else {
                self.lab_editor_problems_key(event, cx);
            }
            return true;
        }
        let entries = self.lab_file_entries();
        let count = entries.len();
        let (LabPopup::File(index) | LabPopup::Templates(index) | LabPopup::Recent(index)) =
            self.lab_popup
        else {
            return false;
        };
        let index = index.min(count - 1);
        let next = match key.as_str() {
            "up" => (index + count - 1) % count,
            "down" => (index + 1) % count,
            "tab" if mods.shift => (index + count - 1) % count,
            "tab" => (index + 1) % count,
            "home" => 0,
            "end" => count - 1,
            "escape" | "esc" | "left" => {
                self.lab_popup = match self.lab_popup {
                    LabPopup::Templates(_) => LabPopup::File(7),
                    LabPopup::Recent(_) => LabPopup::File(8),
                    _ => LabPopup::Closed,
                };
                cx.notify();
                return true;
            }
            "enter" | "space" | "right" => {
                let action = entries[index].0;
                if !event.is_held
                    && (key != "right"
                        || matches!(action, FileAction::Templates | FileAction::Recent))
                {
                    self.activate_lab_file(action, cx);
                }
                return true;
            }
            _ => return true,
        };
        self.lab_popup = match self.lab_popup {
            LabPopup::Templates(_) => LabPopup::Templates(next),
            LabPopup::Recent(_) => LabPopup::Recent(next),
            _ => LabPopup::File(next),
        };
        cx.notify();
        true
    }

    /// Single shared row. Keep the window controls fixed outside the tab scroller.
    pub(crate) fn genome_lab_documents_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let lang = self.ui.language;
        let active_id = self.genome_lab.active_tab_id();
        let file_open = !matches!(self.lab_popup, LabPopup::Closed | LabPopup::Status);
        let mut bar = div()
            .id("lab-documents-bar")
            .debug_selector(|| "lab-documents-bar".to_string())
            .role(gpui::Role::Toolbar)
            .aria_label(tr(lang, "lab.title"))
            .flex_1()
            .min_w(px(0.0))
            .h(px(36.0))
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(
                Self::lab_doc_button(
                    "lab-file".into(),
                    format!("{} ▾", tr(lang, "lab.chrome.file")),
                    tr_fmt(lang, "lab.chrome.alt", &[&tr(lang, "lab.chrome.file"), "F"]),
                    file_open,
                    cx,
                    |rt, _, cx| rt.toggle_file_menu(cx),
                )
                .aria_expanded(file_open),
            );
        for (index, (id, glyph)) in [
            ("lab-doc-new", "+".to_owned()),
            ("lab-doc-open", tr(lang, "lab.chrome.open")),
            ("lab-doc-save", tr(lang, "lab.chrome.save")),
            ("lab-doc-save-as", "…".to_owned()),
        ]
        .into_iter()
        .enumerate()
        {
            let (action, key) = FILE_ACTIONS[index];
            bar = bar.child(Self::lab_doc_button(
                id.into(),
                glyph,
                tr(lang, key),
                false,
                cx,
                move |rt, _, cx| rt.activate_lab_file(action, cx),
            ));
        }
        let mut tabs = div()
            .id("lab-document-tabs")
            .debug_selector(|| "lab-document-tabs".into())
            .track_scroll(&self.lab_tab_scroll)
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll();
        for tab in self.genome_lab.tabs() {
            let active = tab.id == active_id;
            let title = sanitized_text(&tab.title);
            let label = if tab.is_dirty() {
                format!("● {title}")
            } else {
                title.clone()
            };
            let tooltip = tab
                .path
                .as_ref()
                .map(|p| sanitized_text(&p.to_string_lossy()))
                .unwrap_or(title);
            let id = tab.id;
            tabs = tabs.child(
                div()
                    .when(active, |item| {
                        item.debug_selector(|| "lab-active-document".into())
                    })
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(
                        Self::lab_doc_button(
                            format!("lab-doc-tab-{}", id.raw()).into(),
                            label,
                            tooltip,
                            active,
                            cx,
                            move |rt, _, cx| {
                                rt.lab_popup = LabPopup::Closed;
                                rt.genome_lab_switch_tab_id(id, cx);
                            },
                        )
                        .max_w(px(156.0))
                        .aria_toggled(a11y_ui::toggled(active)),
                    )
                    .child(Self::lab_doc_button(
                        format!("lab-doc-tab-close-{}", id.raw()).into(),
                        "✕",
                        tr(lang, "lab.doc.close_tab"),
                        false,
                        cx,
                        move |rt, _, cx| {
                            rt.lab_popup = LabPopup::Closed;
                            rt.genome_lab_request_close_tab(id, cx)
                        },
                    )),
            );
        }
        bar = bar.child(tabs);
        for (index, (tab, id, label)) in MODES.into_iter().enumerate() {
            let active = self.genome_lab.tab() == tab;
            let tooltip = tr_fmt(
                lang,
                "lab.chrome.alt",
                &[&tr(lang, tab.label_key()), &(index + 1).to_string()],
            );
            bar = bar.child(
                Self::lab_doc_button(
                    id.into(),
                    tr(lang, label),
                    tooltip,
                    active,
                    cx,
                    move |rt, _, cx| {
                        rt.lab_popup = LabPopup::Closed;
                        rt.catalogue_genome_lab_tab(tab, cx);
                    },
                )
                .aria_toggled(a11y_ui::toggled(active)),
            );
        }
        bar
    }

    pub(super) fn lab_popup_view(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let content = match self.lab_popup {
            LabPopup::Closed => return None,
            LabPopup::Status => self.lab_status_panel(cx),
            LabPopup::File(index) | LabPopup::Templates(index) | LabPopup::Recent(index) => {
                self.lab_file_menu(index, cx)
            }
        };
        Some(
            div()
                .id("lab-popup-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|rt, _, _, cx| {
                    cx.stop_propagation();
                    rt.lab_popup = LabPopup::Closed;
                    cx.notify();
                }))
                .child(content),
        )
    }

    fn lab_file_menu(&self, selected: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let lang = self.ui.language;
        let mut menu = div()
            .id("lab-file-menu")
            .debug_selector(|| "lab-file-menu".into())
            .role(gpui::Role::Menu)
            .aria_label(tr(lang, "lab.chrome.file"))
            .absolute()
            .top_0()
            .left_0()
            .w(px(342.0))
            .max_w(relative(1.0))
            .max_h(relative(1.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p(px(6.0))
            .bg(rgb(PANEL_ALT))
            .border_1()
            .border_color(rgb(LINE))
            .rounded_sm()
            .shadow_lg()
            .occlude()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()));
        if matches!(self.lab_popup, LabPopup::Recent(_))
            && self.ui.genome_editor_recent_files.is_empty()
        {
            menu = menu.child(
                div()
                    .p(px(6.0))
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.chrome.empty")),
            );
        }
        for (index, (action, label, tooltip)) in self.lab_file_entries().into_iter().enumerate() {
            let active = selected == index;
            let item = Self::lab_doc_button(
                format!("lab-file-item-{index}").into(),
                label,
                tooltip,
                active,
                cx,
                move |rt, _, cx| rt.activate_lab_file(action, cx),
            )
            .w_full()
            .justify_start()
            .role(gpui::Role::MenuItem)
            .aria_selected(active)
            .when(active, |item| item.border_2().border_color(rgb(CYAN)));
            menu = menu.child(item);
        }
        menu.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(MUTED))
                .p(px(6.0))
                .child(tr(lang, "lab.chrome.shortcuts")),
        )
    }

    pub(crate) fn genome_lab_guard_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let title = tr(lang, "lab.doc.guard.title");
        let detail = tr(lang, "lab.doc.guard.unsaved");
        let tab_label = match self.lab_guard {
            Some(guard) => match guard.kind {
                LabGuardKind::CloseTab(id) => self
                    .genome_lab
                    .tab_by_id(id)
                    .map(|tab| sanitized_text(&tab.title))
                    .unwrap_or_else(|| "—".to_string()),
            },
            None => "—".to_string(),
        };
        let card = div()
            .id("lab-guard-card")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .max_w(scaled_rem(560.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_md()
            .border_2()
            .border_color(rgb(AMBER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {title}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format!("{tab_label} · {detail}")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::lab_compact_button(
                        "lab-guard-cancel",
                        tr(lang, "lab.doc.guard.cancel"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_cancel(cx),
                    ))
                    .child(Self::lab_compact_button(
                        "lab-guard-discard",
                        tr(lang, "lab.doc.guard.discard"),
                        true,
                        AMBER,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_discard(cx),
                    ))
                    .child(Self::lab_compact_button(
                        "lab-guard-save",
                        tr(lang, "lab.doc.guard.save"),
                        false,
                        TEAL,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_save(cx),
                    )),
            );
        self.modal_backdrop(cx, card, |this, cx| this.genome_lab_guard_cancel(cx))
    }
}

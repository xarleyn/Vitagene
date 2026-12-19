//! Detached Genome Editor window root view (VIT-134, ADR-0016).
//!
//! The window is a thin GPUI root-view: it owns only per-window view state
//! (focus, tab, cursor mirror, selection, scroll offset, close prompt) and
//! delegates every draft/validation/compare/sandbox/apply operation to the
//! shared `DesktopRuntime` entity. It never creates a `SimBridge`/`SimHost`.

#[allow(unused_imports)]
use crate::*;

use gpui::{KeyDownEvent, ScrollDelta, ScrollEvent};

pub(crate) struct GenomeEditorWindow {
    runtime: Entity<DesktopRuntime>,
    focus_handle: FocusHandle,
    view_state: GenomeEditorViewState,
    window_id: WindowId,
    pending_close_prompt: Option<ClosePromptKind>,
    close_allow: bool,
    frame_scheduled: bool,
    last_window_title: String,
    #[allow(dead_code)]
    runtime_observe_sub: Subscription,
    #[allow(dead_code)]
    bounds_sub: Subscription,
}

impl GenomeEditorWindow {
    pub(crate) fn new(
        runtime: Entity<DesktopRuntime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let view_state = runtime.read_with(cx, |rt, _| {
            let slot = &rt.detached.genome_editor;
            let mut state = slot.view_state.clone();
            state.tab = slot.active_tab;
            state
        });
        let runtime_observe_sub = cx.observe(&runtime, |_this, _runtime, cx| {
            cx.notify();
        });
        let runtime_for_bounds = runtime.clone();
        let bounds_sub = cx.observe_window_bounds(window, move |_this, window, cx| {
            let bounds = window.window_bounds();
            runtime_for_bounds.update(cx, |rt, cx| rt.update_detached_bounds(bounds, cx));
        });
        let weak_self = cx.weak_entity();
        window.on_window_should_close(cx, move |_window, app| {
            weak_self
                .update(app, |editor, cx| editor.handle_should_close(cx))
                .unwrap_or(true)
        });
        let last_window_title = runtime.read_with(cx, |rt, _| rt.genome_lab_window_title());
        window.set_window_title(&last_window_title);
        Self {
            runtime,
            focus_handle,
            view_state,
            window_id: window.window_handle().window_id(),
            pending_close_prompt: None,
            close_allow: false,
            frame_scheduled: false,
            last_window_title,
            runtime_observe_sub,
            bounds_sub,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn view_state(&self) -> &GenomeEditorViewState {
        &self.view_state
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pending_close_prompt(&self) -> Option<ClosePromptKind> {
        self.pending_close_prompt
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn runtime(&self) -> Entity<DesktopRuntime> {
        self.runtime.clone()
    }

    pub(crate) fn select_tab(&mut self, tab: GenomeLabTab, cx: &mut Context<Self>) {
        self.view_state.tab = tab;
        let state = self.view_state.clone();
        self.runtime.update(cx, |rt, cx| {
            rt.store_detached_view_state(&state);
            rt.catalogue_genome_lab_tab(tab, cx);
        });
        cx.notify();
    }

    pub(crate) fn on_reattach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.view_state.clone();
        let window_id = self.window_id;
        let close_now = self.runtime.update(cx, |rt, cx| {
            rt.reattach_from_editor(&state, Some(window_id), cx)
        });
        if close_now {
            window.remove_window();
        }
        cx.notify();
    }

    fn on_close_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main_open = self
            .runtime
            .read_with(cx, |rt, _| rt.main_window_open && rt.main_window.is_some());
        if main_open {
            self.on_reattach(window, cx);
            return;
        }
        let (apply_busy, unsaved) = self.runtime.read_with(cx, |rt, _| {
            (
                rt.genome_lab_apply_in_flight(),
                rt.genome_lab_has_unsaved_changes(),
            )
        });
        if apply_busy {
            self.pending_close_prompt = Some(ClosePromptKind::ApplyInFlight);
            cx.notify();
            return;
        }
        if unsaved && !self.close_allow {
            self.pending_close_prompt = Some(ClosePromptKind::UnsavedDraft);
            cx.notify();
            return;
        }
        self.runtime
            .update(cx, |rt, cx| rt.finalize_editor_last_window_close(cx));
        window.remove_window();
        cx.notify();
    }

    fn on_reopen_main(&mut self, cx: &mut Context<Self>) {
        self.runtime.update(cx, |rt, cx| rt.open_main_window(cx));
        cx.notify();
    }

    pub(crate) fn handle_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        let main_open = self
            .runtime
            .read_with(cx, |rt, _| rt.main_window_open && rt.main_window.is_some());
        if main_open {
            let state = self.view_state.clone();
            self.runtime.update(cx, |rt, cx| {
                rt.apply_reattach_view_state(&state);
                rt.ui.genome_editor_detached = false;
                rt.ui.open_overlay(Overlay::GenomeLab);
                rt.detached.genome_editor.opening = false;
                rt.detached.genome_editor.window_id = None;
                rt.detached.genome_editor.handle = None;
                rt.lab_focus = None;
                rt.sync_ui_session_file();
                cx.notify();
            });
            cx.notify();
            return true;
        }
        let (apply_busy, unsaved) = self.runtime.read_with(cx, |rt, _| {
            (
                rt.genome_lab_apply_in_flight(),
                rt.genome_lab_has_unsaved_changes(),
            )
        });
        if apply_busy {
            self.pending_close_prompt = Some(ClosePromptKind::ApplyInFlight);
            cx.notify();
            return false;
        }
        if unsaved && !self.close_allow {
            self.pending_close_prompt = Some(ClosePromptKind::UnsavedDraft);
            cx.notify();
            return false;
        }
        self.runtime
            .update(cx, |rt, cx| rt.finalize_editor_last_window_close(cx));
        true
    }

    pub(crate) fn handle_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        if modifiers.control && !modifiers.alt && !modifiers.platform {
            if modifiers.shift && lower == "s" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_save_as_action(cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if modifiers.shift && lower == "tab" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_cycle_tab(false, cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !modifiers.shift && lower == "tab" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_cycle_tab(true, cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !modifiers.shift && lower == "s" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_file_save_action(cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !modifiers.shift && lower == "o" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_open_prompt(cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !modifiers.shift && lower == "n" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_new_empty_tab(cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !modifiers.shift && lower == "w" {
                self.runtime
                    .update(cx, |rt, cx| rt.genome_lab_request_close_active_tab(cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            return;
        }
        if modifiers.alt || modifiers.platform {
            return;
        }
        if key == "escape" {
            let mut closed_overlay = false;
            self.runtime.update(cx, |rt, cx| {
                if rt.lab_guard.is_some() {
                    rt.genome_lab_guard_cancel(cx);
                    closed_overlay = true;
                    cx.notify();
                } else if rt.lab_template_picker_open {
                    rt.lab_template_picker_open = false;
                    closed_overlay = true;
                    cx.notify();
                } else if rt.genome_lab.apply_state().open {
                    rt.genome_lab.apply_close();
                    rt.poll_requested = true;
                    closed_overlay = true;
                    cx.notify();
                }
            });
            if closed_overlay {
                cx.stop_propagation();
                cx.notify();
            } else {
                window.focus(&self.focus_handle, cx);
            }
            return;
        }
        let tab = self.view_state.tab;
        let cursor = self.view_state.cursor;
        let runtime = self.runtime.clone();
        let new_cursor = runtime.update(cx, |rt, cx| {
            if rt.genome_lab.apply_state().open {
                return cursor;
            }
            rt.genome_lab.set_cursor(cursor);
            rt.genome_lab_text_key(event, tab);
            let updated = rt.genome_lab.cursor();
            cx.notify();
            updated
        });
        self.view_state.cursor = new_cursor;
        if modifiers.shift {
            if let Some((start, end)) =
                event_selection_range(&self.view_state.selection, cursor, new_cursor)
            {
                self.view_state.selection = Some((start, end));
            }
        } else if new_cursor != cursor {
            self.view_state.selection = None;
        }
        let state = self.view_state.clone();
        runtime.update(cx, |rt, _| rt.store_detached_view_state(&state));
        cx.notify();
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * 16.0,
        };
        self.view_state.scroll_offset = (self.view_state.scroll_offset - delta).max(0.0);
        let state = self.view_state.clone();
        self.runtime
            .update(cx, |rt, _| rt.store_detached_view_state(&state));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.handle_key(event, window, cx);
    }

    fn editor_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let accessible = a11y_ui::accessible_label(label.as_ref());
        div()
            .id(id)
            .accessibility_id(id)
            .role(gpui::Role::Button)
            .aria_label(accessible)
            .aria_toggled(a11y_ui::toggled(active))
            .focusable()
            .tab_stop(true)
            .focus(|style| style.border_2().border_color(rgb(FOCUS_RING.color)))
            .flex()
            .items_center()
            .justify_center()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(if active { rgb(accent) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0A131D) })
            .text_xs()
            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                on_click(this, window, cx);
            }))
            .child(label)
    }

    fn close_prompt_overlay(&self, prompt: ClosePromptKind, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.runtime.read_with(cx, |rt, _| rt.ui.language);
        let (title, detail, can_discard) = match prompt {
            ClosePromptKind::UnsavedDraft => (
                tr(lang, "lab.close_prompt.title"),
                tr(lang, "lab.close_prompt.unsaved"),
                true,
            ),
            ClosePromptKind::ApplyInFlight => (
                tr(lang, "lab.close_prompt.title"),
                tr(lang, "lab.close_prompt.apply_busy"),
                false,
            ),
        };
        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        actions = actions.child(Self::editor_button(
            "editor-close-prompt-cancel",
            tr(lang, "lab.close_prompt.cancel"),
            false,
            CYAN,
            cx,
            |this, _window, cx| {
                this.pending_close_prompt = None;
                cx.notify();
            },
        ));
        if can_discard {
            actions = actions.child(Self::editor_button(
                "editor-close-prompt-discard",
                tr(lang, "lab.close_prompt.discard"),
                true,
                AMBER,
                cx,
                |this, window, cx| {
                    this.pending_close_prompt = None;
                    this.close_allow = true;
                    this.runtime
                        .update(cx, |rt, cx| rt.finalize_editor_last_window_close(cx));
                    window.remove_window();
                    cx.notify();
                },
            ));
        }
        let title_label = title.clone();
        let card = div()
            .id("editor-close-prompt-card")
            .role(gpui::Role::Dialog)
            .aria_label(title_label)
            .max_w(scaled_rem(520.0))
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
                    .child(title),
            )
            .child(div().text_xs().text_color(rgb(TEXT)).child(detail))
            .child(actions);
        div()
            .id("editor-close-prompt-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(0x03070DE6))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.pending_close_prompt = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("editor-close-prompt-shield")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseUpEvent, _window, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(card),
            )
            .into_any_element()
    }
}

fn event_selection_range(
    selection: &Option<(usize, usize)>,
    old_cursor: usize,
    new_cursor: usize,
) -> Option<(usize, usize)> {
    if old_cursor == new_cursor {
        return None;
    }
    let anchor = selection.map(|(start, _end)| start).unwrap_or(old_cursor);
    Some((anchor.min(new_cursor), anchor.max(new_cursor)))
}

impl Render for GenomeEditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let runtime = self.runtime.clone();
        runtime.update(cx, |rt, cx| {
            rt.sync_lab_editor(cx);
            rt.apply_lab_pending_focus(window, cx);
        });
        let metrics = runtime.read_with(cx, |rt, _| rt.ui.metrics());
        window.set_rem_size(px(metrics.rem_size_px()));
        let should_schedule = runtime.read_with(cx, |rt, _| rt.should_schedule_frame());
        if should_schedule && !self.frame_scheduled {
            self.frame_scheduled = true;
            cx.on_next_frame(window, |this, _window, cx| {
                this.frame_scheduled = false;
                let runtime = this.runtime.clone();
                runtime.update(cx, |rt, cx| rt.on_animation_frame(cx));
                cx.notify();
            });
        }

        let lang = runtime.read_with(cx, |rt, _| rt.ui.language);
        let main_open =
            runtime.read_with(cx, |rt, _| rt.main_window_open && rt.main_window.is_some());
        let error_banner = runtime.read_with(cx, |rt, _| rt.genome_editor_error.clone());
        let window_title = runtime.read_with(cx, |rt, _| rt.genome_lab_window_title());
        if window_title != self.last_window_title {
            self.last_window_title = window_title.clone();
            window.set_window_title(&window_title);
        }
        let shared_view = runtime.read_with(cx, |rt, _| {
            let active = rt.genome_lab.active_tab();
            (
                active.id,
                active.document.cursor(),
                active.selection,
                active.scroll_offset,
            )
        });
        if self.view_state.document_tab_id != Some(shared_view.0) {
            self.view_state.document_tab_id = Some(shared_view.0);
            self.view_state.cursor = shared_view.1;
            self.view_state.selection = shared_view.2;
            self.view_state.scroll_offset = shared_view.3;
            self.view_state.tab = runtime.read_with(cx, |rt, _| rt.ui.genome_editor_tab);
        }
        let view_state = self.view_state.clone();
        let focus_handle = self.focus_handle.clone();
        let modal_active = runtime.read_with(cx, |rt, _| {
            rt.lab_guard.is_some() || rt.genome_lab.apply_state().open
        });
        let (main_open_now, documents_bar, body, apply_overlay, guard_overlay, view_state_now) =
            runtime.update(cx, |rt, cx| {
                let _a11y_scope =
                    a11y_ui::enter_a11y_render(Rc::clone(&rt.a11y_focus), modal_active);
                rt.lab_focus = Some(focus_handle.clone());
                rt.store_detached_view_state(&view_state);
                rt.genome_lab.set_cursor(view_state.cursor);
                let documents_bar = rt.genome_lab_documents_bar(cx).into_any_element();
                let body = match view_state.tab {
                    GenomeLabTab::Editor => rt.genome_lab_editor_tab(cx).into_any_element(),
                    GenomeLabTab::Explorer => rt.genome_lab_explorer_tab(cx).into_any_element(),
                    GenomeLabTab::Compare => rt.genome_lab_compare_tab(cx).into_any_element(),
                    GenomeLabTab::Sandbox => rt.genome_lab_sandbox_tab(cx).into_any_element(),
                    GenomeLabTab::Apply => rt.genome_lab_apply_tab(cx).into_any_element(),
                };
                let guard_overlay = if rt.lab_guard.is_some() {
                    Some(rt.genome_lab_guard_overlay(cx))
                } else {
                    None
                };
                let apply_overlay = if rt.lab_guard.is_none() && rt.genome_lab.apply_state().open {
                    Some(rt.genome_lab_apply_overlay(cx))
                } else {
                    None
                };
                let state = rt.detached.genome_editor.view_state.clone();
                (
                    rt.main_window_open && rt.main_window.is_some(),
                    documents_bar,
                    body,
                    apply_overlay,
                    guard_overlay,
                    state,
                )
            });
        let _ = main_open;
        let _ = main_open_now;
        if view_state_now.document_tab_id.is_some()
            && view_state_now.document_tab_id == self.view_state.document_tab_id
        {
            if view_state_now.cursor != self.view_state.cursor {
                self.view_state.cursor = view_state_now.cursor;
            }
            if view_state_now.tab != self.view_state.tab {
                self.view_state.tab = view_state_now.tab;
            }
            if view_state_now.selection != self.view_state.selection {
                self.view_state.selection = view_state_now.selection;
            }
            if view_state_now.scroll_offset != self.view_state.scroll_offset {
                self.view_state.scroll_offset = view_state_now.scroll_offset;
            }
        }

        let tabs = GenomeLabTab::ALL
            .into_iter()
            .map(|tab| {
                let active = self.view_state.tab == tab;
                let label = format!(
                    "{} {}",
                    if active { "▸" } else { "·" },
                    tr(lang, tab.label_key())
                );
                let id = match tab {
                    GenomeLabTab::Editor => "lab-tab-editor",
                    GenomeLabTab::Explorer => "lab-tab-explorer",
                    GenomeLabTab::Compare => "lab-tab-compare",
                    GenomeLabTab::Sandbox => "lab-tab-sandbox",
                    GenomeLabTab::Apply => "lab-tab-apply",
                };
                Self::editor_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    this.select_tab(tab, cx);
                })
            })
            .collect::<Vec<_>>();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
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
                            .child(tr(lang, "lab.title")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lab.window.subtitle")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children(tabs)
                    .child(Self::editor_button(
                        "lab-window-reattach-editor",
                        tr(lang, "lab.window.reattach"),
                        false,
                        AMBER,
                        cx,
                        |this, window, cx| this.on_reattach(window, cx),
                    ))
                    .child(Self::editor_button(
                        "lab-window-close-editor",
                        tr(lang, "lab.window.close"),
                        false,
                        AMBER,
                        cx,
                        |this, window, cx| this.on_close_request(window, cx),
                    )),
            );

        let mut root = div()
            .id("genome-editor-window-root")
            .track_focus(&self.focus_handle)
            .key_context("VitageneLab")
            .on_key_down(cx.listener(Self::on_key_down))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(header);

        if !main_open {
            root = root.child(
                div()
                    .id("genome-editor-main-closed-banner")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(AMBER))
                    .bg(rgb(PANEL))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "lab.window.main_closed")),
                    )
                    .child(Self::editor_button(
                        "lab-window-reopen-main",
                        tr(lang, "lab.window.reopen_main"),
                        true,
                        CYAN,
                        cx,
                        |this, _window, cx| this.on_reopen_main(cx),
                    )),
            );
        }
        if let Some(error) = error_banner {
            root = root.child(
                div()
                    .id("genome-editor-error-banner")
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .border_b_1()
                    .border_color(rgb(AMBER))
                    .child(format!("⚠ {}: {error}", tr(lang, "lab.window.open_failed"))),
            );
        }

        root = root.child(div().px_3().pt_2().child(documents_bar));
        root = root.child(
            div()
                .id("genome-editor-scroll")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .on_scroll(cx.listener(Self::on_scroll_wheel))
                .p_4()
                .child(body),
        );
        if let Some(overlay) = apply_overlay {
            root = root.child(overlay);
        }
        if let Some(prompt) = self.pending_close_prompt {
            root = root.child(self.close_prompt_overlay(prompt, cx));
        }
        if let Some(guard) = guard_overlay {
            root = root.child(guard);
        }
        root
    }
}

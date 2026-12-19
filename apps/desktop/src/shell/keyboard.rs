#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Keyboard handlers (root focus only; skips text inputs by focus guard)
    // ----------------------------------------------------------------------

    pub(crate) fn on_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        // Never intercept keys when focus is not the lab root (e.g. the editor
        // viewport focused inside Genome Lab). Only the command palette global
        // shortcut stays reachable from a focused editor text field.
        if !self.focus_handle.is_focused(window) {
            if self.lab_editor_focused(window, cx)
                && modifiers.control
                && !modifiers.alt
                && !modifiers.platform
                && modifiers.shift
                && lower == "p"
            {
                self.toggle_command_palette(cx);
                cx.stop_propagation();
            }
            return;
        }
        // Global UI shortcuts (explicitly whitelisted; other Ctrl shortcuts
        // remain ignored by the root handler, see desktop_tests).
        if modifiers.control && !modifiers.alt && !modifiers.platform {
            if modifiers.shift && lower == "p" {
                self.toggle_command_palette(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "f" {
                self.open_go_to_cell_prompt(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "m" {
                self.toggle_minimap(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "o" {
                self.toggle_follow_selection(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "w" {
                self.open_world_wizard(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "l" {
                self.ui.toggle_language();
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "g" {
                self.open_genome_lab(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "e" {
                self.open_detached_genome_editor(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "k" {
                self.open_checkpoints(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "i" {
                self.open_interventions(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "t" {
                self.open_timeline(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "b" {
                self.open_world_browser(cx);
                cx.stop_propagation();
                return;
            }
            if modifiers.shift && lower == "a" {
                self.open_ai_activity(cx);
                cx.stop_propagation();
                return;
            }
            if self.genome_lab_surface_active() {
                if lower == "tab" {
                    self.genome_lab_cycle_tab(!modifiers.shift, cx);
                    cx.stop_propagation();
                    return;
                }
                if modifiers.shift && lower == "s" {
                    self.genome_lab_save_as_action(cx);
                    cx.stop_propagation();
                    return;
                }
                if !modifiers.shift && lower == "s" {
                    self.genome_lab_file_save_action(cx);
                    cx.stop_propagation();
                    return;
                }
                if !modifiers.shift && lower == "o" {
                    self.genome_lab_open_prompt(cx);
                    cx.stop_propagation();
                    return;
                }
                if !modifiers.shift && lower == "n" {
                    self.genome_lab_new_empty_tab(cx);
                    cx.stop_propagation();
                    return;
                }
                if !modifiers.shift && lower == "w" {
                    self.genome_lab_request_close_active_tab(cx);
                    cx.stop_propagation();
                    return;
                }
            }
            if !modifiers.shift && lower == "s" && self.ui.overlay == Overlay::Checkpoints {
                self.checkpoints_save_action(cx);
                cx.stop_propagation();
                return;
            }
            if !modifiers.shift && (key == "," || lower == "comma") {
                self.open_settings(cx);
                cx.stop_propagation();
                return;
            }
            return;
        }
        if modifiers.alt || modifiers.platform {
            return;
        }
        if key == "f1" {
            self.toggle_help(cx);
            cx.stop_propagation();
            return;
        }
        if self.ui.overlay != Overlay::None {
            match self.ui.overlay {
                Overlay::CommandPalette => {
                    if self.ui.palette.mode == command_palette::PaletteMode::GoToCell {
                        match key {
                            "escape" => {
                                self.ui.palette.cancel_go_to_cell();
                                self.close_overlay(cx);
                            }
                            "enter" => {
                                self.submit_go_to_cell(cx);
                            }
                            "backspace" => {
                                self.ui.palette.backspace();
                                cx.notify();
                            }
                            "space" => {
                                if !event.is_held {
                                    self.ui.palette.push_char(' ');
                                    cx.notify();
                                }
                            }
                            _ => {
                                let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                                if text.chars().count() == 1
                                    && !event.is_held
                                    && let Some(ch) = text.chars().next()
                                {
                                    self.ui.palette.push_char(ch);
                                    cx.notify();
                                }
                            }
                        }
                    } else {
                        match key {
                            "escape" => self.close_overlay(cx),
                            "up" => {
                                let count = self.filtered_palette_entries().len();
                                self.ui.palette.clamp_selection(count);
                                self.ui.palette.move_selection(-1, count);
                                cx.notify();
                            }
                            "down" => {
                                let count = self.filtered_palette_entries().len();
                                self.ui.palette.clamp_selection(count);
                                self.ui.palette.move_selection(1, count);
                                cx.notify();
                            }
                            "enter" => self.invoke_palette_selected(cx),
                            "backspace" => {
                                self.ui.palette.backspace();
                                cx.notify();
                            }
                            "space" => {
                                if !event.is_held {
                                    self.ui.palette.push_char(' ');
                                    cx.notify();
                                }
                            }
                            _ => {
                                let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                                if text.chars().count() == 1
                                    && !event.is_held
                                    && let Some(ch) = text.chars().next()
                                {
                                    self.ui.palette.push_char(ch);
                                    cx.notify();
                                }
                            }
                        }
                    }
                }
                Overlay::Settings => {
                    if key == "escape" {
                        self.close_overlay(cx);
                    }
                }
                Overlay::WorldWizard => {
                    if key == "escape" {
                        self.ui.wizard.active_config_field = None;
                        self.close_overlay(cx);
                    } else if self.ui.wizard.step == WizardStep::WorldConfig {
                        let edit_key = event.keystroke.key_char.as_deref().unwrap_or(key);
                        if self.ui.wizard.edit_active_field(edit_key) {
                            cx.notify();
                        }
                    }
                }
                Overlay::GenomeLab => {
                    self.genome_lab_handle_key(event, cx);
                }
                Overlay::Checkpoints => {
                    self.checkpoints_handle_key(event, cx);
                }
                Overlay::Interventions => {
                    self.interventions_handle_key(event, cx);
                }
                Overlay::Timeline => {
                    self.timeline_handle_key(event, cx);
                }
                Overlay::WorldBrowser => {
                    self.world_browser_handle_key(event, cx);
                }
                Overlay::AiActivity => {
                    self.ai_activity_handle_key(event, cx);
                }
                Overlay::Help => match key {
                    "escape" => self.close_overlay(cx),
                    "up" => {
                        self.ui.help.select_prev();
                        cx.notify();
                    }
                    "down" => {
                        self.ui.help.select_next();
                        cx.notify();
                    }
                    "home" => {
                        self.ui.help.select_first();
                        cx.notify();
                    }
                    "end" => {
                        self.ui.help.select_last();
                        cx.notify();
                    }
                    "g" => self.help_jump_to_genome_viewer(cx),
                    _ => {}
                },
                Overlay::None => {}
            }
            cx.stop_propagation();
            return;
        }
        if key == "tab" {
            self.cycle_focus_region(!modifiers.shift, cx);
            cx.stop_propagation();
            return;
        }
        if self.ui.focus.focused() == FocusRegion::Inspector {
            match key {
                "up" => {
                    self.move_inspector_section_focus(false, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.move_inspector_section_focus(true, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    let visible = self.visible_inspector_sections();
                    let target = if visible.contains(&self.ui.inspector_section_focus) {
                        Some(self.ui.inspector_section_focus)
                    } else {
                        visible.first().copied()
                    };
                    if let Some(section) = target {
                        self.toggle_inspector_section(section, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_inspector_by(step, cx);
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_inspector_by(-step, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.ui.focus.focused() == FocusRegion::Timeline {
            match key {
                "up" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_timeline_by(step, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    let step = self.metrics().resize_step_logical();
                    self.resize_timeline_by(-step, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        match key {
            "space" => {
                if event.is_held {
                    return;
                }
                self.space_down = true;
                self.space_toggle_armed = true;
                self.space_dragging = false;
                cx.stop_propagation();
            }
            "f" => {
                self.focus_selection(cx);
                cx.stop_propagation();
            }
            "m" => {
                if !event.is_held {
                    self.toggle_minimap(cx);
                }
                cx.stop_propagation();
            }
            "home" => {
                self.fit_world_to_bounds(cx);
                cx.stop_propagation();
            }
            "0" => {
                self.reset_zoom(cx);
                cx.stop_propagation();
            }
            "escape" => {
                if self.ui.follow_selection || self.navigation.follow_target.is_some() {
                    let now = Instant::now();
                    self.stop_follow_keep_selection(
                        Some("navigation.notice.follow_stopped_kept_selection"),
                        now,
                    );
                    cx.notify();
                } else {
                    self.clear_selection_inner(cx);
                }
                cx.stop_propagation();
            }
            "up" | "down" | "left" | "right" => {
                let step = ARROW_PAN_STEP_PX * if modifiers.shift { 1.8 } else { 1.0 };
                let (dx, dy) = match key {
                    "left" => (step, 0.0),
                    "right" => (-step, 0.0),
                    "up" => (0.0, step),
                    "down" => (0.0, -step),
                    _ => (0.0, 0.0),
                };
                self.pan_view_pixels(dx, dy, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(crate) fn on_root_key_up(
        &mut self,
        event: &KeyUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "space" {
            return;
        }
        let was_down = self.space_down;
        let toggle = self.space_toggle_armed && !self.space_dragging;
        self.space_down = false;
        self.space_toggle_armed = false;
        self.space_dragging = false;
        if was_down && toggle {
            // Short Space press: toggle Play/Pause. Space+drag consumes it.
            self.toggle_play_inner(cx);
        }
        cx.stop_propagation();
    }
}

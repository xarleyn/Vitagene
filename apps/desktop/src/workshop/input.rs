//! Text entry for compact numeric fields. Only UI input uses decimal units.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Name,
    Value(ConfigField),
}

impl Field {
    fn scale(self) -> f64 {
        match self {
            Self::Value(
                ConfigField::Light
                | ConfigField::Nutrients
                | ConfigField::Temperature
                | ConfigField::Toxins,
            ) => 65_536.0,
            Self::Value(ConfigField::MutationRate) => 10_000.0,
            _ => 1.0,
        }
    }

    pub fn display(self, editor: &Workshop) -> String {
        if let Some(edit) = editor.edit.as_ref().filter(|e| e.field == self) {
            return edit.buffer.clone();
        }
        if let Self::Value(field) = self {
            if let Some(recipe) = &editor.recipe {
                let raw = recipe.draft.clone().field_mut(field).clone();
                if self.scale() > 1.0
                    && let Ok(v) = raw.parse::<i32>()
                {
                    return (f64::from(v) / self.scale()).to_string();
                }
                return raw;
            }
            return String::new();
        }
        editor.name.clone()
    }

    fn set(self, editor: &mut Workshop, text: &str) {
        match self {
            Self::Name => {
                editor.name = text.to_owned();
                editor.dirty = true;
                editor.confirm = None;
                editor.status = None;
            }
            Self::Value(field) => {
                if let Some(recipe) = &mut editor.recipe {
                    let scale = self.scale();
                    let raw = if scale == 1.0 {
                        text.to_owned()
                    } else {
                        text.replace(',', ".")
                            .parse::<f64>()
                            .ok()
                            .map(|n| (n * scale).round())
                            .filter(|n| {
                                n.is_finite() && *n >= i32::MIN as f64 && *n <= i32::MAX as f64
                            })
                            .map(|n| (n as i32).to_string())
                            .unwrap_or_default()
                    };
                    *recipe.draft.field_mut(field) = raw;
                }
                editor.changed();
            }
        }
    }
}

pub(super) struct Edit {
    pub field: Field,
    pub buffer: String,
    original: String,
    pub cursor: usize,
    pub select: bool,
    dirty: bool,
}

impl Edit {
    pub fn begin(editor: &mut Workshop, field: Field) {
        let buffer = field.display(editor);
        editor.edit = Some(Self {
            field,
            cursor: buffer.len(),
            select: !buffer.is_empty(),
            dirty: editor.dirty,
            original: buffer.clone(),
            buffer,
        });
        editor.confirm = None;
    }
    fn type_in(&mut self, text: &str) {
        let mut next = if self.select {
            String::new()
        } else {
            self.buffer.clone()
        };
        let cursor = if self.select { 0 } else { self.cursor };
        if text.is_empty() || text.chars().any(|c| c.is_control()) {
            return;
        }
        if text.len() > 256 {
            return;
        }
        next.insert_str(cursor, text);
        if self.field == Field::Name {
            if next.chars().count() > crate::scenario_shelf::MAX_NAME_CHARS {
                return;
            }
        } else if next.len() > 24
            || !next.bytes().enumerate().all(|(i, c)| {
                c.is_ascii_digit()
                    || (i == 0 && c == b'-' && self.field == Field::Value(ConfigField::Temperature))
                    || (self.field.scale() > 1.0 && matches!(c, b'.' | b','))
            })
            || next.matches(['.', ',']).count() > 1
        {
            return;
        }
        self.buffer = next;
        self.cursor = cursor + text.len();
        self.select = false;
    }

    fn key(&mut self, key: &str, text: Option<&str>) {
        let left = self.buffer[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let right = self.cursor
            + self.buffer[self.cursor..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(0);
        match key {
            "backspace" | "delete" if self.select => {
                self.buffer.clear();
                self.cursor = 0;
            }
            "backspace" => {
                self.buffer.drain(left..self.cursor);
                self.cursor = left;
            }
            "delete" => {
                self.buffer.drain(self.cursor..right);
            }
            "home" => self.cursor = 0,
            "end" => self.cursor = self.buffer.len(),
            "left" => self.cursor = if self.select { 0 } else { left },
            "right" => {
                self.cursor = if self.select {
                    self.buffer.len()
                } else {
                    right
                }
            }
            _ => {
                if let Some(text) = text {
                    self.type_in(text);
                }
                return;
            }
        }
        self.select = false;
    }
}

impl DesktopRuntime {
    pub(crate) fn workshop_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.ui.overlay != Overlay::WorldWizard || !self.workshop.visible {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let m = event.keystroke.modifiers;
        if key == "tab" {
            self.workshop.edit = None;
            return false;
        }
        if self.studio_blocked() {
            return key == "escape";
        }
        if self.workshop.page != Tab::Library && m.control && key.eq_ignore_ascii_case("s") {
            self.studio_check(Action::Save, cx);
            return true;
        }
        if key == "escape" {
            if let Some(edit) = self.workshop.edit.take() {
                if edit.original != edit.buffer {
                    edit.field.set(&mut self.workshop, &edit.original);
                    self.workshop.dirty = edit.dirty;
                }
            } else if self.workshop.confirm.take().is_none() {
                self.workshop.visible = false;
                self.close_overlay(cx);
            }
            cx.notify();
            return true;
        }
        let Some(mut edit) = self.workshop.edit.take() else {
            return false;
        };
        if key == "enter" {
            self.workshop.focus_dialog = true;
            cx.notify();
            return true;
        }
        let old = edit.buffer.clone();
        if m.control || m.platform {
            match key.to_ascii_lowercase().as_str() {
                "a" => edit.select = true,
                "v" => {
                    if let Some(value) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        edit.type_in(value.trim());
                    }
                }
                "c" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(old.clone())),
                _ => {}
            }
        } else if !m.alt {
            let text = event.keystroke.key_char.as_deref().or_else(|| {
                if key == "space" {
                    Some(" ")
                } else if key.chars().count() == 1 {
                    Some(key)
                } else {
                    None
                }
            });
            edit.key(key, text);
        }
        if old != edit.buffer {
            edit.field.set(&mut self.workshop, &edit.buffer);
        }
        self.workshop.edit = Some(edit);
        cx.notify();
        true
    }
}

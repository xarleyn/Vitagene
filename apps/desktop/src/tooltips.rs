//! Tooltip registry for buttons, palette rows and ISA opcode rows.
//!
//! Tooltips are localized through the same catalog as the UI, include a
//! non-colour cue/text and expose a pure hover/focus visibility model so
//! headless tests can verify keyboard-focus tooltips without a window.

use crate::command_palette::{PaletteEntry, PaletteGroup};
use crate::help::{opcode_detail, opcode_row_tooltip};
use crate::i18n::{Language, tr};

/// How a tooltip is triggered. Every tooltip is visible on hover; focus is
/// an explicit keyboard-accessible trigger as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooltipSpec {
    pub hover: bool,
    pub focus: bool,
    pub glyph: &'static str,
}

pub const TOOLTIP_SPEC: TooltipSpec = TooltipSpec {
    hover: true,
    focus: true,
    glyph: "?",
};

impl TooltipSpec {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn visible(self, hovered: bool, focused: bool) -> bool {
        (self.hover && hovered) || (self.focus && focused)
    }
}

/// Text for a named persistent button. Unknown ids return an empty string so
/// the button can fall back to its own localized label.
pub fn button_tooltip(lang: Language, id: &str) -> String {
    let key = match id {
        "open-help" => "tooltip.btn.help",
        "viewport-controls" => "tooltip.btn.controls",
        "toggle-onboarding" | "open-guide" => "tooltip.btn.guide",
        "open-command-palette" => "tooltip.btn.palette",
        "open-settings" => "tooltip.btn.settings",
        "open-world-wizard" => "tooltip.btn.new_world",
        "play-toggle" => "tooltip.btn.play_pause",
        "step-one" => "tooltip.btn.step",
        "onboarding-prev" => "tooltip.btn.onboarding_prev",
        "onboarding-next" => "tooltip.btn.onboarding_next",
        "onboarding-show-me" => "tooltip.btn.onboarding_show_me",
        "onboarding-dismiss" => "tooltip.btn.onboarding_dismiss",
        "help-open-genome-viewer" => "tooltip.btn.help_genome_viewer",
        "help-close" | "palette-close" => "tooltip.btn.close",
        _ => return String::new(),
    };
    format!("{} {}", TOOLTIP_SPEC.glyph, tr(lang, key))
}

/// Tooltip for one command palette row: label, localized detail and the
/// availability/reference reason when present.
pub fn palette_entry_tooltip(lang: Language, entry: &PaletteEntry) -> String {
    let mut text = entry.label.clone();
    if !entry.detail.trim().is_empty() && entry.detail.trim() != entry.label.trim() {
        text.push_str(" · ");
        text.push_str(&entry.detail);
    }
    if entry.group == PaletteGroup::Reference {
        let suffix = if let Some(reason) = entry.availability.reason_key() {
            tr(lang, reason)
        } else {
            tr(lang, "palette.reason.reference_only")
        };
        text.push_str(" · ");
        text.push_str(&suffix);
    } else if let Some(reason) = entry.availability.reason_key() {
        text.push_str(" · ");
        text.push_str(&tr(lang, reason));
    }
    format!("{} {}", TOOLTIP_SPEC.glyph, text)
}

/// Tooltip text for one ISA opcode row in Help/palette.
pub fn opcode_tooltip(lang: Language, index: usize) -> String {
    format!("{} {}", TOOLTIP_SPEC.glyph, opcode_row_tooltip(lang, index))
}

/// Detail line shown below the focused ISA row (keyboard focus tooltip).
pub fn focused_opcode_detail(lang: Language, index: usize) -> String {
    match crate::help::isa_descriptors().get(index) {
        Some(descriptor) => {
            let mut text = String::new();
            text.push_str(descriptor.mnemonic);
            text.push_str(" · ");
            text.push_str(&opcode_detail(lang, descriptor));
            text
        }
        None => tr(lang, "help.isa.tooltip_empty"),
    }
}

/// Localized tooltip for a focused palette reference entry, including
/// operands/description when the entry is an `isa.*` row.
#[cfg_attr(not(test), allow(dead_code))]
pub fn palette_reference_detail(lang: Language, entry: &PaletteEntry) -> String {
    if entry.group == PaletteGroup::Reference
        && let Some(mnemonic) = entry.id.strip_prefix("isa.")
    {
        return crate::help::palette_opcode_detail(lang, &mnemonic.to_ascii_uppercase());
    }
    entry.detail.clone()
}

#[cfg(test)]
#[path = "../tests/unit/tooltips_tests.rs"]
mod tooltips_tests;

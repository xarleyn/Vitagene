use super::*;

use crate::command_palette::{PaletteAvailability, PaletteContext, build_palette_entries};
use crate::ui_session::PanelLayout;
use vitagene_protocol::sim::SimState;

#[test]
fn tooltips_are_localized_non_color_and_trigger_on_hover_or_focus() {
    const {
        assert!(TOOLTIP_SPEC.hover && TOOLTIP_SPEC.focus);
        assert!(!TOOLTIP_SPEC.glyph.is_empty());
    }
    assert!(TOOLTIP_SPEC.visible(true, false));
    assert!(TOOLTIP_SPEC.visible(false, true));
    assert!(TOOLTIP_SPEC.visible(true, true));
    assert!(!TOOLTIP_SPEC.visible(false, false));

    for id in [
        "open-help",
        "viewport-controls",
        "toggle-onboarding",
        "open-command-palette",
        "open-settings",
        "open-world-wizard",
        "play-toggle",
        "step-one",
        "onboarding-prev",
        "onboarding-next",
        "onboarding-show-me",
        "onboarding-dismiss",
        "help-open-genome-viewer",
        "help-close",
    ] {
        let en = button_tooltip(Language::En, id);
        let ru = button_tooltip(Language::Ru, id);
        assert!(!en.is_empty(), "{id}");
        assert!(!ru.is_empty(), "{id}");
        assert!(en.starts_with(TOOLTIP_SPEC.glyph));
        assert!(ru.starts_with(TOOLTIP_SPEC.glyph));
        assert!(!en.contains("⟦missing:"), "{id}");
        assert!(!ru.contains("⟦missing:"), "{id}");
        assert!(!ru.contains("⟦EN fallback:"), "{id}");
        assert_ne!(en, ru, "tooltip {id} must be localized");
    }
    assert_eq!(button_tooltip(Language::En, "unknown-id"), "");

    let ctx = PaletteContext::new(SimState::Paused, true, false, true, false);
    let layout = PanelLayout::default();
    let entries = build_palette_entries(ctx, &layout, Language::Ru);
    let palette_row = entries
        .iter()
        .find(|entry| entry.id == "action.play_pause")
        .expect("palette entry");
    let tooltip = palette_entry_tooltip(Language::Ru, palette_row);
    assert!(tooltip.starts_with(TOOLTIP_SPEC.glyph));
    assert!(tooltip.contains(&palette_row.label));
    assert!(!tooltip.contains("⟦missing:"));

    let isa_entry = entries
        .iter()
        .find(|entry| entry.id == "isa.add")
        .expect("ISA ADD entry");
    assert_eq!(isa_entry.group, PaletteGroup::Reference);
    assert!(matches!(
        isa_entry.availability,
        PaletteAvailability::Reference("palette.reason.reference_only")
    ));
    // palette isa.* exposes operands and localized description.
    assert!(isa_entry.detail.contains("ADD Rd, Ra, Rb"));
    assert!(
        isa_entry
            .detail
            .contains(&tr(Language::Ru, "help.isa.desc.add"))
    );
    let detail = palette_reference_detail(Language::Ru, isa_entry);
    assert!(detail.contains("ADD Rd, Ra, Rb"));
    let isa_tooltip = palette_entry_tooltip(Language::Ru, isa_entry);
    assert!(isa_tooltip.starts_with(TOOLTIP_SPEC.glyph));
    assert!(isa_tooltip.contains("ISA v1 · ADD"));

    for index in [0usize, 44usize] {
        let tooltip = opcode_tooltip(Language::Ru, index);
        assert!(tooltip.starts_with(TOOLTIP_SPEC.glyph));
        assert!(!tooltip.contains("⟦missing:"));
        let detail = focused_opcode_detail(Language::Ru, index);
        assert!(!detail.contains("⟦missing:"));
        assert!(!focused_opcode_detail(Language::En, index).is_empty());
    }
    assert!(!focused_opcode_detail(Language::En, 999).contains("⟦missing:"));
}

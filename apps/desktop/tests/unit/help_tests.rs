use super::*;

use vitagene_genome::OPCODE_DESCRIPTORS;

use crate::i18n::{Language, tr, tr_fmt};

#[test]
fn help_isa_table_matches_opcode_descriptors_and_localizes_prose() {
    assert_eq!(isa_descriptors().len(), 45);
    assert_eq!(isa_descriptors().len(), OPCODE_DESCRIPTORS.len());
    for (index, (row, descriptor)) in isa_descriptors()
        .iter()
        .zip(OPCODE_DESCRIPTORS.iter())
        .enumerate()
    {
        assert_eq!(row.mnemonic, descriptor.mnemonic);
        assert_eq!(row.operands, descriptor.operands);
        assert_eq!(row.encoding, descriptor.encoding);
        assert_eq!(row.flags, descriptor.flags);
        assert_eq!(row.memory, descriptor.memory);
        assert_eq!(row.control_flow, descriptor.control_flow);
        assert!(row.mnemonic.is_ascii());
        for language in Language::ALL {
            let description = opcode_description(language, row);
            assert!(!description.contains("⟦missing:"));
            assert!(!description.contains("⟦EN fallback:"));
            let detail = opcode_detail(language, row);
            assert!(detail.contains(row.operands));
            assert!(detail.contains(row.encoding));
            let tooltip = opcode_row_tooltip(language, index);
            assert!(tooltip.contains(row.mnemonic));
        }
        assert_eq!(opcode_index_by_mnemonic(row.mnemonic), Some(index));
    }
    // Mnemonics stay untranslated; prose differs between EN and RU.
    assert!(tr(Language::En, "help.isa.desc.add").contains("Saturating"));
    assert_ne!(
        opcode_description(Language::En, &OPCODE_DESCRIPTORS[0]),
        opcode_description(Language::Ru, &OPCODE_DESCRIPTORS[0])
    );
    assert_eq!(tr(Language::En, "help.isa.col.mnemonic"), "MNEMONIC");
    assert_ne!(
        tr(Language::En, "help.isa.col.mnemonic"),
        tr(Language::Ru, "help.isa.col.mnemonic")
    );
    let count = tr_fmt(Language::En, "help.isa.count", &["45"]);
    assert!(count.contains("45"));
}

#[test]
fn help_state_keyboard_navigation_and_semantics_are_localized() {
    let mut state = HelpState::default();
    assert_eq!(state.focused_index(), None);
    assert_eq!(state.select_next(), 0);
    assert_eq!(state.focused_index(), Some(0));
    assert_eq!(state.select_next(), 1);
    assert_eq!(state.select_prev(), 0);
    assert_eq!(state.select_last(), 44);
    assert_eq!(state.select_next(), 44);
    assert_eq!(state.select_first(), 0);
    assert!(!state.select(45));
    assert!(state.select(44));
    assert_eq!(state.focused_index(), Some(44));
    state.clear();
    assert_eq!(state.focused_index(), None);

    assert_eq!(HELP_SHORTCUTS.len(), 17);
    assert!(
        HELP_SHORTCUTS
            .iter()
            .any(|shortcut| shortcut.keys == "Ctrl+Shift+H"
                && shortcut.description_key == "help.shortcut.leaderboard")
    );
    assert!(
        HELP_SHORTCUTS.iter().any(|shortcut| shortcut.keys == "F3"
            && shortcut.description_key == "help.shortcut.dev_mode")
    );
    assert_eq!(HELP_SEMANTIC_ROWS.len(), 3);
    for shortcut in HELP_SHORTCUTS {
        for language in Language::ALL {
            let text = tr(language, shortcut.description_key);
            assert!(!text.contains("⟦missing:"));
            assert!(!text.contains("⟦EN fallback:"));
        }
    }
    for (id, _glyph, body_key) in HELP_SEMANTIC_ROWS {
        for language in Language::ALL {
            assert!(!tr(language, semantic_title_key(id)).contains("⟦missing:"));
            assert!(!tr(language, body_key).contains("⟦missing:"));
        }
    }
    for language in Language::ALL {
        assert!(!help_keyboard_hint(language).contains("⟦missing:"));
        for key in [
            "help.title",
            "help.subtitle",
            "help.section.shortcuts",
            "help.section.units",
            "help.section.semantics",
            "help.section.isa",
            "help.section.about",
            "help.about.gpui",
            "help.shortcut.dev_mode",
            "help.open_genome_viewer",
            "help.units.q16_16",
            "help.units.u",
            "help.units.e",
            "help.units.raw",
            "help.units.hz",
        ] {
            let value = tr(language, key);
            assert!(!value.contains("⟦missing:"), "{key}");
            assert!(!value.contains("⟦EN fallback:"), "{key}");
        }
    }
    assert_ne!(
        help_keyboard_hint(Language::En),
        help_keyboard_hint(Language::Ru)
    );
    // ISA enum labels localize while code identifiers stay stable.
    assert_eq!(
        tr(Language::En, flag_effect_key(FlagEffect::Reads)),
        "reads"
    );
    assert_eq!(
        tr(Language::Ru, flag_effect_key(FlagEffect::Reads)),
        "читает"
    );
    assert_ne!(
        tr(Language::En, category_key(OpcodeCategory::Arithmetic)),
        tr(Language::Ru, category_key(OpcodeCategory::Arithmetic))
    );
    assert_eq!(
        memory_access_key(MemoryAccessKind::Immediate),
        "help.isa.memory.immediate"
    );
    assert_eq!(
        control_flow_key(ControlFlowKind::HaltGene),
        "help.isa.control.halt_gene"
    );
}

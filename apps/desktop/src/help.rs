//! Help / ISA v1 reference data and UI-local focus state.
//!
//! The ISA table is generated directly from `vitagene-genome`'s
//! `OPCODE_DESCRIPTORS` (45 opcodes) so the desktop can never drift from the
//! canonical descriptor table. Mnemonics, operands, encoding and stable IDs
//! stay untranslated; human descriptions and enum labels are catalog keys.

use vitagene_genome::{
    ControlFlowKind, FlagEffect, InstructionDescriptor, MemoryAccessKind, OPCODE_DESCRIPTORS,
    OpcodeCategory,
};

use crate::i18n::{Language, tr};

/// UI-local help overlay state (selected ISA row for keyboard navigation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelpState {
    pub focused_opcode: Option<usize>,
}

impl HelpState {
    pub fn select(&mut self, index: usize) -> bool {
        if index >= OPCODE_DESCRIPTORS.len() {
            return false;
        }
        self.focused_opcode = Some(index);
        true
    }

    pub fn clear(&mut self) {
        self.focused_opcode = None;
    }

    pub fn select_next(&mut self) -> usize {
        let next = match self.focused_opcode {
            Some(index) if index + 1 < OPCODE_DESCRIPTORS.len() => index + 1,
            Some(_) => OPCODE_DESCRIPTORS.len() - 1,
            None => 0,
        };
        self.focused_opcode = Some(next);
        next
    }

    pub fn select_prev(&mut self) -> usize {
        let prev = match self.focused_opcode {
            Some(index) if index > 0 => index - 1,
            Some(_) => 0,
            None => 0,
        };
        self.focused_opcode = Some(prev);
        prev
    }

    pub fn select_first(&mut self) -> usize {
        self.focused_opcode = Some(0);
        0
    }

    pub fn select_last(&mut self) -> usize {
        let last = OPCODE_DESCRIPTORS.len() - 1;
        self.focused_opcode = Some(last);
        last
    }

    pub fn focused_index(&self) -> Option<usize> {
        self.focused_opcode
            .filter(|index| *index < OPCODE_DESCRIPTORS.len())
    }
}

/// All ISA v1 descriptors (45 rows) used by the Help table.
pub fn isa_descriptors() -> &'static [InstructionDescriptor] {
    &OPCODE_DESCRIPTORS
}

pub fn opcode_index_by_mnemonic(mnemonic: &str) -> Option<usize> {
    OPCODE_DESCRIPTORS
        .iter()
        .position(|descriptor| descriptor.mnemonic.eq_ignore_ascii_case(mnemonic))
}

pub fn opcode_description_key(mnemonic: &str) -> String {
    format!("help.isa.desc.{}", mnemonic.to_ascii_lowercase())
}

pub fn opcode_description(lang: Language, descriptor: &InstructionDescriptor) -> String {
    tr(lang, &opcode_description_key(descriptor.mnemonic))
}

pub const fn category_key(category: OpcodeCategory) -> &'static str {
    match category {
        OpcodeCategory::Arithmetic => "help.isa.category.arithmetic",
        OpcodeCategory::Logic => "help.isa.category.logic",
        OpcodeCategory::Control => "help.isa.category.control",
        OpcodeCategory::Memory => "help.isa.category.memory",
        OpcodeCategory::Perception => "help.isa.category.perception",
        OpcodeCategory::Movement => "help.isa.category.movement",
        OpcodeCategory::Metabolism => "help.isa.category.metabolism",
        OpcodeCategory::Signal => "help.isa.category.signal",
        OpcodeCategory::Cooperation => "help.isa.category.cooperation",
        OpcodeCategory::Reproduction => "help.isa.category.reproduction",
        OpcodeCategory::Regulation => "help.isa.category.regulation",
        OpcodeCategory::Defense => "help.isa.category.defense",
        OpcodeCategory::Attack => "help.isa.category.attack",
        OpcodeCategory::Genetics => "help.isa.category.genetics",
    }
}

pub const fn flag_effect_key(flags: FlagEffect) -> &'static str {
    match flags {
        FlagEffect::None => "help.isa.flag.none",
        FlagEffect::Reads => "help.isa.flag.reads",
        FlagEffect::Writes => "help.isa.flag.writes",
    }
}

pub const fn memory_access_key(memory: MemoryAccessKind) -> &'static str {
    match memory {
        MemoryAccessKind::None => "help.isa.memory.none",
        MemoryAccessKind::InternalRead => "help.isa.memory.internal_read",
        MemoryAccessKind::InternalWrite => "help.isa.memory.internal_write",
        MemoryAccessKind::ConstantPoolRead => "help.isa.memory.constant_pool_read",
        MemoryAccessKind::Immediate => "help.isa.memory.immediate",
        MemoryAccessKind::LoadModes => "help.isa.memory.load_modes",
        MemoryAccessKind::SenseInput => "help.isa.memory.sense_input",
    }
}

pub const fn control_flow_key(flow: ControlFlowKind) -> &'static str {
    match flow {
        ControlFlowKind::None => "help.isa.control.none",
        ControlFlowKind::Jump => "help.isa.control.jump",
        ControlFlowKind::ConditionalJump => "help.isa.control.conditional_jump",
        ControlFlowKind::SkipNext => "help.isa.control.skip_next",
        ControlFlowKind::HaltGene => "help.isa.control.halt_gene",
    }
}

/// Localized one-line detail for one descriptor (used in palette and Help).
pub fn opcode_detail(lang: Language, descriptor: &InstructionDescriptor) -> String {
    format!(
        "{} · {} · {} · {} · {} · {}",
        descriptor.operands,
        descriptor.encoding,
        tr(lang, flag_effect_key(descriptor.flags)),
        tr(lang, memory_access_key(descriptor.memory)),
        tr(lang, control_flow_key(descriptor.control_flow)),
        opcode_description(lang, descriptor),
    )
}

/// Palette `isa.<mnemonic>` detail: operands + encoding + localized effect.
pub fn palette_opcode_detail(lang: Language, mnemonic: &str) -> String {
    match opcode_index_by_mnemonic(mnemonic) {
        Some(index) => {
            let descriptor = &OPCODE_DESCRIPTORS[index];
            format!(
                "{} · {} · {}",
                descriptor.operands,
                descriptor.encoding,
                opcode_description(lang, descriptor)
            )
        }
        None => tr(lang, "palette.reference_detail"),
    }
}

/// Hover/focus tooltip text for one Help opcode row.
pub fn opcode_row_tooltip(lang: Language, index: usize) -> String {
    match OPCODE_DESCRIPTORS.get(index) {
        Some(descriptor) => format!(
            "ISA v1 · {} · {} · {} · {}",
            descriptor.mnemonic,
            descriptor.operands,
            opcode_description(lang, descriptor),
            tr(lang, category_key(descriptor.category)),
        ),
        None => tr(lang, "help.isa.tooltip_empty"),
    }
}

/// One keyboard/mouse shortcut row in Help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpShortcut {
    pub keys: &'static str,
    pub description_key: &'static str,
}

pub const HELP_SHORTCUTS: &[HelpShortcut] = &[
    HelpShortcut {
        keys: "Space",
        description_key: "help.shortcut.play_pause",
    },
    HelpShortcut {
        keys: "F1",
        description_key: "help.shortcut.help",
    },
    HelpShortcut {
        keys: "F3",
        description_key: "help.shortcut.dev_mode",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+P",
        description_key: "help.shortcut.palette",
    },
    HelpShortcut {
        keys: "Ctrl+,",
        description_key: "help.shortcut.settings",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+L",
        description_key: "help.shortcut.language",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+G",
        description_key: "help.shortcut.genome_lab",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+K",
        description_key: "help.shortcut.checkpoints",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+T",
        description_key: "help.shortcut.timeline",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+B",
        description_key: "help.shortcut.world_browser",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+I",
        description_key: "help.shortcut.interventions",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+F",
        description_key: "help.shortcut.goto_cell",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+H",
        description_key: "help.shortcut.leaderboard",
    },
    HelpShortcut {
        keys: "M / Ctrl+Shift+M",
        description_key: "help.shortcut.minimap",
    },
    HelpShortcut {
        keys: "Ctrl+Shift+O",
        description_key: "help.shortcut.follow",
    },
    HelpShortcut {
        keys: "Home / 0 / F / Esc",
        description_key: "help.shortcut.viewport",
    },
    HelpShortcut {
        keys: "Tab / arrows",
        description_key: "help.shortcut.focus",
    },
];

/// Shortcut/mouse rows are part of the Help reference and tested for parity.
pub const HELP_SEMANTIC_ROWS: &[(&str, &str, &str)] = &[
    ("unavailable", "◇", "help.semantics.unavailable.body"),
    ("intervention", "✎", "help.semantics.intervention.body"),
    ("replay", "↺", "help.semantics.replay.body"),
];

/// Resolves a semantic row's localized body/title.
pub fn semantic_title_key(id: &str) -> &'static str {
    match id {
        "unavailable" => "help.semantics.unavailable.title",
        "intervention" => "help.semantics.intervention.title",
        "replay" => "help.semantics.replay.title",
        _ => "help.semantics.unavailable.title",
    }
}

/// Localized Help overlay close/keyboard hint used by tests and render.
pub fn help_keyboard_hint(lang: Language) -> String {
    tr(lang, "help.keyboard_hint")
}

#[cfg(test)]
#[path = "../tests/unit/help_tests.rs"]
mod help_tests;

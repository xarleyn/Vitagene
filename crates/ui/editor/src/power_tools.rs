//! Command descriptors for navigation/power tools and small UI helpers.
//!
//! The descriptors are data-only (no desktop or window access) so the command
//! palette and keybinding layer can be wired in `apps/desktop` in a follow-up
//! step without touching this crate's existing APIs.

use vitagene_genome_editor::SourceSpan;
use vitagene_genome_editor::navigation::brackets::{
    BracketMatch, bracket_highlight_spans, matching_bracket,
};

use crate::theme::EditorLanguage;

/// Category of a power-tools command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandKind {
    /// Find/replace commands.
    Find,
    /// Go-to-line, outline and bracket navigation.
    Navigation,
    /// Line/selection editing commands.
    Edit,
    /// Folding and panel view commands.
    View,
}

impl CommandKind {
    /// Stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            CommandKind::Find => "find",
            CommandKind::Navigation => "navigation",
            CommandKind::Edit => "edit",
            CommandKind::View => "view",
        }
    }
}

/// Data-only descriptor for one command palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CommandDescriptor {
    /// Stable command identifier for dispatch/keybindings.
    pub id: &'static str,
    /// Stable localization key for host resource tables.
    pub title_key: &'static str,
    /// English title string.
    pub title_en: &'static str,
    /// Russian title string.
    pub title_ru: &'static str,
    /// Human-readable shortcut label (for command palette hints).
    pub shortcut: &'static str,
    /// Command category.
    pub kind: CommandKind,
}

impl CommandDescriptor {
    /// Localized title for `language`.
    pub const fn title(&self, language: EditorLanguage) -> &'static str {
        match language {
            EditorLanguage::En => self.title_en,
            EditorLanguage::Ru => self.title_ru,
        }
    }
}

/// All power-tools command descriptors in deterministic order.
pub const POWER_TOOLS_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor {
        id: "editor.find",
        title_key: "command.editor.find",
        title_en: "Find",
        title_ru: "Найти",
        shortcut: "Ctrl+F",
        kind: CommandKind::Find,
    },
    CommandDescriptor {
        id: "editor.replace",
        title_key: "command.editor.replace",
        title_en: "Replace",
        title_ru: "Заменить",
        shortcut: "Ctrl+H",
        kind: CommandKind::Find,
    },
    CommandDescriptor {
        id: "editor.findNext",
        title_key: "command.editor.findNext",
        title_en: "Find next",
        title_ru: "Найти далее",
        shortcut: "F3",
        kind: CommandKind::Find,
    },
    CommandDescriptor {
        id: "editor.findPrevious",
        title_key: "command.editor.findPrevious",
        title_en: "Find previous",
        title_ru: "Найти назад",
        shortcut: "Shift+F3",
        kind: CommandKind::Find,
    },
    CommandDescriptor {
        id: "editor.replaceAll",
        title_key: "command.editor.replaceAll",
        title_en: "Replace all",
        title_ru: "Заменить всё",
        shortcut: "Ctrl+Alt+Enter",
        kind: CommandKind::Find,
    },
    CommandDescriptor {
        id: "editor.gotoLine",
        title_key: "command.editor.gotoLine",
        title_en: "Go to line",
        title_ru: "Перейти к строке",
        shortcut: "Ctrl+G",
        kind: CommandKind::Navigation,
    },
    CommandDescriptor {
        id: "editor.outline",
        title_key: "command.editor.outline",
        title_en: "Toggle outline",
        title_ru: "Показать структуру",
        shortcut: "Ctrl+Shift+O",
        kind: CommandKind::View,
    },
    CommandDescriptor {
        id: "editor.toggleFold",
        title_key: "command.editor.toggleFold",
        title_en: "Toggle fold",
        title_ru: "Свернуть/развернуть",
        shortcut: "Ctrl+Shift+[",
        kind: CommandKind::View,
    },
    CommandDescriptor {
        id: "editor.foldAll",
        title_key: "command.editor.foldAll",
        title_en: "Fold all",
        title_ru: "Свернуть всё",
        shortcut: "Ctrl+K Ctrl+0",
        kind: CommandKind::View,
    },
    CommandDescriptor {
        id: "editor.unfoldAll",
        title_key: "command.editor.unfoldAll",
        title_en: "Unfold all",
        title_ru: "Развернуть всё",
        shortcut: "Ctrl+K Ctrl+J",
        kind: CommandKind::View,
    },
    CommandDescriptor {
        id: "editor.duplicateLine",
        title_key: "command.editor.duplicateLine",
        title_en: "Duplicate line",
        title_ru: "Дублировать строку",
        shortcut: "Shift+Alt+Down",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.duplicateSelection",
        title_key: "command.editor.duplicateSelection",
        title_en: "Duplicate selection",
        title_ru: "Дублировать выделение",
        shortcut: "Ctrl+Shift+D",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.moveLineUp",
        title_key: "command.editor.moveLineUp",
        title_en: "Move line up",
        title_ru: "Переместить строку вверх",
        shortcut: "Alt+Up",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.moveLineDown",
        title_key: "command.editor.moveLineDown",
        title_en: "Move line down",
        title_ru: "Переместить строку вниз",
        shortcut: "Alt+Down",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.deleteLine",
        title_key: "command.editor.deleteLine",
        title_en: "Delete line",
        title_ru: "Удалить строку",
        shortcut: "Ctrl+Shift+K",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.toggleLineComment",
        title_key: "command.editor.toggleLineComment",
        title_en: "Toggle line comment",
        title_ru: "Комментировать/раскомментировать",
        shortcut: "Ctrl+/",
        kind: CommandKind::Edit,
    },
    CommandDescriptor {
        id: "editor.matchBracket",
        title_key: "command.editor.matchBracket",
        title_en: "Match bracket",
        title_ru: "Перейти к парной скобке",
        shortcut: "Ctrl+Shift+\\",
        kind: CommandKind::Navigation,
    },
    CommandDescriptor {
        id: "editor.completion",
        title_key: "command.editor.completion",
        title_en: "Show completions",
        title_ru: "Показать автодополнение",
        shortcut: "Ctrl+Space",
        kind: CommandKind::Navigation,
    },
    CommandDescriptor {
        id: "editor.gotoDefinition",
        title_key: "command.editor.gotoDefinition",
        title_en: "Go to definition",
        title_ru: "Перейти к определению",
        shortcut: "F12",
        kind: CommandKind::Navigation,
    },
    CommandDescriptor {
        id: "editor.findReferences",
        title_key: "command.editor.findReferences",
        title_en: "Find references",
        title_ru: "Найти ссылки",
        shortcut: "Shift+F12",
        kind: CommandKind::Navigation,
    },
];

/// All power-tools command descriptors.
pub const fn power_tools_commands() -> &'static [CommandDescriptor] {
    POWER_TOOLS_COMMANDS
}

/// Look up a command descriptor by stable id.
pub fn command_by_id(id: &str) -> Option<&'static CommandDescriptor> {
    POWER_TOOLS_COMMANDS.iter().find(|command| command.id == id)
}

/// Commands of a specific kind in deterministic order.
pub fn commands_of_kind(kind: CommandKind) -> Vec<&'static CommandDescriptor> {
    POWER_TOOLS_COMMANDS
        .iter()
        .filter(|command| command.kind == kind)
        .collect()
}

/// Bracket pair at `offset` (or `offset - 1`) for UI highlighting.
pub fn bracket_match_for_offset(source: &str, offset: usize) -> Option<BracketMatch> {
    matching_bracket(source, offset)
}

/// Highlight spans for the bracket match at `offset` (empty when unmatched).
pub fn bracket_highlight_for_offset(source: &str, offset: usize) -> Vec<SourceSpan> {
    bracket_highlight_spans(source, offset)
}

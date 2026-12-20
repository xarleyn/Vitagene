//! Host-facing action and command metadata for desktop integration (VIT-142).
//!
//! The crate never depends on `apps/desktop`; these typed values are the
//! complete contract a desktop shell needs to open the overlay from the
//! command palette/hotkey and to route candidate actions.

use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};

use crate::localization::{LeaderboardLanguage, LeaderboardTextKey, text};

/// Stable command identifier for the desktop command palette.
pub const LEADERBOARD_COMMAND_ID: &str = "leaderboard.open";

/// Primary keyboard shortcut advertised for the overlay.
///
/// `Ctrl+Shift+H` ("Hall of Fame") is bound globally by the desktop shell;
/// `Ctrl+Shift+L` remains the language toggle.
pub const LEADERBOARD_SHORTCUT: &str = "ctrl-shift-h";

/// Read-only leaderboard keyboard shortcut metadata.
pub const fn shortcut() -> &'static str {
    LEADERBOARD_SHORTCUT
}

/// Command/palette metadata for opening the Leaderboard overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaderboardCommand {
    /// Stable palette command id.
    pub id: &'static str,
    /// Canonical shortcut string (`ctrl-shift-h`).
    pub shortcut: &'static str,
    /// Stable action id (`open-leaderboard`).
    pub action_id: &'static str,
    /// English palette title.
    pub title_en: &'static str,
    /// Russian palette title.
    pub title_ru: &'static str,
    /// English palette description.
    pub description_en: &'static str,
    /// Russian palette description.
    pub description_ru: &'static str,
    /// Search keywords indexed by the command palette.
    pub keywords: &'static [&'static str],
}

impl LeaderboardCommand {
    /// Localized palette title.
    pub const fn title(self, language: LeaderboardLanguage) -> &'static str {
        match language {
            LeaderboardLanguage::En => self.title_en,
            LeaderboardLanguage::Ru => self.title_ru,
        }
    }

    /// Localized palette description.
    pub const fn description(self, language: LeaderboardLanguage) -> &'static str {
        match language {
            LeaderboardLanguage::En => self.description_en,
            LeaderboardLanguage::Ru => self.description_ru,
        }
    }
}

/// Open-command metadata with EN/RU titles and palette keywords.
pub const LEADERBOARD_OPEN_COMMAND: LeaderboardCommand = LeaderboardCommand {
    id: LEADERBOARD_COMMAND_ID,
    shortcut: LEADERBOARD_SHORTCUT,
    action_id: "open-leaderboard",
    title_en: text(LeaderboardLanguage::En, LeaderboardTextKey::CommandTitle),
    title_ru: text(LeaderboardLanguage::Ru, LeaderboardTextKey::CommandTitle),
    description_en: text(
        LeaderboardLanguage::En,
        LeaderboardTextKey::CommandDescription,
    ),
    description_ru: text(
        LeaderboardLanguage::Ru,
        LeaderboardTextKey::CommandDescription,
    ),
    keywords: &[
        "leaderboard",
        "rating",
        "hall of fame",
        "rank",
        "рейтинг",
        "лидерборд",
        "зал славы",
        "ранг",
    ],
};

/// Command metadata accessor for palette integration.
pub const fn command() -> LeaderboardCommand {
    LEADERBOARD_OPEN_COMMAND
}

/// Check platform-agnostic key/modifier facts against the open shortcut.
///
/// Desktop key handlers can call this without depending on GPUI types, e.g.
/// `matches_shortcut("h", modifiers.control, modifiers.shift, modifiers.alt, modifiers.platform)`.
pub fn matches_shortcut(key: &str, control: bool, shift: bool, alt: bool, platform: bool) -> bool {
    key.eq_ignore_ascii_case("h") && control && shift && !alt && !platform
}

/// Typed actions emitted outward by the panel for host routing.
///
/// The leaderboard is strictly read-only: these actions never mutate the
/// simulation world, RNG or `state_hash`; the desktop decides how to open
/// Genome Lab, navigate Timeline/Lineage or follow a live cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaderboardAction {
    /// Open the selected candidate's genome in Genome Lab.
    OpenGenomeLab {
        /// Snapshot that supplied the representative.
        snapshot: SnapshotRefV1,
        /// Content-addressed genome reference.
        genome: GenomeRefV1,
        /// Representative cell id (useful for selection context).
        cell_id: u64,
        /// Representative lineage id.
        lineage_id: u64,
    },
    /// Navigate the host timeline to the selected candidate's cell/lineage.
    ShowOnTimeline {
        /// Snapshot that supplied the representative.
        snapshot: SnapshotRefV1,
        /// Representative cell id.
        cell_id: u64,
        /// Representative lineage id.
        lineage_id: u64,
        /// Content-addressed genome reference.
        genome: GenomeRefV1,
    },
    /// Navigate the host lineage explorer to the selected candidate.
    ShowInLineage {
        /// Snapshot that supplied the representative.
        snapshot: SnapshotRefV1,
        /// Representative cell id.
        cell_id: u64,
        /// Representative lineage id.
        lineage_id: u64,
        /// Content-addressed genome reference.
        genome: GenomeRefV1,
    },
    /// Ask the host to follow a living representative cell.
    FollowCell {
        /// Snapshot that supplied the representative.
        snapshot: SnapshotRefV1,
        /// Refers to the representative cell; only emitted when censored/alive.
        cell_id: u64,
        /// Representative lineage id.
        lineage_id: u64,
    },
    /// Close the leaderboard overlay (Escape / close button).
    Close,
}

impl LeaderboardAction {
    /// Origin of a navigation request. Closing the panel is context-free.
    pub fn snapshot(&self) -> Option<&SnapshotRefV1> {
        match self {
            Self::OpenGenomeLab { snapshot, .. }
            | Self::ShowOnTimeline { snapshot, .. }
            | Self::ShowInLineage { snapshot, .. }
            | Self::FollowCell { snapshot, .. } => Some(snapshot),
            Self::Close => None,
        }
    }
}

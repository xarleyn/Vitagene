#[allow(unused_imports)]
use super::*;

/// Page size for `GetLineage` (protocol max 4096; matches Timeline).
pub const WB_LINEAGE_PAGE_LIMIT: u32 = 256;

/// Page size for `GetOrganism` component cells.
pub const WB_ORGANISM_PAGE_LIMIT: u32 = 256;

/// Page size for `GetBranches` (protocol max 1024 branches).
pub const WB_BRANCH_PAGE_LIMIT: u32 = 1024;

/// Page size for v1 `GetCheckpoints`.
pub const WB_CHECKPOINT_PAGE_LIMIT: u32 = 256;

/// `GetAnalytics` max samples (protocol 1..=1024).
pub const WB_ANALYTICS_MAX_SAMPLES: u32 = 1024;

pub(super) fn tf(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

pub(super) fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

pub(super) fn digest_short(hex: &str) -> String {
    format!("{}…", short_hex(hex, 12))
}

pub(super) fn checkpoint_short(id: CheckpointId) -> String {
    digest_short(&id.to_hex())
}

pub(super) fn branch_short(id: BranchId) -> String {
    format!("{}…", short_hex(&id.to_hex(), 12))
}

pub(super) fn unavailable(lang: Language) -> String {
    tr(lang, "wb.value.unavailable")
}

/// Tabs inside the World Browser overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WorldBrowserTab {
    #[default]
    Catalog,
    Lineage,
    Species,
    Transfer,
}

impl WorldBrowserTab {
    pub const ALL: [WorldBrowserTab; 4] = [
        WorldBrowserTab::Catalog,
        WorldBrowserTab::Lineage,
        WorldBrowserTab::Species,
        WorldBrowserTab::Transfer,
    ];

    pub const fn index(self) -> usize {
        match self {
            WorldBrowserTab::Catalog => 0,
            WorldBrowserTab::Lineage => 1,
            WorldBrowserTab::Species => 2,
            WorldBrowserTab::Transfer => 3,
        }
    }

    #[allow(dead_code)]
    pub const fn id(self) -> &'static str {
        match self {
            WorldBrowserTab::Catalog => "catalog",
            WorldBrowserTab::Lineage => "lineage",
            WorldBrowserTab::Species => "species",
            WorldBrowserTab::Transfer => "transfer",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            WorldBrowserTab::Catalog => "wb.tab.catalog",
            WorldBrowserTab::Lineage => "wb.tab.lineage",
            WorldBrowserTab::Species => "wb.tab.species",
            WorldBrowserTab::Transfer => "wb.tab.transfer",
        }
    }

    #[allow(dead_code)]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub const fn next(self) -> Self {
        let index = self.index();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        let index = self.index();
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Keyboard focus inside the World Browser overlay (visible focus ring).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorldBrowserFocus {
    Tabs,
    Branches,
    Checkpoints,
    Diagnostics,
    LineageDag,
    LineageDetails,
    Species,
    ImportPath,
    ImportPolicy,
    ExportPath,
}

impl WorldBrowserFocus {
    pub const ALL: [WorldBrowserFocus; 10] = [
        WorldBrowserFocus::Tabs,
        WorldBrowserFocus::Branches,
        WorldBrowserFocus::Checkpoints,
        WorldBrowserFocus::Diagnostics,
        WorldBrowserFocus::LineageDag,
        WorldBrowserFocus::LineageDetails,
        WorldBrowserFocus::Species,
        WorldBrowserFocus::ImportPath,
        WorldBrowserFocus::ImportPolicy,
        WorldBrowserFocus::ExportPath,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            WorldBrowserFocus::Tabs => "wb.focus.tabs",
            WorldBrowserFocus::Branches => "wb.focus.branches",
            WorldBrowserFocus::Checkpoints => "wb.focus.checkpoints",
            WorldBrowserFocus::Diagnostics => "wb.focus.diagnostics",
            WorldBrowserFocus::LineageDag => "wb.focus.lineage_dag",
            WorldBrowserFocus::LineageDetails => "wb.focus.lineage_details",
            WorldBrowserFocus::Species => "wb.focus.species",
            WorldBrowserFocus::ImportPath => "wb.focus.import_path",
            WorldBrowserFocus::ImportPolicy => "wb.focus.import_policy",
            WorldBrowserFocus::ExportPath => "wb.focus.export_path",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Loading/lifecycle state of one World Browser slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WbLoadState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Unavailable,
    Error,
}

impl WbLoadState {
    pub const fn label_key(self) -> &'static str {
        match self {
            WbLoadState::Idle => "wb.state.idle",
            WbLoadState::Loading => "wb.state.loading",
            WbLoadState::Loaded => "wb.state.loaded",
            WbLoadState::Empty => "wb.state.empty",
            WbLoadState::Unavailable => "wb.state.unavailable",
            WbLoadState::Error => "wb.state.error",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            WbLoadState::Idle => "·",
            WbLoadState::Loading => "…",
            WbLoadState::Loaded => "●",
            WbLoadState::Empty => "○",
            WbLoadState::Unavailable => "◇",
            WbLoadState::Error => "⚠",
        }
    }
}

pub(super) fn error_state(error: &V2BridgeError) -> WbLoadState {
    match error {
        V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            ..
        }) => WbLoadState::Unavailable,
        _ => WbLoadState::Error,
    }
}

pub(super) fn unexpected_query(detail: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: detail.to_owned(),
    })
}

/// Localized, non-color status line for a typed World Browser query error.
pub fn format_wb_error(lang: Language, operation_key: &str, error: &V2BridgeError) -> String {
    let class_key = if error_state(error) == WbLoadState::Unavailable {
        "wb.error.class.unavailable"
    } else if error.retryable() {
        "wb.error.class.retryable"
    } else {
        "wb.error.class.terminal"
    };
    format!(
        "⚠ {}: {} · {} · {} · {}",
        tr(lang, "wb.error"),
        tr(lang, operation_key),
        error.code_name(),
        tr(lang, class_key),
        sanitize_display(error.detail())
    )
}

/// Which correlated query a pending request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WbQueryKind {
    Branches,
    Lineage,
    LineageMore,
    Organism,
    Analytics,
    CatalogSnapshot,
    VerifyQuick,
    VerifyFull,
    VgsImportPreview,
    VgsExportPreview,
    CheckpointList,
    CheckpointListMore,
    CheckpointDetail,
}

impl WbQueryKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            WbQueryKind::Branches => "wb.source.get_branches",
            WbQueryKind::Lineage | WbQueryKind::LineageMore => "wb.source.get_lineage",
            WbQueryKind::Organism => "wb.source.get_organism",
            WbQueryKind::Analytics => "wb.source.get_analytics",
            WbQueryKind::CatalogSnapshot => "wb.source.catalog",
            WbQueryKind::VerifyQuick | WbQueryKind::VerifyFull => "wb.source.verify",
            WbQueryKind::VgsImportPreview => "wb.source.vgs_import_preview",
            WbQueryKind::VgsExportPreview => "wb.source.vgs_export_preview",
            WbQueryKind::CheckpointList | WbQueryKind::CheckpointListMore => {
                "wb.source.get_checkpoints"
            }
            WbQueryKind::CheckpointDetail => "wb.source.get_checkpoint",
        }
    }
}

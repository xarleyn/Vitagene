//! Shared Vitagene GPUI UI kit: design tokens and reusable presentation
//! components.
//!
//! This crate is a presentation-only leaf: it depends on `gpui` and must not
//! depend on the simulation core, `vitagene-protocol`, `vitagene-render`,
//! `SimBridge`, desktop i18n or the desktop AccessKit state machine. See
//! `docs/adr/0027-shared-gpui-ui-kit.md`.
//!
//! Call [`init`] once at application startup before rendering components that
//! read the active theme:
//!
//! ```ignore
//! vitagene_ui_kit::init(cx);
//! ```
#![forbid(unsafe_code)]

pub mod layout;
pub mod primitives;
pub mod theme;
pub mod traits;
pub mod widgets;

pub use theme::{
    ActiveTheme, Colors, FOCUS_RING_OFFSET_PX, FOCUS_RING_WIDTH_PX, FocusRing, MIN_HIT_AREA_PX,
    Radii, Spacing, StatusTone, Theme, Typography, system_mono_family, token_hsla,
};
pub use traits::{ControlSize, Disableable, Selectable, Sizable};

pub use layout::ModalWindow;
pub use primitives::{
    Badge, Button, ButtonVariant, Glyph, Icon, IconButton, InspectorSection, KeyValueLayout,
    KeyValueRow, ProgressBar, SegmentedControl, Status, StatusDot, Tabs, Tooltip, TruncatedText,
    attach_tooltip,
};
pub use widgets::{
    CellTextStyle, ColumnAlignment, ColumnDef, DataTable, DataTableCell, DataTableRow,
    FilterDropdown, Popover, RowTone, SortDirection, SortState,
};

/// Register the shared design tokens in GPUI global state.
///
/// Idempotent: calls `cx.set_global(Theme::dark())`.
pub fn init(cx: &mut gpui::App) {
    cx.set_global(Theme::dark());
}

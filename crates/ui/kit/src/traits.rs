//! Small builder traits shared by UI-kit components.

pub use crate::theme::ActiveTheme;

/// Control size shared by buttons and compact controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlSize {
    /// Compact control (minimum 24 px hit area).
    Sm,
    /// Default control.
    #[default]
    Md,
}

/// Builder support for disabled state.
pub trait Disableable: Sized {
    /// Set whether the control is disabled.
    fn disabled(self, disabled: bool) -> Self;
}

/// Builder support for selected/active state.
pub trait Selectable: Sized {
    /// Set whether the control is visually selected/active.
    fn selected(self, selected: bool) -> Self;
}

/// Builder support for control size.
pub trait Sizable: Sized {
    /// Set the control size.
    fn size(self, size: ControlSize) -> Self;
}

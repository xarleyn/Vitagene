//! Stateless `RenderOnce` primitives (`docs/adr/0027-shared-gpui-ui-kit.md`).

pub mod button;
pub mod glyph;
pub mod status;
pub mod tabs;
pub mod tooltip;

pub use button::{Button, ButtonVariant, IconButton};
pub use glyph::{Glyph, Icon};
pub use status::{Badge, Status, StatusDot};
pub use tabs::{SegmentedControl, Tabs};
pub use tooltip::{Tooltip, attach_tooltip};

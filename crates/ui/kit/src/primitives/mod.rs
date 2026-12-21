//! Stateless `RenderOnce` primitives (`docs/adr/0027-shared-gpui-ui-kit.md`).

pub mod button;
pub mod glyph;
pub mod inspector_section;
pub mod key_value_row;
pub mod progress_bar;
pub mod status;
pub mod tabs;
pub mod tooltip;
pub mod truncated_text;

pub use button::{Button, ButtonVariant, IconButton};
pub use glyph::{Glyph, Icon};
pub use inspector_section::InspectorSection;
pub use key_value_row::{KeyValueLayout, KeyValueRow};
pub use progress_bar::ProgressBar;
pub use status::{Badge, Status, StatusDot};
pub use tabs::{SegmentedControl, Tabs};
pub use tooltip::{Tooltip, attach_tooltip};
pub use truncated_text::TruncatedText;

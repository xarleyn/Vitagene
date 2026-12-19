//! Text buffer, selection and edit history layer (VIT-125).
//!
//! Offsets are UTF-8 byte offsets into the buffer text.

pub mod history;
pub mod selection;
pub mod text;

pub use history::{EditHistory, TextChange};
pub use selection::Selection;
pub use text::TextBuffer;

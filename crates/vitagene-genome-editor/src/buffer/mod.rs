//! Text buffer, selection and edit history layer (VIT-125).
//!
//! Offsets are UTF-8 byte offsets into the normalized buffer text. Newlines
//! are stored canonically as LF (`\n`); CRLF and CR inputs are normalized on
//! construction and on insertion/paste/undo.

mod grapheme;
pub mod history;
pub mod selection;
pub mod text;

pub use history::{
    DEFAULT_MAX_HISTORY_BYTES, DEFAULT_MAX_TRANSACTIONS, EditHistory, EditTransaction, TextChange,
    TransactionKind,
};
pub use selection::{Selection, SelectionDirection, SelectionSet};
pub use text::{
    Composition, DEFAULT_INDENT_WIDTH, DEFAULT_PAGE_LINES, EditError, INITIAL_REVISION,
    ImeComposition, TextBuffer, TextPosition, normalize_newlines,
};

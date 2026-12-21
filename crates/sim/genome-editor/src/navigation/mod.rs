//! Navigation and power tools over the editor core (VIT-131).
//!
//! Headless and deterministic: literal find/replace, go-to-line, outline
//! symbols, folding ranges/state, bracket matching, line operations, comment
//! toggling and data-level auto-closing pairs. No filesystem, network, GPUI,
//! `unsafe`, floating point, RNG or world/simulation access.

pub mod brackets;
pub mod find;
pub mod folding;
pub mod goto;
pub mod outline;
pub mod power_tools;

pub use brackets::{
    BracketMatch, CLOSE_BRACKET, OPEN_BRACKET, bracket_at_offset, bracket_highlight_spans,
    bracket_pairs, matching_bracket, unmatched_brackets,
};
pub use find::{
    DEFAULT_MAX_MATCHES, FindMatch, FindOptions, ReplaceResult, find_matches,
    find_matches_in_range, match_at_offset, nearest_match, next_match, previous_match, replace_all,
    replace_current, replace_in_match, replace_match_span, selection_for_match,
};
pub use folding::{FoldId, FoldKind, FoldRange, FoldVisibleLine, FoldingModel};
pub use goto::{
    GoToError, GoToTarget, ResolvedGoTo, apply_goto_line, goto_line, goto_line_in_document,
    parse_goto_input, resolve_goto_target, try_parse_goto_input,
};
pub use outline::{
    OutlineFilter, OutlineModel, OutlineRow, OutlineSymbol, OutlineSymbolKind, OutlineTarget,
};
pub use power_tools::{
    ALTERNATE_COMMENT_PREFIX, AUTO_PAIRS, AutoPair, AutoPairResult, LINE_COMMENT_MARKER,
    LINE_COMMENT_PREFIX, auto_pair_for_close, auto_pair_for_open, delete_current_line,
    duplicate_line, duplicate_selection, handle_auto_backspace, handle_auto_pair,
    is_auto_pair_close, is_auto_pair_open, is_offset_in_comment, move_lines_down, move_lines_up,
    move_selection_down, move_selection_up, toggle_line_comment,
};

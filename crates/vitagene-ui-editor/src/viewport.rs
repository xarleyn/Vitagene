//! Virtualized GPUI viewport for the genome editor.
//!
//! Rendering uses a `canvas` element: only the visible line range is expanded,
//! shaped through the window text system and painted. The rest of the
//! document is never shaped or laid out. Mouse/keyboard handling lives on the
//! wrapper `div`, hit-testing uses real GPUI shaped metrics and editor-core
//! byte/UTF-16 mapping.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, Font, FontWeight, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent,
    SharedString, Subscription, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    canvas, div, fill, point, px, size, underline_y_offset,
};
use vitagene_genome_editor::language::completion::{
    CompletionContext, CompletionProvider, CompletionTrigger, SelectionMove, TabStop,
};
use vitagene_genome_editor::language::hover::{HoverInfo, HoverProvider, SignatureHelp};
use vitagene_genome_editor::navigation::power_tools::{
    AutoPairResult, handle_auto_backspace, handle_auto_pair, is_auto_pair_close, is_auto_pair_open,
};
use vitagene_genome_editor::{DiagnosticSeverity, EditorDocument, Selection, SourceSpan};

use crate::assistant::{
    ASSISTANT_POPUP_MARGIN_PX, ASSISTANT_POPUP_WIDTH_PX, ASSISTANT_ROW_HEIGHT_PX,
    ASSISTANT_SELECTED_MARKER, AssistantNotice, CompletionPopupState, EditorAssistantStrings,
    HoverState, NavigationEntryKind, NavigationPickerKind, NavigationPickerState, SignatureState,
    completion_kind_glyph, hover_markdown_lines, symbol_kind_glyph,
};
use crate::folding::{FOLD_COLLAPSED_GLYPH, FOLD_EXPANDED_GLYPH};
use crate::highlight::StyledSpan;
use crate::measure::{EditorTextMeasurer, GpuiTextMeasurer, floor_char_boundary};
use crate::model::{
    CursorMotion, EditorStateCore, EditorViewModel, EditorViewportGeometry, compute_gutter_layout,
};
use crate::theme::{EditorLanguage, EditorTheme, TokenStyle};

/// Cursor blink half-period in milliseconds.
const CURSOR_BLINK_INTERVAL_MS: u64 = 530;
/// Text probe used to obtain fallback ascent/descent for empty lines.
const METRICS_PROBE_TEXT: &str = "Mg";
/// Alpha applied to bracket-pair highlight background (paired with underline).
const BRACKET_HIGHLIGHT_ALPHA: f32 = 0.22;
/// Estimated height of a hover tooltip row in logical pixels.
const HOVER_ROW_HEIGHT_PX: f32 = 16.0;
/// Vertical padding budget for popup layout estimates.
const POPUP_CHROME_HEIGHT_PX: f32 = 28.0;
/// Width of the hover tooltip in logical pixels.
const HOVER_TOOLTIP_WIDTH_PX: f32 = 320.0;
/// Maximum documentation lines rendered in the completion detail panel.
const COMPLETION_DOC_MAX_LINES: usize = 4;
const SIGNATURE_GRIP_PX: f32 = 10.0;
const SIGNATURE_DEFAULT_ROWS: f32 = 4.0;
const SIGNATURE_MIN_ROWS: f32 = 2.0;
const SIGNATURE_MAX_FRACTION: f32 = 0.5;

/// Place an overlay below `line_top` (or above when it would overflow the
/// viewport) and clamp it inside the viewport bounds.
fn place_popup(
    anchor_x: f32,
    line_top: f32,
    line_height: f32,
    width: f32,
    height: f32,
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    let max_x = (viewport_width - width - ASSISTANT_POPUP_MARGIN_PX).max(ASSISTANT_POPUP_MARGIN_PX);
    let x = anchor_x.clamp(ASSISTANT_POPUP_MARGIN_PX, max_x);
    let below = line_top + line_height;
    let max_y =
        (viewport_height - height - ASSISTANT_POPUP_MARGIN_PX).max(ASSISTANT_POPUP_MARGIN_PX);
    let y = if below + height <= viewport_height - ASSISTANT_POPUP_MARGIN_PX {
        below
    } else if line_top - height >= ASSISTANT_POPUP_MARGIN_PX {
        line_top - height
    } else {
        max_y
    };
    (x, y.clamp(ASSISTANT_POPUP_MARGIN_PX, max_y))
}

/// Keyboard shortcuts emitted by the viewport that belong to the host
/// application (command dispatch is owned by `apps/desktop`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditorShortcut {
    /// Open find bar (`Ctrl+F`).
    Find,
    /// Open replace bar (`Ctrl+H`).
    Replace,
    /// Find next (`F3`).
    FindNext,
    /// Find previous (`Shift+F3`).
    FindPrevious,
    /// Replace every match (`Ctrl+Alt+Enter`).
    ReplaceAll,
    /// Go to line (`Ctrl+G`).
    GoToLine,
    /// Toggle outline panel (`Ctrl+Shift+O`).
    Outline,
    /// Toggle fold at caret (`Ctrl+Shift+[`).
    ToggleFold,
    /// Fold all ranges (`Ctrl+K Ctrl+0`).
    FoldAll,
    /// Unfold all ranges (`Ctrl+K Ctrl+J`).
    UnfoldAll,
    /// Duplicate current line (`Shift+Alt+Down`).
    DuplicateLine,
    /// Duplicate selection (`Ctrl+Shift+D`).
    DuplicateSelection,
    /// Move lines up (`Alt+Up`).
    MoveLineUp,
    /// Move lines down (`Alt+Down`).
    MoveLineDown,
    /// Delete current line (`Ctrl+Shift+K`).
    DeleteLine,
    /// Toggle line comment (`Ctrl+/`).
    ToggleLineComment,
    /// Move to matching bracket (`Ctrl+Shift+\`).
    MatchBracket,
    /// Format document (`Shift+Alt+F`).
    FormatDocument,
    /// Save file (`Ctrl+S`).
    Save,
    /// Save file as (`Ctrl+Shift+S`).
    SaveAs,
    /// Open file (`Ctrl+O`).
    Open,
    /// New document tab (`Ctrl+N`).
    NewTab,
    /// Close tab (`Ctrl+W`).
    CloseTab,
    /// Next document tab (`Ctrl+Tab`).
    NextTab,
    /// Previous document tab (`Ctrl+Shift+Tab`).
    PreviousTab,
    /// Trigger completion explicitly (`Ctrl+Space`).
    Completion,
    /// Go to definition at caret (`F12`).
    GoToDefinition,
    /// Find references at caret (`Shift+F12`).
    FindReferences,
}

/// Events emitted by [`EditorViewport`] for host synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorViewportEvent {
    /// Document text changed (typing, paste, undo, IME commit, ...).
    DocumentChanged {
        /// New document revision.
        revision: u64,
    },
    /// Selection moved without changing the text.
    SelectionChanged {
        /// Fixed selection side in UTF-8 bytes.
        anchor: usize,
        /// Moving caret side in UTF-8 bytes.
        head: usize,
    },
    /// Host-owned shortcut was pressed while the viewport was focused.
    Shortcut(EditorShortcut),
    /// Folding state changed (gutter click, fold/unfold commands).
    FoldingChanged {
        /// Number of folded ranges after the change.
        folded_count: usize,
    },
}

impl EventEmitter<EditorViewportEvent> for EditorViewport {}

fn utf16_to_byte(source: &str, utf16_offset: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte, ch) in source.char_indices() {
        if utf16 >= utf16_offset {
            return byte;
        }
        utf16 += ch.len_utf16();
    }
    source.len()
}

fn byte_to_utf16(source: &str, byte_offset: usize) -> usize {
    let mut boundary = byte_offset.min(source.len());
    while boundary > 0 && !source.is_char_boundary(boundary) {
        boundary -= 1;
    }
    source[..boundary].encode_utf16().count()
}

#[derive(Clone)]
struct RenderInputs {
    core: EditorStateCore,
    cursor_visible: bool,
    focused: bool,
    read_only: bool,
}

struct TextRect {
    x: Pixels,
    width: Pixels,
}

struct PreparedLine {
    top: Pixels,
    current_line: bool,
    selection_rects: Vec<TextRect>,
    bracket_rects: Vec<TextRect>,
    marker: Option<gpui::ShapedLine>,
    marker_x: Pixels,
    fold_glyph: Option<gpui::ShapedLine>,
    fold_x: Pixels,
    number: gpui::ShapedLine,
    number_x: Pixels,
    text: Option<gpui::ShapedLine>,
    placeholder: Option<gpui::ShapedLine>,
    placeholder_x: Pixels,
    error_underlines: Vec<TextRect>,
    warning_underlines: Vec<TextRect>,
    info_underlines: Vec<TextRect>,
    underline_y: Pixels,
    cursor_x: Option<Pixels>,
}

struct PreparedFrame {
    theme: Rc<EditorTheme>,
    gutter_width: Pixels,
    text_x: Pixels,
    line_height: Pixels,
    cursor_visible: bool,
    focused: bool,
    lines: Vec<PreparedLine>,
}

fn single_run(font_family: &SharedString, len: usize, style: TokenStyle) -> TextRun {
    TextRun {
        len,
        font: Font {
            family: font_family.clone(),
            weight: style.weight,
            style: style.font_style,
            ..Default::default()
        },
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn push_text_run(
    runs: &mut Vec<TextRun>,
    font_family: &SharedString,
    len: usize,
    style: TokenStyle,
) {
    if len == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.font.family == *font_family
        && last.font.weight == style.weight
        && last.font.style == style.font_style
        && last.color == style.color
    {
        last.len += len;
        return;
    }
    runs.push(single_run(font_family, len, style));
}

fn build_text_runs(text: &str, spans: &[StyledSpan], theme: &EditorTheme) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let plain = theme.plain_style();
    let mut cursor = 0usize;
    for span in spans {
        let start = floor_char_boundary(text, span.range.start.min(text.len()));
        let end = floor_char_boundary(text, span.range.end.min(text.len()));
        if end <= cursor || end <= start {
            continue;
        }
        let start = start.max(cursor);
        if start > cursor {
            push_text_run(&mut runs, &theme.font_family, start - cursor, plain);
            cursor = start;
        }
        let style = theme.token_style(span.kind);
        push_text_run(&mut runs, &theme.font_family, end - cursor, style);
        cursor = end;
    }
    if cursor < text.len() {
        push_text_run(&mut runs, &theme.font_family, text.len() - cursor, plain);
    }
    runs
}

fn shape_single(
    text_system: &gpui::WindowTextSystem,
    text: &str,
    font_size: Pixels,
    font_family: &SharedString,
    style: TokenStyle,
) -> gpui::ShapedLine {
    let run = single_run(font_family, text.len(), style);
    text_system.shape_line(SharedString::from(text.to_owned()), font_size, &[run], None)
}

fn prepare_frame(
    bounds: Bounds<Pixels>,
    inputs: &RenderInputs,
    window: &mut Window,
) -> PreparedFrame {
    let core = &inputs.core;
    let theme = core.theme.clone();
    let line_height = theme.line_height();
    let font_size = theme.font_size();
    let width = bounds.size.width.max(Pixels::ZERO);
    let height = bounds.size.height.max(Pixels::ZERO);
    let viewport = EditorViewportGeometry {
        width,
        height,
        scroll_top: core.scroll_top,
        scale_factor: core.scale_factor,
    };
    let scroll = core.clamped_scroll_top(viewport);
    let viewport = EditorViewportGeometry {
        scroll_top: scroll,
        ..viewport
    };

    let text_system = window.text_system().clone();
    let measurer = GpuiTextMeasurer::new(&text_system, theme.font_family.clone());
    let gutter = compute_gutter_layout(&theme, core.line_count(), font_size, &measurer);
    let space_width = measurer.measure_width(" ", font_size);
    let probe = measurer.layout_line(METRICS_PROBE_TEXT, font_size);
    let fallback_ascent = probe.ascent;
    let fallback_descent = probe.descent;

    let source_len = core.source().len();
    let caret_offset = core.selection_set.primary().head().min(source_len);
    let cursor_line = core.line_of_offset(caret_offset);

    let rows = core.visible_rows();
    let visible_rows = core.visible_row_range(viewport);
    let mut lines = Vec::with_capacity(visible_rows.len());

    for row in visible_rows {
        let Some(fold_row) = rows.get(row) else {
            continue;
        };
        let line = fold_row.line;
        let top = line_height * row as f32 - scroll;
        let Some(expanded) = core.expanded_line(line) else {
            continue;
        };
        let spans = core.styled_spans_for_line(line, &expanded);
        let runs = build_text_runs(&expanded.text, &spans, &theme);
        let shaped = if expanded.text.is_empty() {
            None
        } else {
            Some(text_system.shape_line(
                SharedString::from(expanded.text.clone()),
                font_size,
                &runs,
                None,
            ))
        };

        let x_for_display = |display_offset: usize| -> Pixels {
            match &shaped {
                Some(source) => {
                    let offset = floor_char_boundary(
                        &expanded.text,
                        display_offset.min(expanded.text.len()),
                    );
                    source.x_for_index(offset)
                }
                None => Pixels::ZERO,
            }
        };

        let mut selection_rects = Vec::new();
        for selection in core.selection_spans_for_line(line, &expanded) {
            let start_x = x_for_display(selection.start);
            let end_x = x_for_display(selection.end)
                + if selection.includes_newline {
                    space_width
                } else {
                    Pixels::ZERO
                };
            let rect_width = (end_x - start_x).max(Pixels::ZERO);
            if rect_width > Pixels::ZERO {
                selection_rects.push(TextRect {
                    x: start_x,
                    width: rect_width,
                });
            }
        }

        let mut bracket_rects = Vec::new();
        for range in core.bracket_spans_for_line(line, &expanded) {
            let start_x = x_for_display(range.start);
            let end_x = x_for_display(range.end);
            let rect_width = (end_x - start_x).max(theme.min_diagnostic_width);
            bracket_rects.push(TextRect {
                x: start_x,
                width: rect_width,
            });
        }

        let mut error_underlines = Vec::new();
        let mut warning_underlines = Vec::new();
        let mut info_underlines = Vec::new();
        for diagnostic in core.diagnostic_spans_for_line(line, &expanded) {
            let start_x = x_for_display(diagnostic.start);
            let end_x = x_for_display(diagnostic.end);
            let rect_width = (end_x - start_x).max(theme.min_diagnostic_width);
            let rect = TextRect {
                x: start_x,
                width: rect_width,
            };
            match diagnostic.severity {
                DiagnosticSeverity::Error => error_underlines.push(rect),
                DiagnosticSeverity::Warning => warning_underlines.push(rect),
                DiagnosticSeverity::Info => info_underlines.push(rect),
            }
        }

        let (ascent, descent) = match &shaped {
            Some(source) => (source.ascent, source.descent),
            None => (fallback_ascent, fallback_descent),
        };
        let underline_y = underline_y_offset(line_height, ascent, descent);

        let marker = core.line_marker(line).map(|severity| {
            let glyph = theme.marker_glyph(severity);
            let style = TokenStyle {
                color: theme.diagnostic_color(severity),
                weight: FontWeight::BOLD,
                font_style: gpui::FontStyle::Normal,
            };
            shape_single(&text_system, glyph, font_size, &theme.font_family, style)
        });

        let current_line =
            line == cursor_line && (!inputs.read_only || !core.selection_set.primary().is_caret());
        let indicator = if inputs.read_only {
            current_line.then_some(true)
        } else {
            core.fold_indicator_for_line(line).map(|(folded, _)| folded)
        };
        let fold_glyph = indicator.map(|folded| {
            let glyph = if inputs.read_only {
                "▶"
            } else if folded {
                FOLD_COLLAPSED_GLYPH
            } else {
                FOLD_EXPANDED_GLYPH
            };
            let style = TokenStyle {
                color: if folded || current_line {
                    theme.gutter_current_foreground
                } else {
                    theme.gutter_foreground
                },
                weight: if folded {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                font_style: gpui::FontStyle::Normal,
            };
            shape_single(&text_system, glyph, font_size, &theme.font_family, style)
        });
        let placeholder_x = shaped.as_ref().map_or(Pixels::ZERO, |text| text.width()) + space_width;
        let placeholder = fold_row.placeholder.as_ref().map(|summary| {
            let style = TokenStyle {
                color: theme.info_color,
                weight: FontWeight::BOLD,
                font_style: gpui::FontStyle::Normal,
            };
            shape_single(&text_system, summary, font_size, &theme.font_family, style)
        });

        let gutter_style = TokenStyle {
            color: if current_line {
                theme.gutter_current_foreground
            } else {
                theme.gutter_foreground
            },
            weight: FontWeight::NORMAL,
            font_style: gpui::FontStyle::Normal,
        };
        let number_text = (line + 1).to_string();
        let number = shape_single(
            &text_system,
            &number_text,
            font_size,
            &theme.font_family,
            gutter_style,
        );
        let number_x = gutter.number_right - number.width();

        let cursor_x = if current_line {
            let bounds = core.line_bounds(line);
            let line_text = core.line_text(line).unwrap_or("");
            let display_offset = match bounds {
                Some(bounds) => expanded.display_offset_for_source(
                    line_text,
                    bounds.start,
                    caret_offset.clamp(bounds.start, bounds.content_end),
                ),
                None => 0,
            };
            Some(x_for_display(display_offset))
        } else {
            None
        };

        lines.push(PreparedLine {
            top,
            current_line,
            selection_rects,
            bracket_rects,
            marker,
            marker_x: gutter.marker_x,
            fold_glyph,
            fold_x: gutter.fold_x,
            number,
            number_x,
            text: shaped,
            placeholder,
            placeholder_x,
            error_underlines,
            warning_underlines,
            info_underlines,
            underline_y,
            cursor_x,
        });
    }

    PreparedFrame {
        theme,
        gutter_width: gutter.width,
        text_x: gutter.text_x,
        line_height,
        cursor_visible: inputs.cursor_visible,
        focused: inputs.focused,
        lines,
    }
}

fn paint_dashed_underline(
    window: &mut Window,
    x: Pixels,
    y: Pixels,
    width: Pixels,
    color: Hsla,
    theme: &EditorTheme,
) {
    let dash = theme.warning_dash_length.max(theme.stroke_width);
    let gap = theme.warning_dash_gap.max(Pixels::ZERO);
    let step = dash + gap;
    let mut offset = Pixels::ZERO;
    while offset < width {
        let segment = (width - offset).min(dash);
        window.paint_quad(fill(
            Bounds {
                origin: point(x + offset, y),
                size: size(segment, theme.stroke_width),
            },
            color,
        ));
        offset += step;
    }
}

fn paint_focus_ring(bounds: Bounds<Pixels>, theme: &EditorTheme, window: &mut Window) {
    let inset = theme.focus_ring_inset;
    let ring = theme.focus_ring_width;
    let outer = Bounds {
        origin: point(bounds.origin.x + inset, bounds.origin.y + inset),
        size: size(
            (bounds.size.width - inset * 2.0).max(Pixels::ZERO),
            (bounds.size.height - inset * 2.0).max(Pixels::ZERO),
        ),
    };
    if outer.size.width <= Pixels::ZERO || outer.size.height <= Pixels::ZERO {
        return;
    }
    let color = theme.focus_ring_color;
    window.paint_quad(fill(
        Bounds {
            origin: outer.origin,
            size: size(outer.size.width, ring),
        },
        color,
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(outer.origin.x, outer.origin.y + outer.size.height - ring),
            size: size(outer.size.width, ring),
        },
        color,
    ));
    window.paint_quad(fill(
        Bounds {
            origin: outer.origin,
            size: size(ring, outer.size.height),
        },
        color,
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(outer.origin.x + outer.size.width - ring, outer.origin.y),
            size: size(ring, outer.size.height),
        },
        color,
    ));
}

fn paint_frame(bounds: Bounds<Pixels>, frame: PreparedFrame, window: &mut Window, cx: &mut App) {
    let origin = bounds.origin;
    let theme = &frame.theme;

    window.paint_quad(fill(bounds, theme.background));
    window.paint_quad(fill(
        Bounds {
            origin,
            size: size(frame.gutter_width, bounds.size.height),
        },
        theme.gutter_background,
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(origin.x + frame.gutter_width, origin.y),
            size: size(theme.gutter_border_width, bounds.size.height),
        },
        theme.gutter_border,
    ));

    for line in &frame.lines {
        let top = origin.y + line.top;
        if line.current_line {
            window.paint_quad(fill(
                Bounds {
                    origin: point(origin.x, top),
                    size: size(bounds.size.width, frame.line_height),
                },
                theme.current_line_background,
            ));
        }
        for rect in &line.selection_rects {
            window.paint_quad(fill(
                Bounds {
                    origin: point(origin.x + frame.text_x + rect.x, top),
                    size: size(rect.width, frame.line_height),
                },
                theme.selection_background,
            ));
        }
        for rect in &line.bracket_rects {
            window.paint_quad(fill(
                Bounds {
                    origin: point(origin.x + frame.text_x + rect.x, top),
                    size: size(rect.width, frame.line_height),
                },
                theme.info_color.alpha(BRACKET_HIGHLIGHT_ALPHA),
            ));
        }

        if let Some(marker) = &line.marker {
            let _ = marker.paint(
                point(origin.x + line.marker_x, top),
                frame.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(fold_glyph) = &line.fold_glyph {
            let _ = fold_glyph.paint(
                point(origin.x + line.fold_x, top),
                frame.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        let _ = line.number.paint(
            point(origin.x + line.number_x, top),
            frame.line_height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
        if let Some(text) = &line.text {
            let _ = text.paint(
                point(origin.x + frame.text_x, top),
                frame.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        if let Some(placeholder) = &line.placeholder {
            let _ = placeholder.paint(
                point(origin.x + frame.text_x + line.placeholder_x, top),
                frame.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        let underline_y = top + line.underline_y;
        for rect in &line.bracket_rects {
            window.paint_underline(
                point(origin.x + frame.text_x + rect.x, underline_y),
                rect.width,
                &UnderlineStyle {
                    thickness: theme.stroke_width,
                    color: Some(theme.info_color),
                    wavy: false,
                },
            );
        }
        for rect in &line.error_underlines {
            window.paint_underline(
                point(origin.x + frame.text_x + rect.x, underline_y),
                rect.width,
                &UnderlineStyle {
                    thickness: theme.stroke_width,
                    color: Some(theme.error_color),
                    wavy: true,
                },
            );
        }
        for rect in &line.warning_underlines {
            paint_dashed_underline(
                window,
                origin.x + frame.text_x + rect.x,
                underline_y,
                rect.width,
                theme.warning_color,
                theme,
            );
        }
        for rect in &line.info_underlines {
            window.paint_underline(
                point(origin.x + frame.text_x + rect.x, underline_y),
                rect.width,
                &UnderlineStyle {
                    thickness: theme.stroke_width,
                    color: Some(theme.info_color),
                    wavy: false,
                },
            );
        }

        if frame.cursor_visible
            && let Some(cursor_x) = line.cursor_x
        {
            window.paint_quad(fill(
                Bounds {
                    origin: point(origin.x + frame.text_x + cursor_x, top),
                    size: size(theme.cursor_width, frame.line_height),
                },
                theme.cursor_color,
            ));
        }
    }

    if frame.focused {
        paint_focus_ring(bounds, theme, window);
    }
}

fn spawn_blink_task(window: &Window, cx: &mut Context<EditorViewport>) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(CURSOR_BLINK_INTERVAL_MS))
                .await;
            let alive = this.update(cx, |view, cx| {
                if cx.reduce_motion() {
                    if !view.blink_visible {
                        view.blink_visible = true;
                        cx.notify();
                    }
                } else {
                    view.blink_visible = !view.blink_visible;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        }
    })
}

/// Virtualized GPUI viewport for assembly text.
///
/// The widget owns an [`EditorViewModel`] and keeps only UI-local state
/// (focus handle, measured bounds, blink/drag state). It does not access the
/// world, `SimBridge`, RNG or `state_hash`.
pub struct EditorViewport {
    model: EditorViewModel,
    focus_handle: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    blink_task: Option<Task<()>>,
    blink_visible: bool,
    dragging: Option<usize>,
    pending_fold_chord: bool,
    language: EditorLanguage,
    completion: Option<CompletionPopupState>,
    hover: Option<HoverState>,
    hover_probe: Option<usize>,
    signature: Option<SignatureState>,
    signature_height: Option<Pixels>,
    signature_drag: Option<(Pixels, Pixels)>,
    picker: Option<NavigationPickerState>,
    notice: Option<AssistantNotice>,
    snippet_stops: Vec<TabStop>,
    snippet_index: Option<usize>,
    assistant_revision: u64,
    assistant_source: String,
    blur_sub: Option<Subscription>,
}

impl EditorViewport {
    /// Create a viewport over `model`.
    pub fn new(model: EditorViewModel, cx: &App) -> Self {
        let revision = model.document().revision();
        let source = model.source().to_string();
        Self {
            model,
            focus_handle: cx.focus_handle(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            blink_task: None,
            blink_visible: true,
            dragging: None,
            pending_fold_chord: false,
            language: EditorLanguage::En,
            completion: None,
            hover: None,
            hover_probe: None,
            signature: None,
            signature_height: None,
            signature_drag: None,
            picker: None,
            notice: None,
            snippet_stops: Vec::new(),
            snippet_index: None,
            assistant_revision: revision,
            assistant_source: source,
            blur_sub: None,
        }
    }

    /// UI language used for assistant popup labels.
    pub fn language(&self) -> EditorLanguage {
        self.language
    }

    /// Set UI language for assistant popup labels.
    pub fn set_language(&mut self, language: EditorLanguage) {
        self.language = language;
    }

    /// Placeholder text displayed for a folded header line in the gutter.
    pub fn folding_projection(&self) -> crate::folding::FoldingProjection {
        crate::folding::FoldingProjection::new(self.model.folding().clone())
    }

    /// Active completion popup state, if any.
    pub fn completion(&self) -> Option<&CompletionPopupState> {
        self.completion.as_ref()
    }

    /// Active hover tooltip info, if any.
    pub fn hover_info(&self) -> Option<&HoverInfo> {
        self.hover.as_ref().map(|state| &state.info)
    }

    /// Active signature help, if any.
    pub fn signature_help(&self) -> Option<&SignatureHelp> {
        self.signature.as_ref().map(|state| &state.help)
    }

    /// Active definition/reference picker, if any.
    pub fn navigation_picker(&self) -> Option<&NavigationPickerState> {
        self.picker.as_ref()
    }

    /// Current honest assistant notice, if any.
    pub fn navigation_notice(&self) -> Option<AssistantNotice> {
        self.notice
    }

    /// Active snippet tab stops in acceptance order.
    pub fn snippet_tab_stops(&self) -> &[TabStop] {
        &self.snippet_stops
    }

    /// Open the completion popup explicitly at the caret (Ctrl+Space).
    pub fn open_completion_explicit(&mut self, cx: &mut Context<Self>) -> bool {
        self.assistant_revision = self.model.document().revision();
        self.assistant_source = self.model.source().to_string();
        let state = self.build_completion_state(CompletionTrigger::Explicit);
        let active = state.is_some();
        self.completion = state;
        self.picker = None;
        self.notice = None;
        if active {
            self.hover = None;
        }
        cx.notify();
        active
    }

    /// Select a completion item by visible index (keyboard/mouse/tests).
    pub fn completion_select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(completion) = self.completion.as_mut() {
            completion.select_index(index);
            cx.notify();
        }
    }

    /// Dismiss hover, completion, picker and notice (focus loss / outside click).
    pub fn dismiss_assistants(&mut self, cx: &mut Context<Self>) {
        let has_any = self.completion.is_some()
            || self.hover.is_some()
            || self.picker.is_some()
            || self.notice.is_some()
            || !self.snippet_stops.is_empty();
        self.completion = None;
        self.hover = None;
        self.hover_probe = None;
        self.picker = None;
        self.notice = None;
        self.snippet_stops.clear();
        self.snippet_index = None;
        if has_any {
            cx.notify();
        }
    }

    /// Probe hover at a source byte offset (mouse move / tests).
    pub fn probe_hover_at_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.completion.is_some() || self.dragging.is_some() {
            return;
        }
        if self.hover_probe == Some(offset) {
            return;
        }
        self.hover_probe = Some(offset);
        let info = HoverProvider::new().hover_info(self.model.document(), offset);
        let changed = match (&info, &self.hover) {
            (Some(info), Some(existing)) => info != &existing.info,
            (Some(_), None) => true,
            (None, Some(_)) => true,
            (None, None) => false,
        };
        self.hover = info.map(|info| HoverState { info });
        if changed {
            cx.notify();
        }
    }

    /// Hide hover and reset the hover probe.
    pub fn clear_hover(&mut self, cx: &mut Context<Self>) {
        let had_hover = self.hover.take().is_some();
        let had_probe = self.hover_probe.take().is_some();
        if had_hover || had_probe {
            cx.notify();
        }
    }

    /// Recompute signature help for the current caret.
    pub fn refresh_signature_help(&mut self) {
        let offset = self.model.selection().head();
        let help = HoverProvider::new().signature_help(self.model.document(), offset);
        self.signature = help.map(|help| SignatureState { help });
    }

    fn navigation_offset(&self) -> usize {
        let selection = self.model.selection();
        if selection.is_caret() {
            selection.head()
        } else {
            selection.start()
        }
    }

    /// Run go-to-definition at the current caret.
    pub fn go_to_definition_at_caret(&mut self, cx: &mut Context<Self>) {
        let offset = self.navigation_offset();
        self.request_definitions(offset, None, cx);
    }

    /// Run go-to-references at the current caret.
    pub fn find_references_at_caret(&mut self, cx: &mut Context<Self>) {
        let offset = self.navigation_offset();
        self.request_references(offset, cx);
    }

    /// Move keyboard focus to this viewport in `window`.
    pub fn focus_self(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    /// Clone of this viewport's focus handle for host focus bookkeeping.
    pub fn focus_handle_ref(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Create a viewport over an editor document with the default theme.
    pub fn with_document(document: EditorDocument, cx: &App) -> Self {
        Self::new(EditorViewModel::new(document), cx)
    }

    /// Read access to the view model.
    pub fn model(&self) -> &EditorViewModel {
        &self.model
    }

    /// Mutable access to the view model. Callers must notify the view after
    /// mutating (`cx.notify()` on the surrounding context).
    pub fn model_mut(&mut self) -> &mut EditorViewModel {
        &mut self.model
    }

    /// Whether the caret blink phase currently shows the cursor.
    pub fn cursor_blink_visible(&self) -> bool {
        self.blink_visible
    }

    /// Reset the blink phase to visible.
    pub fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_visible = true;
        cx.notify();
    }

    /// Last measured viewport bounds in window coordinates.
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn sync_from_bounds(&mut self, window: &Window) {
        let bounds = self.bounds.get();
        if bounds.size.width > Pixels::ZERO || bounds.size.height > Pixels::ZERO {
            let shrank = bounds.size.height < self.model.viewport_size().height;
            self.model.set_viewport_size(bounds.size);
            if shrank && self.signature.is_some() {
                self.model.scroll_into_view(self.model.selection().head());
            }
        }
        self.model.set_scale_factor(window.scale_factor());
    }

    fn local_point(&self, position: Point<Pixels>) -> Point<Pixels> {
        let bounds = self.bounds.get();
        Point {
            x: position.x - bounds.origin.x,
            y: position.y - bounds.origin.y,
        }
    }

    fn hit_at(&self, local: Point<Pixels>, window: &Window) -> crate::model::EditorHit {
        let font_family = self.model.theme().font_family.clone();
        let text_system = window.text_system();
        let measurer = GpuiTextMeasurer::new(text_system, font_family);
        self.model.hit_test(local, self.model.geometry(), &measurer)
    }

    fn page_lines(&self) -> usize {
        let line_height = self.model.line_height();
        if line_height <= Pixels::ZERO {
            return 1;
        }
        ((self.model.viewport_size().height / line_height).floor() as usize).max(1)
    }

    fn build_completion_state(&self, trigger: CompletionTrigger) -> Option<CompletionPopupState> {
        let document = self.model.document();
        if document.buffer().is_composing() {
            return None;
        }
        let provider = CompletionProvider::new();
        let offset = self.model.selection().head().min(document.source().len());
        let context = provider.context_at(document, offset);
        if matches!(
            context,
            CompletionContext::None | CompletionContext::Comment | CompletionContext::StringLiteral
        ) {
            return None;
        }
        let session = provider.start_session_with_trigger(document, offset, trigger);
        let state = CompletionPopupState::new(session, trigger);
        state.is_active().then_some(state)
    }

    fn after_document_edit(&mut self, typed_char: Option<char>, allow_auto: bool) {
        self.hover = None;
        self.hover_probe = None;
        self.picker = None;
        self.notice = None;
        self.assistant_revision = self.model.document().revision();
        self.assistant_source = self.model.source().to_string();
        if self.model.document().buffer().is_composing() {
            self.completion = None;
            self.signature = None;
            return;
        }
        let previous_trigger = self.completion.as_ref().map(|state| state.trigger);
        if let Some(trigger) = previous_trigger {
            self.completion = self.build_completion_state(trigger);
        } else if allow_auto {
            self.completion = typed_char.and_then(|ch| {
                if ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':') {
                    self.build_completion_state(CompletionTrigger::Automatic)
                } else {
                    None
                }
            });
        }
        self.refresh_signature_help();
    }

    fn sync_assistant_revision(&mut self) {
        let revision = self.model.document().revision();
        let source_changed = self.assistant_source != self.model.source();
        if self.assistant_revision != revision || source_changed {
            self.assistant_revision = revision;
            self.assistant_source = self.model.source().to_string();
            self.completion = None;
            self.hover = None;
            self.hover_probe = None;
            self.picker = None;
            self.notice = None;
            self.snippet_stops.clear();
            self.snippet_index = None;
            self.refresh_signature_help();
        }
    }

    fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        let Some(acceptance) = completion.accept() else {
            return false;
        };
        let outcome = self
            .model
            .edit_document(|document| acceptance.apply(document));
        if outcome.is_err() {
            return false;
        }
        self.snippet_stops.clear();
        self.snippet_index = None;
        self.emit_document_changed(window, cx);
        let mut stops = acceptance.tab_stops;
        stops.sort_by_key(|stop| (stop.index == 0, stop.index, stop.span.start, stop.span.end));
        if let Some(first) = stops.first() {
            let span = first.span;
            self.model
                .set_selection(Selection::new(span.start, span.end));
            self.model.scroll_into_view(span.end);
            self.snippet_stops = stops;
            self.snippet_index = Some(0);
        }
        self.emit_selection_changed(window, cx);
        true
    }

    pub(crate) fn accept_completion_index(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(completion) = self.completion.as_mut() {
            completion.session.select(index);
        }
        self.accept_completion(window, cx);
    }

    fn completion_commit_char(
        &mut self,
        ch: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let commit = self
            .completion
            .as_ref()
            .and_then(|state| state.selected_item())
            .is_some_and(|item| item.commit_chars.contains(&ch));
        if !commit {
            return false;
        }
        if !self.accept_completion(window, cx) {
            return false;
        }
        self.snippet_stops.clear();
        self.snippet_index = None;
        if self.model.insert_text(&ch.to_string()) {
            self.emit_document_changed(window, cx);
        }
        cx.notify();
        true
    }

    fn navigate_snippet_tab(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.snippet_stops.is_empty() {
            return false;
        }
        let len = self.snippet_stops.len();
        let current = self.snippet_index.unwrap_or(0).min(len - 1);
        let next = if backward {
            current.checked_sub(1)
        } else if current + 1 < len {
            Some(current + 1)
        } else {
            None
        };
        let Some(next) = next else {
            self.snippet_stops.clear();
            self.snippet_index = None;
            cx.notify();
            return true;
        };
        self.snippet_index = Some(next);
        let span = self.snippet_stops[next].span;
        self.model
            .set_selection(Selection::new(span.start, span.end));
        self.model.scroll_into_view(span.end);
        self.emit_selection_changed(window, cx);
        true
    }

    fn jump_to_span(
        &mut self,
        span: SourceSpan,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.completion = None;
        self.picker = None;
        self.hover = None;
        self.hover_probe = None;
        self.notice = None;
        self.snippet_stops.clear();
        self.snippet_index = None;
        self.model
            .set_selection(Selection::new(span.start, span.end));
        self.model.scroll_into_view(span.end.max(span.start));
        self.emit_selection_changed_window(window, cx);
    }

    fn emit_selection_changed_window(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let selection = self.model.selection();
        self.blink_visible = true;
        if let Some(window) = window {
            window.notify_text_selection_changed(&self.focus_handle);
        }
        self.refresh_signature_help();
        cx.emit(EditorViewportEvent::SelectionChanged {
            anchor: selection.anchor(),
            head: selection.head(),
        });
        cx.notify();
    }

    fn request_definitions(
        &mut self,
        offset: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let definitions = HoverProvider::new().definitions(self.model.document(), offset);
        self.completion = None;
        self.notice = None;
        match definitions.len() {
            0 => {
                self.picker = None;
                self.notice = Some(AssistantNotice::NoDefinition);
            }
            1 => {
                let span = definitions[0].span;
                self.jump_to_span(span, window, cx);
                return;
            }
            _ => {
                let source = self.model.source().to_string();
                self.picker = Some(NavigationPickerState::from_definitions(
                    definitions,
                    &source,
                ));
            }
        }
        cx.notify();
    }

    fn request_references(&mut self, offset: usize, cx: &mut Context<Self>) {
        let references = HoverProvider::new().references(self.model.document(), offset);
        self.completion = None;
        self.notice = None;
        if references.is_empty() {
            self.picker = None;
            self.notice = Some(AssistantNotice::NoReferences);
        } else {
            let source = self.model.source().to_string();
            self.picker = Some(NavigationPickerState::from_references(references, &source));
        }
        cx.notify();
    }

    pub(crate) fn accept_picker_index(
        &mut self,
        index: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .picker
            .as_ref()
            .and_then(|picker| picker.entries.get(index))
            .cloned()
        else {
            return;
        };
        self.jump_to_span(entry.span, window, cx);
    }

    fn emit_document_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blink_visible = true;
        self.snippet_stops.clear();
        self.snippet_index = None;
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        self.after_document_edit(None, false);
        cx.emit(EditorViewportEvent::DocumentChanged {
            revision: self.model.document().revision(),
        });
        cx.notify();
    }

    fn emit_document_changed_typed(
        &mut self,
        typed_char: Option<char>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.blink_visible = true;
        self.snippet_stops.clear();
        self.snippet_index = None;
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        self.after_document_edit(typed_char, true);
        cx.emit(EditorViewportEvent::DocumentChanged {
            revision: self.model.document().revision(),
        });
        cx.notify();
    }

    fn emit_selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.model.selection();
        self.blink_visible = true;
        self.completion = None;
        self.hover = None;
        self.hover_probe = None;
        self.notice = None;
        window.notify_text_selection_changed(&self.focus_handle);
        self.refresh_signature_help();
        cx.emit(EditorViewportEvent::SelectionChanged {
            anchor: selection.anchor(),
            head: selection.head(),
        });
        cx.notify();
    }

    fn emit_shortcut(&mut self, shortcut: EditorShortcut, cx: &mut Context<Self>) {
        cx.emit(EditorViewportEvent::Shortcut(shortcut));
        cx.notify();
        cx.stop_propagation();
    }

    fn apply_auto_pair_result(
        &mut self,
        result: &AutoPairResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if result.edits.is_empty() {
            self.model.set_selection(result.selection);
            self.emit_selection_changed(window, cx);
            return;
        }
        if self.model.apply_text_edits(&result.edits, result.selection) {
            self.emit_document_changed(window, cx);
        }
    }

    fn insert_typed_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if text.chars().count() == 1
            && let Some(ch) = text.chars().next()
            && (is_auto_pair_open(ch) || is_auto_pair_close(ch))
        {
            let source = self.model.source().to_string();
            let selection = self.model.selection();
            if let Some(result) = handle_auto_pair(&source, selection, ch) {
                self.apply_auto_pair_result(&result, window, cx);
                return;
            }
        }
        if self.model.insert_text(text) {
            let typed_char = if text.chars().count() == 1 {
                text.chars().next()
            } else {
                None
            };
            self.emit_document_changed_typed(typed_char, window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.sync_from_bounds(window);
        self.sync_assistant_revision();
        self.hover = None;
        self.hover_probe = None;
        let local = self.local_point(event.position);
        if event.click_count == 1 && !event.modifiers.control {
            let geometry = self.model.geometry();
            let measurer =
                GpuiTextMeasurer::new(window.text_system(), self.model.theme().font_family.clone());
            if let Some(line) = self.model.fold_toggle_line_at(local, geometry, &measurer) {
                self.completion = None;
                self.picker = None;
                self.notice = None;
                let changed = self.model.toggle_fold_at_line(line);
                if changed {
                    cx.emit(EditorViewportEvent::FoldingChanged {
                        folded_count: self.model.folding().folded_count(),
                    });
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        let hit = self.hit_at(local, window);
        if event.click_count == 1
            && (event.modifiers.control || event.modifiers.platform)
            && !event.modifiers.alt
        {
            self.request_definitions(hit.byte_offset, Some(window), cx);
            cx.stop_propagation();
            return;
        }
        self.completion = None;
        self.picker = None;
        self.notice = None;
        self.snippet_stops.clear();
        self.snippet_index = None;
        let selection = match event.click_count {
            2 => self.model.double_click_at(hit.byte_offset),
            3 => self.model.triple_click_at(hit.byte_offset),
            _ if event.modifiers.shift => self.model.click_extend_at(hit.byte_offset),
            _ => self.model.click_at(hit.byte_offset),
        };
        self.dragging = Some(selection.anchor());
        self.emit_selection_changed(window, cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((bottom, limit)) = self.signature_drag {
            if event.pressed_button == Some(MouseButton::Left) {
                let min = self.model.line_height() * SIGNATURE_MIN_ROWS + px(SIGNATURE_GRIP_PX);
                self.signature_height =
                    Some((bottom - event.position.y).clamp(min, limit.max(min)));
                cx.notify();
                return;
            }
            self.signature_drag = None;
        }
        if let Some(anchor) = self.dragging {
            if event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            self.sync_from_bounds(window);
            self.hover = None;
            self.hover_probe = None;
            let local = self.local_point(event.position);
            let hit = self.hit_at(local, window);
            self.model.drag_selection(anchor, hit.byte_offset);
            self.emit_selection_changed(window, cx);
            return;
        }
        if !self.bounds.get().contains(&event.position) {
            self.clear_hover(cx);
            return;
        }
        self.sync_from_bounds(window);
        self.sync_assistant_revision();
        if self.completion.is_some() || self.picker.is_some() {
            if self.hover.take().is_some() {
                cx.notify();
            }
            return;
        }
        let local = self.local_point(event.position);
        let measurer =
            GpuiTextMeasurer::new(window.text_system(), self.model.theme().font_family.clone());
        let gutter = compute_gutter_layout(
            self.model.theme(),
            self.model.line_count(),
            self.model.font_size(),
            &measurer,
        );
        if local.x < gutter.width {
            self.clear_hover(cx);
            return;
        }
        let hit = self.hit_at(local, window);
        self.probe_hover_at_offset(hit.byte_offset, cx);
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dragging = None;
        self.signature_drag = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_bounds(window);
        self.hover = None;
        self.hover_probe = None;
        let delta = event.delta.pixel_delta(self.model.line_height());
        if delta.y != Pixels::ZERO {
            self.model.scroll_by(delta.y * -1.0);
            self.blink_visible = true;
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_bounds(window);
        self.sync_assistant_revision();
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        let extend = modifiers.shift;
        let secondary = modifiers.secondary(cx);
        let page_lines = self.page_lines();

        if self.picker.is_some() && !secondary && !modifiers.alt && !modifiers.platform {
            match lower.as_str() {
                "up" => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.move_selection(-1);
                    }
                }
                "down" => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.move_selection(1);
                    }
                }
                "pageup" | "page_up" => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.move_selection(
                            -(crate::assistant::NAVIGATION_PICKER_MAX_ROWS as isize),
                        );
                    }
                }
                "pagedown" | "page_down" => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker
                            .move_selection(crate::assistant::NAVIGATION_PICKER_MAX_ROWS as isize);
                    }
                }
                "home" => {
                    if let Some(picker) = self.picker.as_mut() {
                        picker.move_selection(-(picker.selected as isize));
                    }
                }
                "end" => {
                    if let Some(picker) = self.picker.as_mut() {
                        let last = picker.entries.len().saturating_sub(1);
                        let delta = last as isize - picker.selected as isize;
                        picker.move_selection(delta);
                    }
                }
                "enter" => {
                    let selected = self.picker.as_ref().map_or(0, |picker| picker.selected);
                    self.accept_picker_index(selected, Some(window), cx);
                    cx.stop_propagation();
                    return;
                }
                "escape" | "esc" => {
                    self.picker = None;
                }
                _ => {
                    cx.stop_propagation();
                    return;
                }
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if secondary && !modifiers.alt && !modifiers.platform && lower == "space" {
            self.open_completion_explicit(cx);
            cx.stop_propagation();
            return;
        }
        if !secondary && !modifiers.alt && !modifiers.platform && lower == "f12" {
            let offset = self.navigation_offset();
            if modifiers.shift {
                self.request_references(offset, cx);
            } else {
                self.request_definitions(offset, Some(window), cx);
            }
            cx.stop_propagation();
            return;
        }
        if !secondary
            && !modifiers.alt
            && !modifiers.platform
            && lower == "tab"
            && !self.snippet_stops.is_empty()
        {
            self.navigate_snippet_tab(modifiers.shift, window, cx);
            cx.stop_propagation();
            return;
        }
        if !secondary
            && !modifiers.alt
            && !modifiers.platform
            && !self.model.document().buffer().is_composing()
            && matches!(lower.as_str(), "escape" | "esc")
        {
            let had_completion = self.completion.take().is_some();
            let had_picker = self.picker.take().is_some();
            let had_hover_info = self.hover.take().is_some();
            let had_hover_probe = self.hover_probe.take().is_some();
            let had_hover = had_hover_info || had_hover_probe;
            let had_notice = self.notice.take().is_some();
            let had_snippet = !self.snippet_stops.is_empty();
            self.snippet_stops.clear();
            self.snippet_index = None;
            if had_completion || had_picker || had_hover || had_notice || had_snippet {
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        if self.completion.is_some() && !secondary && !modifiers.alt && !modifiers.platform {
            let motion = match lower.as_str() {
                "up" => Some(SelectionMove::Up),
                "down" => Some(SelectionMove::Down),
                "pageup" | "page_up" => Some(SelectionMove::PageUp),
                "pagedown" | "page_down" => Some(SelectionMove::PageDown),
                "home" => Some(SelectionMove::Home),
                "end" => Some(SelectionMove::End),
                _ => None,
            };
            if let Some(motion) = motion {
                if let Some(completion) = self.completion.as_mut() {
                    completion.move_selection(motion);
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
            match lower.as_str() {
                "enter" => {
                    self.accept_completion(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "tab" if !modifiers.shift => {
                    self.accept_completion(window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if self.pending_fold_chord {
            self.pending_fold_chord = false;
            if secondary && !modifiers.alt && !modifiers.shift && (lower == "0" || lower == "j") {
                let shortcut = if lower == "0" {
                    EditorShortcut::FoldAll
                } else {
                    EditorShortcut::UnfoldAll
                };
                self.emit_shortcut(shortcut, cx);
                return;
            }
        }
        if secondary && !modifiers.alt && !modifiers.shift && lower == "k" {
            self.pending_fold_chord = true;
            cx.stop_propagation();
            return;
        }
        if secondary && modifiers.alt && !modifiers.platform && lower == "enter" {
            self.emit_shortcut(EditorShortcut::ReplaceAll, cx);
            return;
        }
        if secondary && !modifiers.alt && !modifiers.platform {
            let shortcut = match (lower.as_str(), modifiers.shift) {
                ("f", false) => Some(EditorShortcut::Find),
                ("h", false) => Some(EditorShortcut::Replace),
                ("g", false) => Some(EditorShortcut::GoToLine),
                ("o", true) => Some(EditorShortcut::Outline),
                ("[", true) => Some(EditorShortcut::ToggleFold),
                ("d", true) => Some(EditorShortcut::DuplicateSelection),
                ("k", true) => Some(EditorShortcut::DeleteLine),
                ("/", false) => Some(EditorShortcut::ToggleLineComment),
                ("\\", true) | ("|", true) => Some(EditorShortcut::MatchBracket),
                ("s", true) => Some(EditorShortcut::SaveAs),
                ("s", false) => Some(EditorShortcut::Save),
                ("o", false) => Some(EditorShortcut::Open),
                ("n", false) => Some(EditorShortcut::NewTab),
                ("w", false) => Some(EditorShortcut::CloseTab),
                ("tab", false) => Some(EditorShortcut::NextTab),
                ("tab", true) => Some(EditorShortcut::PreviousTab),
                _ => None,
            };
            if let Some(shortcut) = shortcut {
                self.emit_shortcut(shortcut, cx);
                return;
            }
        }
        if modifiers.shift && modifiers.alt && !secondary && !modifiers.platform {
            match lower.as_str() {
                "down" => {
                    self.emit_shortcut(EditorShortcut::DuplicateLine, cx);
                    return;
                }
                "f" => {
                    self.emit_shortcut(EditorShortcut::FormatDocument, cx);
                    return;
                }
                _ => {}
            }
        }
        if modifiers.alt && !secondary && !modifiers.platform && !modifiers.shift {
            match lower.as_str() {
                "up" => {
                    self.emit_shortcut(EditorShortcut::MoveLineUp, cx);
                    return;
                }
                "down" => {
                    self.emit_shortcut(EditorShortcut::MoveLineDown, cx);
                    return;
                }
                _ => {}
            }
        }
        if !secondary && !modifiers.alt && !modifiers.platform && lower == "f3" {
            let shortcut = if modifiers.shift {
                EditorShortcut::FindPrevious
            } else {
                EditorShortcut::FindNext
            };
            self.emit_shortcut(shortcut, cx);
            return;
        }

        if secondary && !modifiers.alt && !modifiers.platform {
            match lower.as_str() {
                "a" if !modifiers.shift => {
                    self.model.select_all();
                    self.emit_selection_changed(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "c" if !modifiers.shift => {
                    if let Some(text) = self.model.document().copy() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" if !modifiers.shift => {
                    if let Some(text) = self.model.cut() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" if !modifiers.shift => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                        && self.model.paste(&text)
                    {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    let changed = if modifiers.shift {
                        self.model.redo()
                    } else {
                        self.model.undo()
                    };
                    if changed {
                        self.emit_document_changed(window, cx);
                    } else {
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" if !modifiers.shift => {
                    if self.model.redo() {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        let motion = match lower.as_str() {
            "left" => Some(if secondary {
                CursorMotion::WordLeft
            } else {
                CursorMotion::Left
            }),
            "right" => Some(if secondary {
                CursorMotion::WordRight
            } else {
                CursorMotion::Right
            }),
            "up" => Some(if secondary {
                CursorMotion::DocumentStart
            } else {
                CursorMotion::Up
            }),
            "down" => Some(if secondary {
                CursorMotion::DocumentEnd
            } else {
                CursorMotion::Down
            }),
            "home" => Some(if secondary {
                CursorMotion::DocumentStart
            } else {
                CursorMotion::LineStart
            }),
            "end" => Some(if secondary {
                CursorMotion::DocumentEnd
            } else {
                CursorMotion::LineEnd
            }),
            "pageup" | "page_up" => Some(CursorMotion::PageUp),
            "pagedown" | "page_down" => Some(CursorMotion::PageDown),
            _ => None,
        };
        if let Some(motion) = motion
            && !secondary
            && !modifiers.alt
            && !modifiers.platform
        {
            let selection = self.model.move_cursor(motion, extend, page_lines);
            self.model.scroll_into_view(selection.head());
            self.emit_selection_changed(window, cx);
            cx.stop_propagation();
            return;
        }

        if !secondary && !modifiers.alt && !modifiers.platform {
            match lower.as_str() {
                "enter" => {
                    if self.model.insert_newline() {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    let handled = if let Some(result) =
                        handle_auto_backspace(self.model.source(), self.model.selection())
                    {
                        self.apply_auto_pair_result(&result, window, cx);
                        true
                    } else {
                        false
                    };
                    if !handled && self.model.backspace() {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "delete" => {
                    if self.model.delete_forward() {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "tab" => {
                    let changed = if modifiers.shift {
                        self.model.dedent()
                    } else {
                        self.model.indent()
                    };
                    if changed {
                        self.emit_document_changed(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "escape" | "esc" if self.model.document().buffer().is_composing() => {
                    let changed = self
                        .model
                        .edit_document(|document| document.buffer_mut().cancel_composition());
                    if changed {
                        window.notify_text_input_changed(&self.focus_handle);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "space" => {
                    if self.completion_commit_char(' ', window, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    self.insert_typed_text(" ", window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if !modifiers.control && !modifiers.alt && !modifiers.platform {
            let text = event
                .keystroke
                .key_char
                .as_deref()
                .filter(|text| !text.is_empty())
                .or_else(|| {
                    (key.chars().count() == 1 && !key.chars().next().is_some_and(char::is_control))
                        .then_some(key)
                });
            if let Some(text) = text
                && !text.chars().any(char::is_control)
            {
                if text.chars().count() == 1
                    && let Some(ch) = text.chars().next()
                    && self.completion_commit_char(ch, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                self.insert_typed_text(text, window, cx);
                cx.stop_propagation();
            }
        }
    }
}

impl EntityInputHandler for EditorViewport {
    fn text_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let source = self.model.source().to_string();
        let start = utf16_to_byte(&source, range_utf16.start);
        let end = utf16_to_byte(&source, range_utf16.end).max(start);
        adjusted_range.replace(byte_to_utf16(&source, start)..byte_to_utf16(&source, end));
        source.get(start..end).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let source = self.model.source().to_string();
        let selection = self.model.selection();
        let anchor = byte_to_utf16(&source, selection.anchor());
        let head = byte_to_utf16(&source, selection.head());
        Some(UTF16Selection {
            range: anchor.min(head)..anchor.max(head),
            reversed: head < anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let composition = self.model.document().buffer().composition()?;
        let source = self.model.source();
        let start = byte_to_utf16(source, composition.start());
        let end = start + composition.preedit().encode_utf16().count();
        Some(start..end)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.document().buffer().is_composing() {
            let changed = self
                .model
                .edit_document(|document| document.buffer_mut().commit_preedit());
            if changed {
                self.emit_document_changed(window, cx);
            } else {
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            }
        }
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text()
            && self.model.paste(&text)
        {
            self.emit_document_changed(window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.model.source().to_string();
        let changed = if self.model.document().buffer().is_composing() {
            self.model
                .edit_document(|document| document.buffer_mut().commit_composition(text))
        } else {
            match range {
                Some(range) => {
                    let start = utf16_to_byte(&source, range.start);
                    let end = utf16_to_byte(&source, range.end).max(start);
                    self.model.replace_range(SourceSpan::new(start, end), text)
                }
                None => self.model.insert_text(text),
            }
        };
        if changed {
            self.emit_document_changed(window, cx);
        } else {
            self.emit_selection_changed(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_text.is_empty() {
            let cancelled = self
                .model
                .edit_document(|document| document.buffer_mut().cancel_composition());
            if cancelled {
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            }
            return;
        }
        let source = self.model.source().to_string();
        let changed = self.model.edit_document(|document| {
            let buffer = document.buffer_mut();
            if !buffer.is_composing() {
                if let Some(range) = range {
                    let start = utf16_to_byte(&source, range.start);
                    let end = utf16_to_byte(&source, range.end).max(start);
                    buffer.set_selection(Selection::new(start, end));
                }
                if !buffer.start_composition() {
                    return false;
                }
            }
            buffer.update_composition(new_text)
        });
        if changed {
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let source = self.model.source().to_string();
        let start_byte = utf16_to_byte(&source, range_utf16.start);
        let end_byte = utf16_to_byte(&source, range_utf16.end).max(start_byte);
        let measurer =
            GpuiTextMeasurer::new(window.text_system(), self.model.theme().font_family.clone());
        let geometry = self.model.geometry();
        let start = self.model.offset_to_point(start_byte, geometry, &measurer);
        let end = self.model.offset_to_point(end_byte, geometry, &measurer);
        let top = element_bounds.origin.y + start.y;
        let bottom = top + self.model.line_height();
        Some(Bounds::from_corners(
            point(element_bounds.origin.x + start.x, top),
            point(element_bounds.origin.x + end.x.max(start.x), bottom),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.local_point(point);
        let hit = self.hit_at(local, window);
        Some(byte_to_utf16(self.model.source(), hit.byte_offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.model.source().to_string();
        let start = utf16_to_byte(&source, range_utf16.start);
        let end = utf16_to_byte(&source, range_utf16.end).max(start);
        self.model.set_selection(Selection::new(start, end));
        self.emit_selection_changed(window, cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.model.source().encode_utf16().count())
    }
}

impl EditorViewport {
    fn anchor_point(&self, offset: usize, window: &Window) -> (f32, f32) {
        let geometry = self.model.geometry();
        let measurer =
            GpuiTextMeasurer::new(window.text_system(), self.model.theme().font_family.clone());
        let point = self.model.offset_to_point(offset, geometry, &measurer);
        (point.x.as_f32(), point.y.as_f32())
    }

    fn render_completion_popup(
        &self,
        window: &Window,
        strings: EditorAssistantStrings,
        theme: &EditorTheme,
        geometry: EditorViewportGeometry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let completion = self.completion.as_ref()?;
        if !completion.is_active() {
            return None;
        }
        let anchor_offset = self.model.selection().head();
        let (anchor_x, line_top) = self.anchor_point(anchor_offset, window);
        let line_height = self.model.line_height().as_f32();
        let viewport_width = geometry.width.as_f32();
        let viewport_height = geometry.height.as_f32();
        let width = ASSISTANT_POPUP_WIDTH_PX
            .min((viewport_width - ASSISTANT_POPUP_MARGIN_PX * 2.0).max(1.0));
        let items = completion.items();
        let range = completion.visible_range();
        let selected = completion.selected_index();
        let (more_above, more_below) = completion.more_flags();
        let detail = completion.session.current_detail().map(str::to_string);
        let documentation = completion
            .session
            .current_documentation()
            .map(str::to_string);
        let doc_lines: Vec<String> = documentation
            .as_deref()
            .map(|text| {
                text.lines()
                    .take(COMPLETION_DOC_MAX_LINES)
                    .map(|line| line.trim_end().to_string())
                    .filter(|line| !line.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let rows_estimate = range.len()
            + usize::from(more_above)
            + usize::from(more_below)
            + usize::from(detail.is_some() || !doc_lines.is_empty())
            + doc_lines.len();
        let height = POPUP_CHROME_HEIGHT_PX + rows_estimate as f32 * ASSISTANT_ROW_HEIGHT_PX;
        let (x, y) = place_popup(
            anchor_x,
            line_top,
            line_height,
            width,
            height,
            viewport_width,
            viewport_height,
        );
        let mut popup = div()
            .id("vitagene-editor-completion-popup")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(theme.focus_ring_color)
            .bg(theme.gutter_background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.gutter_border)
                    .font_weight(FontWeight::BOLD)
                    .child(strings.completion_title)
                    .child(format!("{}/{}", selected.saturating_add(1), items.len())),
            );
        if more_above {
            popup = popup.child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .text_color(theme.gutter_foreground)
                    .child(crate::assistant::ASSISTANT_MORE_ABOVE),
            );
        }
        for index in range {
            let Some(item) = items.get(index) else {
                continue;
            };
            let marker = if index == selected {
                ASSISTANT_SELECTED_MARKER
            } else {
                " "
            };
            let kind_label = strings.completion_kind_label(item.kind);
            let glyph = completion_kind_glyph(item.kind);
            let detail_text = item
                .detail
                .as_deref()
                .map(|detail| format!(" — {detail}"))
                .unwrap_or_default();
            let label = format!(
                "{marker} {glyph} {} [{kind_label}]{detail_text}",
                item.label
            );
            let mut row = div()
                .id(("vitagene-editor-completion-row", index))
                .h(px(ASSISTANT_ROW_HEIGHT_PX))
                .w_full()
                .px_1()
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.accept_completion_index(index, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(label);
            if index == selected {
                row = row
                    .bg(theme.selection_background)
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.info_color);
            }
            popup = popup.child(row);
        }
        if more_below {
            popup = popup.child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .text_color(theme.gutter_foreground)
                    .child(crate::assistant::ASSISTANT_MORE_BELOW),
            );
        }
        if detail.is_some() || !doc_lines.is_empty() {
            let mut panel = div()
                .flex()
                .flex_col()
                .gap_1()
                .px_1()
                .py_1()
                .border_t_1()
                .border_color(theme.gutter_border)
                .text_color(theme.gutter_foreground);
            if let Some(detail) = detail {
                panel = panel.child(div().text_color(theme.info_color).child(detail));
            }
            if !doc_lines.is_empty() {
                panel = panel.child(div().font_weight(FontWeight::BOLD).child(strings.details));
                for line in doc_lines {
                    panel = panel.child(div().child(line));
                }
            }
            popup = popup.child(panel);
        }
        Some(popup.into_any_element())
    }

    fn render_hover_tooltip(
        &self,
        window: &Window,
        strings: EditorAssistantStrings,
        theme: &EditorTheme,
        geometry: EditorViewportGeometry,
    ) -> Option<AnyElement> {
        let hover = self.hover.as_ref()?;
        let info = &hover.info;
        let lines = hover_markdown_lines(info.markdown());
        if lines.is_empty() {
            return None;
        }
        let (anchor_x, line_top) = self.anchor_point(info.span().start, window);
        let line_height = self.model.line_height().as_f32();
        let viewport_width = geometry.width.as_f32();
        let viewport_height = geometry.height.as_f32();
        let width =
            HOVER_TOOLTIP_WIDTH_PX.min((viewport_width - ASSISTANT_POPUP_MARGIN_PX * 2.0).max(1.0));
        let height = POPUP_CHROME_HEIGHT_PX + (lines.len() + 1) as f32 * HOVER_ROW_HEIGHT_PX;
        let (x, y) = place_popup(
            anchor_x,
            line_top,
            line_height,
            width,
            height,
            viewport_width,
            viewport_height,
        );
        let mut tooltip = div()
            .id("vitagene-editor-hover-tooltip")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.info_color)
                    .child(format!(
                        "{} {}",
                        symbol_kind_glyph(info.kind),
                        strings.symbol_kind_label(info.kind)
                    )),
            );
        for line in lines {
            let mut row = div().child(line.text);
            if line.heading {
                row = row
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.info_color);
            }
            tooltip = tooltip.child(row);
        }
        Some(tooltip.into_any_element())
    }

    fn signature_panel_height(&self) -> Pixels {
        self.signature_height.unwrap_or_else(|| {
            self.model.line_height() * SIGNATURE_DEFAULT_ROWS + px(POPUP_CHROME_HEIGHT_PX)
        })
    }

    fn render_signature_panel(
        &self,
        strings: EditorAssistantStrings,
        theme: &EditorTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let signature = self.signature.as_ref()?;
        let help = &signature.help;
        let height = self.signature_panel_height();
        let grip = div()
            .id("vitagene-editor-signature-grip")
            .role(gpui::Role::Splitter)
            .aria_label(match self.language {
                EditorLanguage::Ru => "Высота подсказки",
                EditorLanguage::En => "Signature help height",
            })
            .flex_none()
            .h(px(SIGNATURE_GRIP_PX))
            .flex()
            .items_center()
            .justify_center()
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .hover(|style| style.bg(theme.gutter_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.dragging = None;
                    this.hover = None;
                    this.hover_probe = None;
                    if event.click_count == 2 {
                        this.signature_height = None;
                        this.signature_drag = None;
                    } else {
                        // The panel may have been capped by a window resize.
                        // Start at the rendered edge, not its preferred height.
                        let code = this.bounds.get().size.height;
                        let shown = height
                            .min(code * SIGNATURE_MAX_FRACTION / (1.0 - SIGNATURE_MAX_FRACTION));
                        this.signature_drag = Some((
                            event.position.y + shown,
                            (code + shown) * SIGNATURE_MAX_FRACTION,
                        ));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(div().w(px(42.0)).h(px(2.0)).bg(theme.info_color));
        let mut panel = div()
            .id("vitagene-editor-signature-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .px_1()
            .pb_1()
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size())
            .line_height(self.model.line_height())
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.info_color)
                    .child(format!("» {}", help.label)),
            );
        if !help.parameters.is_empty() {
            let mut params = div().flex_none().flex().flex_row().flex_wrap().gap_1();
            for parameter in &help.parameters {
                let active = help.active_parameter == Some(parameter.index);
                let marker = if active {
                    ASSISTANT_SELECTED_MARKER
                } else {
                    "·"
                };
                let mut row = div()
                    .px_1()
                    .child(format!("{marker} {}: {}", parameter.name, parameter.ty));
                if active {
                    row = row
                        .bg(theme.selection_background)
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.info_color)
                        .underline();
                } else {
                    row = row.text_color(theme.gutter_foreground);
                }
                params = params.child(row);
            }
            panel = panel.child(params);
        }
        let active_name = help.active_parameter_name().unwrap_or("");
        let required = match help.active_parameter_required() {
            Some(true) => strings.signature_required,
            Some(false) => strings.signature_optional,
            None => "",
        };
        let hint = help.active_hint.as_deref().unwrap_or("");
        let active_line = if active_name.is_empty() && hint.is_empty() {
            help.description.clone()
        } else {
            let mut parts = vec![format!(
                "{} {}",
                ASSISTANT_SELECTED_MARKER, strings.signature_active
            )];
            if !active_name.is_empty() {
                parts.push(active_name.to_string());
            }
            if !hint.is_empty() {
                parts.push(hint.to_string());
            }
            if !required.is_empty() {
                parts.push(required.to_string());
            }
            parts.join(" · ")
        };
        if !active_line.trim().is_empty() {
            panel = panel.child(
                div()
                    .flex_none()
                    .text_color(theme.gutter_foreground)
                    .child(active_line),
            );
        }
        Some(
            div()
                .id("vitagene-editor-signature-help")
                .flex_none()
                .w_full()
                .h(height)
                .max_h(gpui::relative(SIGNATURE_MAX_FRACTION))
                .flex()
                .flex_col()
                .overflow_hidden()
                .border_t_1()
                .border_color(theme.gutter_border)
                .bg(theme.gutter_background)
                .child(grip)
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_notice_banner(
        &self,
        strings: EditorAssistantStrings,
        theme: &EditorTheme,
        geometry: EditorViewportGeometry,
    ) -> Option<AnyElement> {
        let notice = self.notice?;
        let viewport_width = geometry.width.as_f32();
        let viewport_height = geometry.height.as_f32();
        let width = ASSISTANT_POPUP_WIDTH_PX
            .min((viewport_width - ASSISTANT_POPUP_MARGIN_PX * 2.0).max(1.0));
        let y = (viewport_height - ASSISTANT_ROW_HEIGHT_PX * 2.0 - ASSISTANT_POPUP_MARGIN_PX)
            .max(ASSISTANT_POPUP_MARGIN_PX);
        Some(
            div()
                .id("vitagene-editor-assistant-notice")
                .absolute()
                .left(px(ASSISTANT_POPUP_MARGIN_PX))
                .top(px(y))
                .w(px(width))
                .px_1()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_dashed()
                .border_color(theme.warning_color)
                .bg(theme.gutter_background)
                .text_color(theme.warning_color)
                .font_family(theme.font_family.clone())
                .text_size(theme.font_size())
                .whitespace_nowrap()
                .overflow_hidden()
                .child(notice.message(strings))
                .into_any_element(),
        )
    }

    fn render_navigation_picker(
        &self,
        window: &Window,
        strings: EditorAssistantStrings,
        theme: &EditorTheme,
        geometry: EditorViewportGeometry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let anchor_offset = self.model.selection().head();
        let (anchor_x, line_top) = self.anchor_point(anchor_offset, window);
        let line_height = self.model.line_height().as_f32();
        let viewport_width = geometry.width.as_f32();
        let viewport_height = geometry.height.as_f32();
        let width = ASSISTANT_POPUP_WIDTH_PX
            .min((viewport_width - ASSISTANT_POPUP_MARGIN_PX * 2.0).max(1.0));
        let range = picker.visible_range();
        let (more_above, more_below) = picker.more_flags();
        let rows_estimate = range.len() + usize::from(more_above) + usize::from(more_below);
        let height = POPUP_CHROME_HEIGHT_PX * 2.0 + rows_estimate as f32 * ASSISTANT_ROW_HEIGHT_PX;
        let (x, y) = place_popup(
            anchor_x,
            line_top,
            line_height,
            width,
            height,
            viewport_width,
            viewport_height,
        );
        let title = match picker.kind {
            NavigationPickerKind::Definitions => strings.definitions_title,
            NavigationPickerKind::References => strings.references_title,
        };
        let mut popup = div()
            .id("vitagene-editor-navigation-picker")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(theme.focus_ring_color)
            .bg(theme.gutter_background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.gutter_border)
                    .font_weight(FontWeight::BOLD)
                    .child(format!("{title} ({})", picker.entries.len()))
                    .child(strings.picker_hint),
            );
        if more_above {
            popup = popup.child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .text_color(theme.gutter_foreground)
                    .child(crate::assistant::ASSISTANT_MORE_ABOVE),
            );
        }
        for index in range {
            let Some(entry) = picker.entries.get(index) else {
                continue;
            };
            let marker = if index == picker.selected {
                ASSISTANT_SELECTED_MARKER
            } else {
                " "
            };
            let (glyph, kind_label) = match entry.kind {
                NavigationEntryKind::Symbol(kind) => {
                    (symbol_kind_glyph(kind), strings.symbol_kind_label(kind))
                }
                NavigationEntryKind::Reference(kind) => ("↗", strings.reference_kind_label(kind)),
            };
            let ambiguous = if entry.ambiguous {
                format!(" [{}]", strings.ambiguous_marker)
            } else {
                String::new()
            };
            let label = format!(
                "{marker} {glyph} {} L{}:{} · {kind_label}{ambiguous} · {}",
                entry.name, entry.line, entry.column, entry.preview
            );
            let mut row = div()
                .id(("vitagene-editor-picker-row", index))
                .h(px(ASSISTANT_ROW_HEIGHT_PX))
                .w_full()
                .px_1()
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.accept_picker_index(index, Some(window), cx);
                        cx.stop_propagation();
                    }),
                )
                .child(label);
            if index == picker.selected {
                row = row
                    .bg(theme.selection_background)
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.info_color);
            }
            popup = popup.child(row);
        }
        if more_below {
            popup = popup.child(
                div()
                    .h(px(ASSISTANT_ROW_HEIGHT_PX))
                    .px_1()
                    .text_color(theme.gutter_foreground)
                    .child(crate::assistant::ASSISTANT_MORE_BELOW),
            );
        }
        Some(popup.into_any_element())
    }
}

impl Focusable for EditorViewport {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for EditorViewport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blink_task.is_none() {
            self.blink_task = Some(spawn_blink_task(window, cx));
        }
        if self.blur_sub.is_none() {
            self.blur_sub = Some(cx.on_blur(&self.focus_handle, window, |this, _window, cx| {
                this.dismiss_assistants(cx)
            }));
        }
        self.sync_from_bounds(window);
        self.sync_assistant_revision();
        let cursor_visible = self.blink_visible || cx.reduce_motion();
        let focused = self.focus_handle.is_focused(window);
        let inputs = RenderInputs {
            core: self.model.core_state(),
            cursor_visible,
            focused,
            read_only: false,
        };
        let bounds_cell = self.bounds.clone();
        let focus_handle = self.focus_handle.clone();
        let entity = cx.entity();
        let strings = EditorAssistantStrings::for_language(self.language);
        let theme = self.model.theme().clone();
        let geometry = self.model.geometry();
        let mut overlays: Vec<AnyElement> = Vec::new();
        if let Some(element) = self.render_hover_tooltip(window, strings, &theme, geometry) {
            overlays.push(element);
        }
        let signature = self.render_signature_panel(strings, &theme, cx);
        if let Some(element) = self.render_notice_banner(strings, &theme, geometry) {
            overlays.push(element);
        }
        if let Some(element) = self.render_completion_popup(window, strings, &theme, geometry, cx) {
            overlays.push(element);
        }
        if let Some(element) = self.render_navigation_picker(window, strings, &theme, geometry, cx)
        {
            overlays.push(element);
        }

        let canvas = canvas(
            move |bounds, window, _cx| {
                bounds_cell.set(bounds);
                prepare_frame(bounds, &inputs, window)
            },
            move |bounds, frame, window, cx| {
                window.handle_input(
                    &focus_handle,
                    ElementInputHandler::new(bounds, entity.clone()),
                    cx,
                );
                paint_frame(bounds, frame, window, cx);
            },
        )
        .size_full();

        div()
            .id("vitagene-genome-editor-viewport")
            .key_context("GenomeEditor")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_exit(cx.listener(|this, _, _, cx| this.clear_hover(cx)))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(canvas)
                    .children(overlays),
            )
            .children(signature)
    }
}

/// Virtualized source projection with one optional execution marker. This
/// surface never installs an input handler or shares an editable document.
pub struct ReadOnlyEditorViewport {
    model: EditorViewModel,
    focus_handle: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl ReadOnlyEditorViewport {
    /// Start with no source or execution marker.
    pub fn new(cx: &App) -> Self {
        Self {
            model: EditorViewModel::from_source(""),
            focus_handle: cx.focus_handle().tab_stop(true),
            bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    /// Inspect the projection without exposing edit operations.
    pub fn model(&self) -> &EditorViewModel {
        &self.model
    }

    /// Reveal the selected instruction on change, preserving manual scroll
    /// across unrelated host redraws. Ignore invalid UTF-8 byte ranges.
    pub fn show(&mut self, source: &str, instruction: Option<SourceSpan>, cx: &mut Context<Self>) {
        let selection = instruction
            .filter(|span| {
                source
                    .get(span.start..span.end)
                    .is_some_and(|s| !s.is_empty())
            })
            .map_or(Selection::caret(0), |span| {
                Selection::new(span.end, span.start)
            });
        if self.model.source() != source {
            self.model.set_source(source);
        } else if self.model.selection() == selection {
            return;
        }
        self.model.set_selection(selection);
        if !selection.is_caret() {
            self.model.scroll_into_view(selection.start());
        }
        cx.notify();
    }

    /// Manual navigation must not change the execution marker.
    pub fn reveal_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.model.scroll_to_line(line);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.model.line_height();
        let page = self.model.viewport_size().height.max(line);
        match event.keystroke.key.as_str() {
            "up" => self.model.scroll_by(-line),
            "down" => self.model.scroll_by(line),
            "pageup" | "page_up" => self.model.scroll_by(-page),
            "pagedown" | "page_down" => self.model.scroll_by(page),
            "home" => self.model.set_scroll_top(Pixels::ZERO),
            "end" => self.model.set_scroll_top(self.model.max_scroll_top()),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for ReadOnlyEditorViewport {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ReadOnlyEditorViewport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.bounds.clone();
        let size = bounds.get().size;
        if size.height > Pixels::ZERO && size != self.model.viewport_size() {
            self.model.set_viewport_size(size);
            let selection = self.model.selection();
            if !selection.is_caret() {
                self.model.scroll_into_view(selection.start());
            }
        }
        self.model.set_scale_factor(window.scale_factor());
        let inputs = RenderInputs {
            core: self.model.core_state(),
            cursor_visible: false,
            focused: self.focus_handle.is_focused(window),
            read_only: true,
        };
        let source = canvas(
            move |rect, window, _cx| {
                bounds.set(rect);
                prepare_frame(rect, &inputs, window)
            },
            paint_frame,
        )
        .size_full();
        div()
            .id("vitagene-read-only-editor-viewport")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(this.model.line_height());
                this.model.scroll_by(-delta.y);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(source)
    }
}

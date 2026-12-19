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
    App, Bounds, Context, FocusHandle, Focusable, Font, FontWeight, Hsla, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    ScrollEvent, SharedString, Task, TextAlign, TextRun, UnderlineStyle, Window, canvas, div, fill,
    point, size, underline_y_offset,
};
use vitagene_genome_editor::{DiagnosticSeverity, EditorDocument};

use crate::highlight::StyledSpan;
use crate::measure::{EditorTextMeasurer, GpuiTextMeasurer, floor_char_boundary};
use crate::model::{
    CursorMotion, EditorStateCore, EditorViewModel, EditorViewportGeometry, compute_gutter_layout,
};
use crate::theme::{EditorTheme, TokenStyle};

/// Cursor blink half-period in milliseconds.
const CURSOR_BLINK_INTERVAL_MS: u64 = 530;
/// Text probe used to obtain fallback ascent/descent for empty lines.
const METRICS_PROBE_TEXT: &str = "Mg";

#[derive(Clone)]
struct RenderInputs {
    core: EditorStateCore,
    cursor_visible: bool,
    focused: bool,
}

struct TextRect {
    x: Pixels,
    width: Pixels,
}

struct PreparedLine {
    top: Pixels,
    current_line: bool,
    selection_rects: Vec<TextRect>,
    marker: Option<gpui::ShapedLine>,
    marker_x: Pixels,
    number: gpui::ShapedLine,
    number_x: Pixels,
    text: Option<gpui::ShapedLine>,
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

    let visible = core.visible_range(viewport);
    let mut lines = Vec::with_capacity(visible.len());

    for line in visible {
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

        let current_line = line == cursor_line;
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
            top: core.line_y(line, viewport),
            current_line,
            selection_rects,
            marker,
            marker_x: gutter.marker_x,
            number,
            number_x,
            text: shaped,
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

        let underline_y = top + line.underline_y;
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
}

impl EditorViewport {
    /// Create a viewport over `model`.
    pub fn new(model: EditorViewModel, cx: &App) -> Self {
        Self {
            model,
            focus_handle: cx.focus_handle(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            blink_task: None,
            blink_visible: true,
            dragging: None,
        }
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
            self.model.set_viewport_size(bounds.size);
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

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.sync_from_bounds(window);
        let local = self.local_point(event.position);
        let hit = self.hit_at(local, window);
        let selection = match event.click_count {
            2 => self.model.double_click_at(hit.byte_offset),
            3 => self.model.triple_click_at(hit.byte_offset),
            _ if event.modifiers.shift => self.model.click_extend_at(hit.byte_offset),
            _ => self.model.click_at(hit.byte_offset),
        };
        self.dragging = Some(selection.anchor());
        self.blink_visible = true;
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.dragging else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.sync_from_bounds(window);
        let local = self.local_point(event.position);
        let hit = self.hit_at(local, window);
        self.model.drag_selection(anchor, hit.byte_offset);
        self.blink_visible = true;
        cx.notify();
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dragging = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_bounds(window);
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
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let extend = modifiers.shift;
        let secondary = modifiers.secondary(cx);
        let page_lines = self.page_lines();
        let handled = if secondary && key.eq_ignore_ascii_case("a") {
            self.model.select_all();
            true
        } else {
            let motion = match key {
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
            if let Some(motion) = motion {
                let selection = self.model.move_cursor(motion, extend, page_lines);
                self.model.scroll_into_view(selection.head());
                true
            } else {
                false
            }
        };
        if handled {
            self.blink_visible = true;
            cx.notify();
            cx.stop_propagation();
        }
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
        let bounds = self.bounds.get();
        if bounds.size.width > Pixels::ZERO || bounds.size.height > Pixels::ZERO {
            self.model.set_viewport_size(bounds.size);
        }
        self.model.set_scale_factor(window.scale_factor());
        let cursor_visible = self.blink_visible || cx.reduce_motion();
        let focused = self.focus_handle.is_focused(window);
        let inputs = RenderInputs {
            core: self.model.core_state(),
            cursor_visible,
            focused,
        };
        let bounds_cell = self.bounds.clone();

        let canvas = canvas(
            move |bounds, window, _cx| {
                bounds_cell.set(bounds);
                prepare_frame(bounds, &inputs, window)
            },
            paint_frame,
        )
        .size_full();

        div()
            .id("vitagene-genome-editor-viewport")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(canvas)
    }
}

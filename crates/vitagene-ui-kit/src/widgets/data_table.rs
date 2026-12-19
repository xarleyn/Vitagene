//! Reusable presentation-only [`DataTable`] widget over `uniform_list` (VIT-186).
//!
//! `DataTable` is a controlled presentation layer: the caller owns row data,
//! sorting, selection and highlights and passes them in on every render. Only
//! presentation state that must survive frames (the virtual list scroll handle
//! and per-header focus handles) lives inside the widget, keyed by the table
//! `id` via `Window::use_keyed_state`. Give every table in a window a unique,
//! stable `id`.
//!
//! Virtualization is delegated to GPUI's `uniform_list`: the header row stays
//! outside the scroll body and the row builder is invoked only for the visible
//! range (plus one measuring call), never for the whole data set. This makes
//! 10,000-row tables render with a bounded number of rows built per frame.
//!
//! The root element uses the active [`Theme`] only (no hardcoded token colors).
//! Give the table a bounded height through [`Styled`] (for example
//! `.h(px(320.0))`, or `.flex_1().min_h_0()` inside a bounded flex parent),
//! otherwise `uniform_list` has no viewport to virtualize against.
//!
//! Sorting is controlled: pass [`DataTable::sort`] with the active
//! [`SortState`] and a [`DataTable::on_sort`] callback. Clicking or activating
//! (Enter/Space is mapped by GPUI to the focused element's click handler) a
//! sortable header emits the column index and the next direction (toggled for
//! the active column, `default_sort_direction` for a new column).
//! Numeric/right-aligned columns automatically use the theme monospace family
//! and right alignment.
//!
//! Row backgrounds follow design tokens v0: zebra rows alternate `panel` and
//! `panel_alt`, the selected row uses `selection` with a `cyan` accent strip,
//! and optional [`RowTone`] highlights use semantic `StatusTone` colors (no
//! rank gold/silver/bronze palette is introduced here). Each row exposes
//! `Role::Row`, each header `Role::ColumnHeader`; sortable headers are
//! keyboard focusable with a visible focus ring and sort state in their
//! accessible label. Row action slots are rendered on the right side and stop
//! click propagation so action buttons do not also trigger row clicks.
//!
//! Example:
//!
//! ```ignore
//! let table = DataTable::new(
//!     "leaderboard",
//!     [
//!         ColumnDef::new("Cell").width(px(160.0)).sortable(true),
//!         ColumnDef::new("Score").right_aligned().width(px(96.0)).sortable(true),
//!     ],
//!     rows.len(),
//!     move |index, _window, _cx| {
//!         let row = rows[index];
//!         DataTableRow::new([
//!             DataTableCell::text(format!("Cell #{}", row.cell_id)),
//!             DataTableCell::text(format!("{:.2}", row.score)),
//!         ])
//!     },
//! )
//! .sort(self.sort)
//! .on_sort(cx.listener(|this, column, direction, _window, cx| {
//!     this.set_sort(column, direction, cx);
//! }))
//! .on_range_built(move |range| *visible_range.borrow_mut() = Some(range))
//! .h(px(320.0));
//! ```

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, FocusHandle, FontWeight, Hsla, IntoElement, Pixels, RenderOnce,
    Role, SharedString, StyleRefinement, Styled, UniformListScrollHandle, Window, div, px,
    uniform_list,
};

use crate::theme::{ActiveTheme, StatusTone, Theme};

/// Default fixed row height in logical pixels (at least the 24 px hit area).
pub const DEFAULT_ROW_HEIGHT_PX: f32 = 28.0;
/// Default header row height in logical pixels (at least the 24 px hit area).
pub const DEFAULT_HEADER_HEIGHT_PX: f32 = 32.0;
/// Default column width in logical pixels.
pub const DEFAULT_COLUMN_WIDTH_PX: f32 = 120.0;

/// Width of the left accent strip used for selection/tone highlights.
const ACCENT_STRIP_WIDTH_PX: f32 = 2.0;
/// Alpha applied to a [`RowTone`] color for a highlighted row surface.
const ROW_TONE_TINT_OPACITY: f32 = 0.14;
/// Alpha applied to the `selection` token for the hover surface.
const HOVER_SELECTION_OPACITY: f32 = 0.55;

/// Horizontal alignment of a table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnAlignment {
    /// Left-aligned text (UI sans font).
    #[default]
    Left,
    /// Right-aligned numeric content (theme monospace font).
    Right,
}

/// Sort direction for a controlled table sort state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    /// Ascending (A → Z, low → high).
    #[default]
    Ascending,
    /// Descending (Z → A, high → low).
    Descending,
}

impl SortDirection {
    /// Return the opposite direction.
    pub const fn toggled(self) -> Self {
        match self {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        }
    }

    /// Non-color glyph shown next to an actively sorted header.
    pub const fn glyph(self) -> &'static str {
        match self {
            SortDirection::Ascending => "▲",
            SortDirection::Descending => "▼",
        }
    }

    /// Accessible word for the active sort direction.
    pub const fn aria_label(self) -> &'static str {
        match self {
            SortDirection::Ascending => "ascending",
            SortDirection::Descending => "descending",
        }
    }
}

/// Active sort column and direction, supplied by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortState {
    /// Zero-based column index.
    pub column: usize,
    /// Active direction for that column.
    pub direction: SortDirection,
}

impl SortState {
    /// Construct a controlled sort state.
    pub const fn new(column: usize, direction: SortDirection) -> Self {
        Self { column, direction }
    }
}

/// Definition of one presentation column.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    /// Visible column label (also used in accessible names).
    pub label: SharedString,
    /// Horizontal alignment (right alignment implies monospace rendering).
    pub alignment: ColumnAlignment,
    /// Fixed column width in logical pixels.
    pub width: Pixels,
    /// Whether clicking/keyboard-activating the header emits `on_sort`.
    pub sortable: bool,
}

impl ColumnDef {
    /// Create a left-aligned, non-sortable column with the default width.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            alignment: ColumnAlignment::Left,
            width: px(DEFAULT_COLUMN_WIDTH_PX),
            sortable: false,
        }
    }

    /// Set the column alignment.
    pub fn alignment(mut self, alignment: ColumnAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Mark the column as a right-aligned numeric column.
    pub fn right_aligned(mut self) -> Self {
        self.alignment = ColumnAlignment::Right;
        self
    }

    /// Set the fixed column width.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Set whether the header is sortable.
    pub fn sortable(mut self, sortable: bool) -> Self {
        self.sortable = sortable;
        self
    }

    /// Resolve the cell text styling for this column.
    pub fn text_style(&self, theme: &Theme) -> CellTextStyle {
        cell_text_style(self, theme)
    }
}

/// Resolved text styling for a column's header and body cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellTextStyle {
    /// Column alignment.
    pub alignment: ColumnAlignment,
    /// Whether the cell uses monospace tabular rendering.
    pub mono: bool,
    /// Font family to apply (the theme monospace family for right columns).
    pub font_family: Option<&'static str>,
}

/// Resolve alignment and monospace styling for a column from the active theme.
pub fn cell_text_style(column: &ColumnDef, theme: &Theme) -> CellTextStyle {
    match column.alignment {
        ColumnAlignment::Left => CellTextStyle {
            alignment: ColumnAlignment::Left,
            mono: false,
            font_family: None,
        },
        ColumnAlignment::Right => CellTextStyle {
            alignment: ColumnAlignment::Right,
            mono: true,
            font_family: Some(theme.typography.mono_family),
        },
    }
}

/// Semantic accent tone for highlighted rows (for example top rows).
///
/// Tones map to `Theme::colors.status(StatusTone)`; there is no separate
/// rank/gold palette. Color is not the only carrier of meaning: callers are
/// still responsible for any visible rank/text/glyph in their cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowTone {
    /// Informational accent (`cyan`).
    Info,
    /// Positive accent (`teal`).
    Positive,
    /// Warning accent (`amber`).
    Warning,
    /// Critical/selection accent (`magenta`).
    Critical,
}

impl RowTone {
    /// Map to the semantic [`StatusTone`] token group.
    pub const fn status_tone(self) -> StatusTone {
        match self {
            RowTone::Info => StatusTone::Info,
            RowTone::Positive => StatusTone::Positive,
            RowTone::Warning => StatusTone::Warning,
            RowTone::Critical => StatusTone::Critical,
        }
    }

    /// Resolve the tone color from the active theme.
    pub fn color(self, theme: &Theme) -> Hsla {
        theme.colors.status(self.status_tone())
    }
}

/// Resolved colors for one table row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowVisual {
    /// Row background (zebra, selection or tinted highlight).
    pub background: Hsla,
    /// Left accent strip color (selection cyan, row tone or divider line).
    pub accent: Hsla,
    /// Primary row text color.
    pub text: Hsla,
    /// Row background while hovered.
    pub hover_background: Hsla,
}

/// Resolve row colors from design tokens only.
///
/// Even rows use `panel`, odd rows use `panel_alt`. A selected row uses the
/// `selection` surface with a `cyan` accent. An unselected row with a tone uses
/// a subtle tint of that tone's semantic color plus a solid accent strip.
pub fn row_visual(
    theme: &Theme,
    row_index: usize,
    selected: bool,
    tone: Option<RowTone>,
) -> RowVisual {
    let zebra = if row_index.is_multiple_of(2) {
        theme.colors.panel
    } else {
        theme.colors.panel_alt
    };
    let tone_color = tone.map(|tone| tone.color(theme));
    let background = if selected {
        theme.colors.selection
    } else if let Some(color) = tone_color {
        color.opacity(ROW_TONE_TINT_OPACITY)
    } else {
        zebra
    };
    let accent = if selected {
        theme.colors.cyan
    } else {
        tone_color.unwrap_or(theme.colors.line)
    };
    let hover_background = if selected {
        theme.colors.selection
    } else {
        theme.colors.selection.opacity(HOVER_SELECTION_OPACITY)
    };
    RowVisual {
        background,
        accent,
        text: theme.colors.text,
        hover_background,
    }
}

/// Content of one cell: plain text (theme-styled by alignment) or a custom
/// element for badges, previews and interactive controls.
pub enum DataTableCell {
    /// Plain text cell; right-aligned columns render it with monospace.
    Text(SharedString),
    /// Custom element cell; the caller owns its inner layout and accessibility.
    Element(AnyElement),
}

impl DataTableCell {
    /// Create a text cell.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self::Text(text.into())
    }

    /// Create a custom element cell.
    pub fn element(element: impl IntoElement) -> Self {
        Self::Element(element.into_any_element())
    }
}

impl From<&'static str> for DataTableCell {
    fn from(value: &'static str) -> Self {
        Self::Text(value.into())
    }
}

impl From<String> for DataTableCell {
    fn from(value: String) -> Self {
        Self::Text(value.into())
    }
}

impl From<SharedString> for DataTableCell {
    fn from(value: SharedString) -> Self {
        Self::Text(value)
    }
}

impl From<AnyElement> for DataTableCell {
    fn from(value: AnyElement) -> Self {
        Self::Element(value)
    }
}

/// One row returned by the virtualized row builder.
pub struct DataTableRow {
    cells: Vec<DataTableCell>,
    aria_label: Option<SharedString>,
}

impl DataTableRow {
    /// Create a row from cells (aligned by position with [`ColumnDef`]s).
    pub fn new(cells: impl IntoIterator<Item = DataTableCell>) -> Self {
        Self {
            cells: cells.into_iter().collect(),
            aria_label: None,
        }
    }

    /// Override the accessible row label. By default text cells are joined
    /// with `", "` (or `"Row N"` when there are no text cells).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Access the row's cells.
    pub fn cells(&self) -> &[DataTableCell] {
        &self.cells
    }

    fn accessible_label(&self, row_index: usize) -> SharedString {
        if let Some(label) = &self.aria_label {
            return label.clone();
        }
        let text_parts: Vec<&str> = self
            .cells
            .iter()
            .filter_map(|cell| match cell {
                DataTableCell::Text(text) => Some(text.as_ref()),
                DataTableCell::Element(_) => None,
            })
            .collect();
        if text_parts.is_empty() {
            SharedString::from(format!("Row {}", row_index + 1))
        } else {
            SharedString::from(text_parts.join(", "))
        }
    }
}

impl From<Vec<DataTableCell>> for DataTableRow {
    fn from(cells: Vec<DataTableCell>) -> Self {
        Self::new(cells)
    }
}

impl<const N: usize> From<[DataTableCell; N]> for DataTableRow {
    fn from(cells: [DataTableCell; N]) -> Self {
        Self::new(cells)
    }
}

/// Callback invoked when a sortable header is clicked or activated via
/// Enter/Space with `(column_index, next_direction)`.
pub type SortCallback = Rc<dyn Fn(usize, SortDirection, &mut Window, &mut App) + 'static>;
/// Virtualized row builder invoked for each visible row index.
pub type RowBuilder = Rc<dyn Fn(usize, &mut Window, &mut App) -> DataTableRow + 'static>;
/// Optional highlight callback returning a semantic tone per row index.
pub type HighlightRowCallback = Rc<dyn Fn(usize) -> Option<RowTone> + 'static>;
/// Optional right-side row actions builder invoked per visible row.
pub type RowActionBuilder = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement + 'static>;
/// Optional row activation callback invoked on row click.
pub type RowClickCallback = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;
/// Optional observer called whenever `uniform_list` builds a row range.
pub type VisibleRangeCallback = Rc<dyn Fn(Range<usize>) + 'static>;

/// Presentation state persisted per table id across frames.
struct DataTableViewState {
    scroll_handle: UniformListScrollHandle,
    header_focus: Vec<FocusHandle>,
}

/// Reusable, controlled, virtualized data table over `uniform_list`.
///
/// See the module-level documentation for the controlled API and height
/// requirements.
#[derive(IntoElement)]
pub struct DataTable {
    id: SharedString,
    columns: Vec<ColumnDef>,
    row_count: usize,
    row_builder: RowBuilder,
    row_height: Pixels,
    header_height: Pixels,
    sort: Option<SortState>,
    default_sort_direction: SortDirection,
    on_sort: Option<SortCallback>,
    selected_row: Option<usize>,
    highlight_row: Option<HighlightRowCallback>,
    row_actions: Option<RowActionBuilder>,
    on_row_click: Option<RowClickCallback>,
    on_range_built: Option<VisibleRangeCallback>,
    scroll_handle: Option<UniformListScrollHandle>,
    aria_label: SharedString,
    empty_message: SharedString,
    style: StyleRefinement,
}

impl DataTable {
    /// Create a controlled table.
    ///
    /// `row_builder` runs only for rows built by `uniform_list` (the visible
    /// range plus a measuring call) and returns either a [`DataTableRow`] or
    /// anything convertible to it (for example `Vec<DataTableCell>`).
    pub fn new<R>(
        id: impl Into<SharedString>,
        columns: impl IntoIterator<Item = ColumnDef>,
        row_count: usize,
        row_builder: impl Fn(usize, &mut Window, &mut App) -> R + 'static,
    ) -> Self
    where
        R: Into<DataTableRow>,
    {
        let row_builder: RowBuilder =
            Rc::new(move |index, window, cx| row_builder(index, window, cx).into());
        Self {
            id: id.into(),
            columns: columns.into_iter().collect(),
            row_count,
            row_builder,
            row_height: px(DEFAULT_ROW_HEIGHT_PX),
            header_height: px(DEFAULT_HEADER_HEIGHT_PX),
            sort: None,
            default_sort_direction: SortDirection::Ascending,
            on_sort: None,
            selected_row: None,
            highlight_row: None,
            row_actions: None,
            on_row_click: None,
            on_range_built: None,
            scroll_handle: None,
            aria_label: SharedString::from("Data table"),
            empty_message: SharedString::from("No rows"),
            style: StyleRefinement::default(),
        }
    }

    /// Set the fixed row height (clamped up to the theme's minimum hit area).
    pub fn row_height(mut self, height: Pixels) -> Self {
        self.row_height = height;
        self
    }

    /// Set the header height (clamped up to the theme's minimum hit area).
    pub fn header_height(mut self, height: Pixels) -> Self {
        self.header_height = height;
        self
    }

    /// Set the controlled active sort state.
    pub fn sort(mut self, sort: Option<SortState>) -> Self {
        self.sort = sort;
        self
    }

    /// Direction emitted when clicking a sortable column that is not the
    /// active sort column (defaults to [`SortDirection::Ascending`]).
    pub fn default_sort_direction(mut self, direction: SortDirection) -> Self {
        self.default_sort_direction = direction;
        self
    }

    /// Handle sort requests from sortable headers.
    pub fn on_sort(
        mut self,
        handler: impl Fn(usize, SortDirection, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_sort = Some(Rc::new(handler));
        self
    }

    /// Set the controlled selected row index.
    pub fn selected_row(mut self, selected_row: Option<usize>) -> Self {
        self.selected_row = selected_row;
        self
    }

    /// Optional per-row semantic tone highlight (selected row still wins the
    /// selection surface; the tone provides the accent/tint for other rows).
    pub fn highlight_row(mut self, highlight: impl Fn(usize) -> Option<RowTone> + 'static) -> Self {
        self.highlight_row = Some(Rc::new(highlight));
        self
    }

    /// Optional right-side row actions slot, built per visible row.
    pub fn row_actions<E>(
        mut self,
        builder: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
    ) -> Self
    where
        E: IntoElement + 'static,
    {
        self.row_actions = Some(Rc::new(move |index, window, cx| {
            builder(index, window, cx).into_any_element()
        }));
        self
    }

    /// Optional row activation callback (clicking a row body).
    pub fn on_row_click(
        mut self,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_row_click = Some(Rc::new(handler));
        self
    }

    /// Observe the row ranges built by `uniform_list` (useful for visible-range
    /// indicators and virtualization tests).
    pub fn on_range_built(mut self, observer: impl Fn(Range<usize>) + 'static) -> Self {
        self.on_range_built = Some(Rc::new(observer));
        self
    }

    /// Supply a host-owned scroll handle (for example to call
    /// `scroll_to_item`). If omitted, the table keeps its own handle keyed by
    /// `id`.
    pub fn scroll_handle(mut self, scroll_handle: UniformListScrollHandle) -> Self {
        self.scroll_handle = Some(scroll_handle);
        self
    }

    /// Set the accessible table label (defaults to `"Data table"`).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = label.into();
        self
    }

    /// Set the message rendered when `row_count == 0` (defaults to `"No rows"`).
    pub fn empty_message(mut self, message: impl Into<SharedString>) -> Self {
        self.empty_message = message.into();
        self
    }
}

impl Styled for DataTable {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

fn clamp_to_min_hit_area(height: Pixels, min_hit_area: Pixels) -> Pixels {
    if height < min_hit_area {
        min_hit_area
    } else {
        height
    }
}

struct RowRenderArgs<'a> {
    theme: &'a Theme,
    columns: &'a [ColumnDef],
    row_index: usize,
    row: DataTableRow,
    row_height: Pixels,
    row_name: &'a SharedString,
    row_actions_name: &'a SharedString,
    debug_id: &'a SharedString,
    selected: bool,
    tone: Option<RowTone>,
    actions: Option<AnyElement>,
    on_row_click: Option<RowClickCallback>,
}

fn render_data_row(args: RowRenderArgs<'_>) -> AnyElement {
    let RowRenderArgs {
        theme,
        columns,
        row_index,
        row,
        row_height,
        row_name,
        row_actions_name,
        debug_id,
        selected,
        tone,
        actions,
        on_row_click,
    } = args;
    let visual = row_visual(theme, row_index, selected, tone);
    let label = row.accessible_label(row_index);
    let mut cells = row.cells.into_iter();
    let mut element = div()
        .id((row_name.clone(), row_index))
        .debug_selector({
            let debug_id = debug_id.clone();
            move || format!("{debug_id}-row-{row_index}")
        })
        .role(Role::Row)
        .aria_label(label)
        .aria_row_index(row_index)
        .aria_selected(selected)
        .w_full()
        .h(row_height)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .border_b_1()
        .border_color(theme.colors.line)
        .bg(visual.background)
        .hover(|style| style.bg(visual.hover_background))
        .text_color(visual.text)
        .text_size(theme.typography.ui_sm)
        .child(
            div()
                .w(px(ACCENT_STRIP_WIDTH_PX))
                .h_full()
                .flex_none()
                .bg(visual.accent),
        );
    for column in columns {
        let text_style = column.text_style(theme);
        let mut cell = div()
            .h_full()
            .w(column.width)
            .flex_none()
            .flex()
            .items_center()
            .px(theme.spacing.xs)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(if text_style.mono {
                theme.typography.mono_base
            } else {
                theme.typography.ui_sm
            });
        if let Some(font_family) = text_style.font_family {
            cell = cell.font_family(font_family);
        }
        if text_style.alignment == ColumnAlignment::Right {
            cell = cell.justify_end().text_right();
        }
        match cells.next() {
            Some(DataTableCell::Text(text)) => {
                cell = cell.child(div().min_w(px(0.0)).truncate().child(text));
            }
            Some(DataTableCell::Element(element)) => {
                cell = cell.child(element);
            }
            None => {}
        }
        element = element.child(cell);
    }
    if let Some(actions) = actions {
        element = element.child(
            div()
                .id((row_actions_name.clone(), row_index))
                .flex_none()
                .h_full()
                .min_w(theme.min_hit_area)
                .flex()
                .items_center()
                .justify_end()
                .gap(theme.spacing.xs)
                .px(theme.spacing.xs)
                .on_click(|_event: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                })
                .child(actions),
        );
    }
    if let Some(on_row_click) = on_row_click {
        element = element.on_click(move |_event: &ClickEvent, window, cx| {
            on_row_click.as_ref()(row_index, window, cx);
        });
    }
    element.into_any_element()
}

impl RenderOnce for DataTable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let DataTable {
            id,
            columns,
            row_count,
            row_builder,
            row_height,
            header_height,
            sort,
            default_sort_direction,
            on_sort,
            selected_row,
            highlight_row,
            row_actions,
            on_row_click,
            on_range_built,
            scroll_handle,
            aria_label,
            empty_message,
            style,
        } = self;

        let state = window.use_keyed_state(
            SharedString::from(format!("{id}::data-table-state")),
            cx,
            |_window, _cx| DataTableViewState {
                scroll_handle: UniformListScrollHandle::new(),
                header_focus: Vec::new(),
            },
        );
        let missing_handles = {
            let state_ref = state.read(cx);
            columns.len().saturating_sub(state_ref.header_focus.len())
        };
        if missing_handles > 0 {
            let new_handles: Vec<FocusHandle> =
                (0..missing_handles).map(|_| cx.focus_handle()).collect();
            state.update(cx, |state, _cx| {
                state.header_focus.extend(new_handles);
            });
        }
        let header_focus = state.read(cx).header_focus.clone();
        let scroll_handle = scroll_handle.unwrap_or_else(|| state.read(cx).scroll_handle.clone());

        let row_height = clamp_to_min_hit_area(row_height, theme.min_hit_area);
        let header_height = clamp_to_min_hit_area(header_height, theme.min_hit_area);
        let columns: Rc<[ColumnDef]> = Rc::from(columns);

        let header_name: SharedString = format!("{id}-header").into();
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(header_height)
            .flex_none()
            .bg(theme.colors.panel_alt)
            .border_b_1()
            .border_color(theme.colors.line)
            .child(
                div()
                    .w(px(ACCENT_STRIP_WIDTH_PX))
                    .h_full()
                    .flex_none()
                    .bg(theme.colors.line),
            );
        for (index, column) in columns.iter().enumerate() {
            let label = column.label.clone();
            let active_sort =
                sort.and_then(|state| (state.column == index).then_some(state.direction));
            let active = active_sort.is_some();
            let sortable = column.sortable;
            let next_direction = match (sort, active_sort) {
                (Some(state), Some(direction)) if state.column == index => direction.toggled(),
                _ => default_sort_direction,
            };
            let text_style = column.text_style(&theme);
            let visible_label: SharedString = match active_sort {
                Some(direction) => format!("{label} {}", direction.glyph()).into(),
                None => label.clone(),
            };
            let cell_aria_label: SharedString = if sortable {
                match active_sort {
                    Some(direction) => {
                        format!("Sort by {label} ({})", direction.aria_label()).into()
                    }
                    None => format!("Sort by {label}").into(),
                }
            } else {
                label
            };
            let focus_handle = header_focus
                .get(index)
                .cloned()
                .unwrap_or_else(|| cx.focus_handle());
            let mut cell = div()
                .id((header_name.clone(), index))
                .debug_selector({
                    let debug_id = id.clone();
                    move || format!("{debug_id}-header-{index}")
                })
                .role(Role::ColumnHeader)
                .aria_label(cell_aria_label)
                .w(column.width)
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .px(theme.spacing.xs)
                .overflow_hidden()
                .whitespace_nowrap()
                .border(theme.focus_ring.width)
                .border_color(if active {
                    theme.colors.cyan.opacity(0.6)
                } else {
                    theme.colors.line.opacity(0.0)
                })
                .text_size(if text_style.mono {
                    theme.typography.mono_sm
                } else {
                    theme.typography.ui_sm
                })
                .font_weight(FontWeight::BOLD)
                .text_color(if active {
                    theme.colors.cyan
                } else {
                    theme.colors.muted
                });
            if let Some(font_family) = text_style.font_family {
                cell = cell.font_family(font_family);
            }
            if text_style.alignment == ColumnAlignment::Right {
                cell = cell.justify_end().text_right();
            }
            if sortable {
                let focus_for_click = focus_handle.clone();
                let on_sort_for_click = on_sort.clone();
                cell = cell
                    .track_focus(&focus_handle)
                    .cursor_pointer()
                    .aria_selected(active)
                    .aria_description("Activate to sort")
                    .hover(|style| {
                        style
                            .bg(theme.colors.selection.opacity(HOVER_SELECTION_OPACITY))
                            .border_color(theme.colors.line)
                    })
                    .focus(|style| {
                        style
                            .border_color(theme.focus_ring.color)
                            .bg(theme.colors.selection)
                            .text_color(theme.colors.text)
                    })
                    .on_click(move |_event: &ClickEvent, window, cx| {
                        focus_for_click.focus(window, cx);
                        if let Some(handler) = on_sort_for_click.as_ref() {
                            handler.as_ref()(index, next_direction, window, cx);
                        }
                    });
            }
            cell = cell.child(visible_label);
            header = header.child(cell);
        }

        let body: AnyElement = if row_count == 0 {
            div()
                .id(SharedString::from(format!("{id}-empty")))
                .role(Role::Status)
                .aria_label(empty_message.clone())
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .p(theme.spacing.md)
                .text_color(theme.colors.muted)
                .child(empty_message)
                .into_any_element()
        } else {
            let rows_id: SharedString = format!("{id}-rows").into();
            let row_name: SharedString = format!("{id}-row").into();
            let row_actions_name: SharedString = format!("{id}-row-actions").into();
            let debug_id = id.clone();
            let columns_for_rows = columns.clone();
            let on_range_built_for_rows = on_range_built;
            let row_builder_for_rows = row_builder;
            let highlight_row_for_rows = highlight_row;
            let row_actions_for_rows = row_actions;
            let on_row_click_for_rows = on_row_click;
            uniform_list(
                rows_id,
                row_count,
                move |range: Range<usize>, window: &mut Window, cx: &mut App| {
                    if let Some(observer) = on_range_built_for_rows.as_ref() {
                        observer.as_ref()(range.clone());
                    }
                    let mut rows = Vec::with_capacity(range.len());
                    for index in range {
                        let row = row_builder_for_rows.as_ref()(index, window, cx);
                        let tone = highlight_row_for_rows
                            .as_ref()
                            .and_then(|highlight| highlight.as_ref()(index));
                        let actions = row_actions_for_rows
                            .as_ref()
                            .map(|builder| builder.as_ref()(index, window, cx));
                        rows.push(render_data_row(RowRenderArgs {
                            theme: &theme,
                            columns: columns_for_rows.as_ref(),
                            row_index: index,
                            row,
                            row_height,
                            row_name: &row_name,
                            row_actions_name: &row_actions_name,
                            debug_id: &debug_id,
                            selected: selected_row == Some(index),
                            tone,
                            actions,
                            on_row_click: on_row_click_for_rows.clone(),
                        }));
                    }
                    rows
                },
            )
            .flex_1()
            .min_h_0()
            .w_full()
            .track_scroll(&scroll_handle)
            .into_any_element()
        };

        let mut root = div()
            .id(id.clone())
            .debug_selector({
                let debug_id = id.clone();
                move || format!("{debug_id}-table")
            })
            .role(Role::Table)
            .aria_label(aria_label)
            .aria_description(SharedString::from(format!("{row_count} rows")))
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel)
            .text_size(theme.typography.ui_sm)
            .text_color(theme.colors.text)
            .child(header)
            .child(body);
        root.style().refine(&style);
        root
    }
}

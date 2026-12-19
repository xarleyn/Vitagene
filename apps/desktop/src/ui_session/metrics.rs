#[allow(unused_imports)]
use super::*;

// Base design-token metrics at 100% UI scale. Tailwind-style GPUI helpers
// (`text_xs`, `p_3`, `gap_2`, ...) are rem-based and scale automatically once
// the window rem size is derived from `UiMetrics`; explicit pixel metrics go
// through `UiMetrics` methods or `UiMetrics::rem_units` so no renderer invents
// its own multiplier.
pub const BASE_REM_PX: f32 = 16.0;

pub const BASE_TOP_BAR_HEIGHT_PX: f32 = 46.0;

pub const BASE_STATUS_BAR_HEIGHT_PX: f32 = 26.0;

pub const BASE_LEFT_RAIL_WIDTH_PX: f32 = 52.0;

pub const BASE_RAIL_BUTTON_SIZE_PX: f32 = 30.0;

pub const BASE_DRAG_HANDLE_PX: f32 = 8.0;

pub const MIN_DRAG_HANDLE_PX: f32 = 6.0;

pub const BASE_LINE_HEIGHT_XS_PX: f32 = 16.0;

pub const BASE_METRIC_ROW_PADDING_Y_PX: f32 = 5.0;

pub const BASE_VIEWPORT_INSET_PX: f32 = 12.0;

pub const BASE_TIMELINE_CHART_MIN_PX: f32 = 6.0;

pub const BASE_TIMELINE_CHART_RANGE_PX: f32 = 62.0;

pub const BASE_STATE_DOT_PX: f32 = 6.0;

pub const BASE_SWATCH_PX: f32 = 10.0;

pub const BASE_ENERGY_BAR_PX: f32 = 5.0;

pub const BASE_FONT_XS_PX: f32 = 12.0;

pub const BASE_FONT_SM_PX: f32 = 14.0;

pub const BASE_FONT_BASE_PX: f32 = 16.0;

pub const BASE_FONT_LG_PX: f32 = 18.0;

/// Logical step used by keyboard and palette panel resize commands.
pub const RESIZE_STEP_LOGICAL_PX: f32 = 16.0;

/// Centralized scale helper for the whole desktop UI. `100%` maps to the
/// existing design-token sizes; `75%..=200%` is clamped before use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiMetrics {
    pub(super) percent: u16,
    pub(super) factor: f32,
}

impl UiMetrics {
    pub fn from_percent(percent: u16) -> Self {
        let percent = percent.clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT);
        Self {
            percent,
            factor: f32::from(percent) / 100.0,
        }
    }

    pub fn from_session(session: &UiSession) -> Self {
        Self::from_percent(session.visual.ui_scale_percent)
    }

    pub const fn percent(self) -> u16 {
        self.percent
    }

    pub const fn factor(self) -> f32 {
        self.factor
    }

    pub fn scaled(self, base_px: f32) -> f32 {
        base_px * self.factor
    }

    /// Converts a 100%-scale pixel metric into rem units for GPUI layout
    /// helpers; the window rem size (`rem_size_px`) applies the scale once.
    pub fn rem_units(base_px: f32) -> f32 {
        base_px / BASE_REM_PX
    }

    pub fn rem_size_px(self) -> f32 {
        self.scaled(BASE_REM_PX)
    }

    pub fn top_bar_height(self) -> f32 {
        self.scaled(BASE_TOP_BAR_HEIGHT_PX)
    }

    pub fn status_bar_height(self) -> f32 {
        self.scaled(BASE_STATUS_BAR_HEIGHT_PX)
    }

    pub fn left_rail_width(self) -> f32 {
        self.scaled(BASE_LEFT_RAIL_WIDTH_PX)
    }

    pub fn rail_button_size(self) -> f32 {
        self.scaled(BASE_RAIL_BUTTON_SIZE_PX)
    }

    pub fn drag_handle_thickness(self) -> f32 {
        self.scaled(BASE_DRAG_HANDLE_PX).max(MIN_DRAG_HANDLE_PX)
    }

    pub fn line_height_xs(self) -> f32 {
        self.scaled(BASE_LINE_HEIGHT_XS_PX)
    }

    pub fn metric_row_padding_y(self) -> f32 {
        self.scaled(BASE_METRIC_ROW_PADDING_Y_PX)
    }

    pub fn viewport_inset(self) -> f32 {
        self.scaled(BASE_VIEWPORT_INSET_PX)
    }

    pub fn timeline_chart_min_height(self) -> f32 {
        self.scaled(BASE_TIMELINE_CHART_MIN_PX)
    }

    pub fn timeline_chart_range_height(self) -> f32 {
        self.scaled(BASE_TIMELINE_CHART_RANGE_PX)
    }

    pub fn state_dot_size(self) -> f32 {
        self.scaled(BASE_STATE_DOT_PX)
    }

    pub fn swatch_size(self) -> f32 {
        self.scaled(BASE_SWATCH_PX)
    }

    pub fn energy_bar_height(self) -> f32 {
        self.scaled(BASE_ENERGY_BAR_PX)
    }

    pub fn font_xs(self) -> f32 {
        self.scaled(BASE_FONT_XS_PX)
    }

    pub fn font_sm(self) -> f32 {
        self.scaled(BASE_FONT_SM_PX)
    }

    pub fn font_base(self) -> f32 {
        self.scaled(BASE_FONT_BASE_PX)
    }

    pub fn font_lg(self) -> f32 {
        self.scaled(BASE_FONT_LG_PX)
    }

    /// Accessibility minimum hit area never shrinks below the 24px token.
    pub fn min_hit_area(self) -> f32 {
        self.scaled(MIN_HIT_AREA_PX).max(MIN_HIT_AREA_PX)
    }

    pub const fn resize_step_logical(self) -> f32 {
        RESIZE_STEP_LOGICAL_PX
    }
}

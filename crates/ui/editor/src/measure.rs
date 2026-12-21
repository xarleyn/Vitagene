//! Pixel measurement abstraction for hit-testing and the GPUI-backed implementation.

use std::sync::Arc;

use gpui::{
    Font, FontStyle, FontWeight, Hsla, LineLayout, Pixels, SharedString, TextRun, WindowTextSystem,
    px,
};

/// Measures display text in logical pixels.
///
/// The GPUI viewport uses [`GpuiTextMeasurer`], backed by
/// `WindowTextSystem::layout_line`, so hit-testing shares real shaped metrics
/// with painting instead of assuming a character width. Headless model tests
/// and tools can use [`FixedAdvanceMeasurer`].
pub trait EditorTextMeasurer {
    /// Width of `text` in logical pixels.
    fn measure_width(&self, text: &str, font_size: Pixels) -> Pixels;

    /// X offset of a UTF-8 byte index in `text` (clamped to a char boundary).
    fn x_for_display_offset(&self, text: &str, display_offset: usize, font_size: Pixels) -> Pixels;

    /// UTF-8 byte index in `text` closest to logical pixel `x`.
    fn display_offset_for_x(&self, text: &str, x: Pixels, font_size: Pixels) -> usize;
}

/// Real GPUI shaped-text measurer over a window's text system.
pub struct GpuiTextMeasurer<'a> {
    text_system: &'a WindowTextSystem,
    font_family: SharedString,
}

impl<'a> GpuiTextMeasurer<'a> {
    /// Create a measurer for a font family using the window text system.
    pub fn new(text_system: &'a WindowTextSystem, font_family: impl Into<SharedString>) -> Self {
        Self {
            text_system,
            font_family: font_family.into(),
        }
    }

    pub(crate) fn layout_line(&self, text: &str, font_size: Pixels) -> Arc<LineLayout> {
        let run = TextRun {
            len: text.len(),
            font: Font {
                family: self.font_family.clone(),
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
                ..Default::default()
            },
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.text_system
            .layout_line(SharedString::from(text.to_owned()), font_size, &[run], None)
    }
}

impl EditorTextMeasurer for GpuiTextMeasurer<'_> {
    fn measure_width(&self, text: &str, font_size: Pixels) -> Pixels {
        self.layout_line(text, font_size).width
    }

    fn x_for_display_offset(&self, text: &str, display_offset: usize, font_size: Pixels) -> Pixels {
        let offset = floor_char_boundary(text, display_offset.min(text.len()));
        self.layout_line(text, font_size).x_for_index(offset)
    }

    fn display_offset_for_x(&self, text: &str, x: Pixels, font_size: Pixels) -> usize {
        let layout = self.layout_line(text, font_size);
        let x = x.max(px(0.0));
        layout.closest_index_for_x(x)
    }
}

/// Deterministic fixed-advance measurer (one Unicode scalar = one cell).
///
/// Intended for headless model tests, tools and documentation examples; the
/// GPUI widget itself always uses [`GpuiTextMeasurer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedAdvanceMeasurer {
    advance: Pixels,
}

impl FixedAdvanceMeasurer {
    /// Create a measurer with a fixed per-scalar cell width.
    pub fn new(advance: Pixels) -> Self {
        Self { advance }
    }

    /// Configured cell width.
    pub fn advance(&self) -> Pixels {
        self.advance
    }
}

impl EditorTextMeasurer for FixedAdvanceMeasurer {
    fn measure_width(&self, text: &str, _font_size: Pixels) -> Pixels {
        self.advance * text.chars().count() as f32
    }

    fn x_for_display_offset(
        &self,
        text: &str,
        display_offset: usize,
        _font_size: Pixels,
    ) -> Pixels {
        let offset = floor_char_boundary(text, display_offset.min(text.len()));
        let columns = text[..offset].chars().count();
        self.advance * columns as f32
    }

    fn display_offset_for_x(&self, text: &str, x: Pixels, _font_size: Pixels) -> usize {
        let advance = self.advance.as_f32().max(1.0e-6);
        let columns = (x.as_f32().max(0.0) / advance).round() as usize;
        text.char_indices()
            .nth(columns)
            .map(|(byte_index, _)| byte_index)
            .unwrap_or(text.len())
    }
}

pub(crate) fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub(crate) fn ceil_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

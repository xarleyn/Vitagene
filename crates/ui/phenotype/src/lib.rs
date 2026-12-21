//! GPUI presentation layer for deterministic phenotype preview portraits
//! (VIT-141).
//!
//! This crate is the only new UI crate for previews: it depends on `gpui` and
//! the headless `vitagene-render` crate, owns no simulation state and never
//! touches the world, RNG or `state_hash` (see `AGENTS.md`, ADR-0001). The
//! rendering, sanitization, cache keys and accessibility text live in
//! `vitagene-render`; this crate converts cached RGBA rasters to GPUI
//! `Image` assets and exposes an accessible `Role::Image` widget for the
//! Inspector, Genome Lab and VIT-142 Leaderboard UI.
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    Context, Image, ImageFormat, IntoElement, Render, SharedString, Window, div, img, px, rgb,
};
use vitagene_render::{
    PREVIEW_DEFAULT_CACHE_CAPACITY, PhenotypeVisual, PreviewAtlas, PreviewCacheStats,
    PreviewDescription, PreviewKey, PreviewLayout, PreviewRaster, PreviewTheme, describe_preview,
    sanitize_preview_size,
};

/// UI-local image cache + atlas for phenotype previews.
///
/// Rasters are rendered/cached in `vitagene-render::PreviewAtlas`; PNG bytes
/// and GPUI `Image` handles are additionally cached by [`PreviewKey`] so
/// repeated frames only clone `Arc<Image>` and never re-encode PNG or
/// re-render pixels.
#[derive(Debug)]
pub struct PhenotypePreviewModel {
    atlas: PreviewAtlas,
    images: HashMap<PreviewKey, Arc<Image>>,
    capacity: usize,
}

impl Default for PhenotypePreviewModel {
    fn default() -> Self {
        Self::new(PREVIEW_DEFAULT_CACHE_CAPACITY)
    }
}

impl PhenotypePreviewModel {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            atlas: PreviewAtlas::new(capacity),
            images: HashMap::new(),
            capacity,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn atlas(&self) -> &PreviewAtlas {
        &self.atlas
    }

    pub fn atlas_mut(&mut self) -> &mut PreviewAtlas {
        &mut self.atlas
    }

    pub fn stats(&self) -> PreviewCacheStats {
        self.atlas.stats()
    }

    pub fn cached_images(&self) -> usize {
        self.images.len()
    }

    pub fn clear(&mut self) {
        self.atlas.cache_mut().clear();
        self.images.clear();
    }

    fn store_image(&mut self, key: PreviewKey, png: Vec<u8>) -> Arc<Image> {
        if self.images.len() >= self.capacity {
            let atlas = &self.atlas;
            self.images
                .retain(|cached_key, _| atlas.contains(cached_key));
            if self.images.len() >= self.capacity {
                self.images.clear();
            }
        }
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, png));
        self.images.insert(key, Arc::clone(&image));
        image
    }

    /// Resolve a GPUI image for a phenotype portrait.
    ///
    /// An image-cache hit touches the atlas LRU/stats and returns an
    /// `Arc<Image>` clone with no raster, PNG or host request.
    pub fn image_for_visual(
        &mut self,
        visual: &PhenotypeVisual,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Arc<Image> {
        let key = PreviewKey::from_visual(visual, size_px, theme);
        if let Some(image) = self.images.get(&key) {
            if self.atlas.contains(&key) {
                let _ = self.atlas.get(&key);
            }
            return Arc::clone(image);
        }
        let png = {
            let raster = self.atlas.get_or_render(visual, size_px, theme);
            raster.to_png()
        };
        self.store_image(key, png)
    }

    /// Resolve a GPUI image from optional phenotype data; `None` uses the
    /// neutral default portrait.
    pub fn image_for_optional(
        &mut self,
        visual: Option<&PhenotypeVisual>,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Arc<Image> {
        let default_visual = PhenotypeVisual::default();
        let resolved = visual.unwrap_or(&default_visual);
        self.image_for_visual(resolved, size_px, theme)
    }

    /// Resolve a GPUI image for an already-rendered atlas raster (e.g. a
    /// leaderboard batch result) without re-rendering pixels.
    pub fn image_for_raster(&mut self, raster: &PreviewRaster) -> Arc<Image> {
        let key = raster.key.sanitized();
        if let Some(image) = self.images.get(&key) {
            if self.atlas.contains(&key) {
                let _ = self.atlas.get(&key);
            }
            return Arc::clone(image);
        }
        let png = raster.to_png();
        self.store_image(key, png)
    }
}

/// Accessible GPUI widget rendering one deterministic phenotype preview.
///
/// The element exposes `Role::Image`, `aria_label` and `aria_description`
/// derived from the actual phenotype fields; the visible optional caption
/// shows the non-colour shape glyph and label.
pub struct PhenotypePreview {
    model: PhenotypePreviewModel,
    visual: Option<PhenotypeVisual>,
    size_px: u16,
    theme: PreviewTheme,
    show_label: bool,
    element_id: SharedString,
    description: PreviewDescription,
    aria_label: SharedString,
    aria_description: SharedString,
    caption: SharedString,
}

impl PhenotypePreview {
    pub fn new(visual: PhenotypeVisual, size_px: u16, theme: PreviewTheme) -> Self {
        Self::from_optional(Some(visual), size_px, theme)
    }

    pub fn from_optional(
        visual: Option<PhenotypeVisual>,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Self {
        Self::from_layout_and_optional(
            PreviewLayout {
                size_px,
                gap_px: vitagene_render::PREVIEW_DEFAULT_GAP_PX,
                theme,
                show_label: false,
            },
            visual,
        )
    }

    pub fn from_layout(layout: PreviewLayout, visual: PhenotypeVisual) -> Self {
        Self::from_layout_and_optional(layout, Some(visual))
    }

    pub fn from_layout_and_optional(
        layout: PreviewLayout,
        visual: Option<PhenotypeVisual>,
    ) -> Self {
        let layout = layout.sanitized();
        let mut preview = Self {
            model: PhenotypePreviewModel::default(),
            visual,
            size_px: layout.size_px,
            theme: layout.theme,
            show_label: layout.show_label,
            element_id: SharedString::from("vitagene-phenotype-preview"),
            description: describe_preview(visual.as_ref(), layout.size_px, layout.theme),
            aria_label: SharedString::default(),
            aria_description: SharedString::default(),
            caption: SharedString::default(),
        };
        preview.refresh_strings();
        preview
    }

    pub fn with_model(mut self, model: PhenotypePreviewModel) -> Self {
        self.model = model;
        self
    }

    pub fn with_element_id(mut self, element_id: impl Into<SharedString>) -> Self {
        self.element_id = element_id.into();
        self
    }

    pub fn with_label(mut self, show_label: bool) -> Self {
        self.show_label = show_label;
        self
    }

    fn refresh_strings(&mut self) {
        self.description = describe_preview(self.visual.as_ref(), self.size_px, self.theme);
        self.aria_label = SharedString::from(self.description.aria_label.clone());
        self.aria_description = SharedString::from(self.description.alt_text.clone());
        self.caption = SharedString::from(format!(
            "{} {}",
            self.description.shape_glyph, self.description.shape_label
        ));
    }

    pub fn visual(&self) -> Option<PhenotypeVisual> {
        self.visual
    }

    pub fn size_px(&self) -> u16 {
        self.size_px
    }

    pub fn theme(&self) -> PreviewTheme {
        self.theme
    }

    pub fn show_label(&self) -> bool {
        self.show_label
    }

    pub fn layout(&self) -> PreviewLayout {
        PreviewLayout {
            size_px: self.size_px,
            gap_px: vitagene_render::PREVIEW_DEFAULT_GAP_PX,
            theme: self.theme,
            show_label: self.show_label,
        }
    }

    pub fn description(&self) -> &PreviewDescription {
        &self.description
    }

    pub fn model(&self) -> &PhenotypePreviewModel {
        &self.model
    }

    pub fn model_mut(&mut self) -> &mut PhenotypePreviewModel {
        &mut self.model
    }

    pub fn image(&mut self) -> Arc<Image> {
        self.model
            .image_for_optional(self.visual.as_ref(), self.size_px, self.theme)
    }

    pub fn set_visual(&mut self, visual: Option<PhenotypeVisual>, cx: &mut Context<Self>) {
        self.visual = visual;
        self.refresh_strings();
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: PreviewTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.refresh_strings();
        cx.notify();
    }

    pub fn set_size_px(&mut self, size_px: u16, cx: &mut Context<Self>) {
        self.size_px = sanitize_preview_size(size_px);
        self.refresh_strings();
        cx.notify();
    }

    pub fn set_layout(&mut self, layout: PreviewLayout, cx: &mut Context<Self>) {
        let layout = layout.sanitized();
        self.size_px = layout.size_px;
        self.theme = layout.theme;
        self.show_label = layout.show_label;
        self.refresh_strings();
        cx.notify();
    }

    fn image_element(&mut self) -> impl IntoElement {
        let size = f32::from(self.size_px);
        let image = self.image();
        div()
            .id((self.element_id.clone(), usize::from(self.size_px)))
            .role(gpui::Role::Image)
            .aria_label(self.aria_label.clone())
            .aria_description(self.aria_description.clone())
            .w(px(size))
            .h(px(size))
            .child(img(image).w(px(size)).h(px(size)))
    }
}

impl Render for PhenotypePreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let size = f32::from(self.size_px);
        let mut container = div().flex().flex_col().items_center().gap_1().w(px(size));
        if !self.show_label {
            container = container.h(px(size));
        }
        container = container.child(self.image_element());
        if self.show_label {
            let text_color = match self.theme {
                PreviewTheme::Dark => rgb(0xD7F3FF),
                PreviewTheme::Light => rgb(0x13202E),
            };
            container = container.child(
                div()
                    .text_xs()
                    .text_color(text_color)
                    .child(self.caption.clone()),
            );
        }
        container
    }
}

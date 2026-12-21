//! Bounded LRU preview cache and batch atlas for leaderboard/Inspector
//! thumbnails (VIT-141).
//!
//! Cache hits touch the LRU and return borrowed or `Arc` references without
//! rendering, host requests or raster/pixel allocations. `PreviewAtlas`
//! combines the cache with the deterministic renderer in [`crate::preview`].

use std::collections::HashMap;
use std::sync::Arc;

use crate::phenotype_visual::PhenotypeVisual;
use crate::preview::{
    PREVIEW_DEFAULT_CACHE_CAPACITY, PreviewKey, PreviewRaster, PreviewTheme, render_preview_keyed,
};

/// Cumulative cache statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreviewCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub inserts: u64,
    pub evictions: u64,
}

impl PreviewCacheStats {
    pub const fn delta_since(self, earlier: Self) -> Self {
        Self {
            hits: self.hits.saturating_sub(earlier.hits),
            misses: self.misses.saturating_sub(earlier.misses),
            inserts: self.inserts.saturating_sub(earlier.inserts),
            evictions: self.evictions.saturating_sub(earlier.evictions),
        }
    }
}

/// Statistics for one [`PreviewAtlas::render_batch`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreviewBatchStats {
    pub total: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

#[derive(Debug)]
struct PreviewCacheSlot {
    key: PreviewKey,
    raster: Arc<PreviewRaster>,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded LRU cache keyed by [`PreviewKey`].
///
/// The cache stores `Arc<PreviewRaster>` values internally; hits return
/// borrows ([`Self::get`]) or refcount clones ([`Self::get_arc`]) with no heap
/// allocation and no touching of the renderer or simulation host.
#[derive(Debug)]
pub struct PreviewCache {
    capacity: usize,
    slots: Vec<Option<PreviewCacheSlot>>,
    index: HashMap<PreviewKey, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    stats: PreviewCacheStats,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self::new(PREVIEW_DEFAULT_CACHE_CAPACITY)
    }
}

impl PreviewCache {
    /// Create a cache with the given capacity (clamped to at least 1).
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            slots: Vec::new(),
            index: HashMap::new(),
            head: None,
            tail: None,
            stats: PreviewCacheStats::default(),
        }
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn stats(&self) -> PreviewCacheStats {
        self.stats
    }

    pub fn reset_stats(&mut self) {
        self.stats = PreviewCacheStats::default();
    }

    pub fn contains(&self, key: &PreviewKey) -> bool {
        self.index.contains_key(&key.sanitized())
    }

    /// Borrow a cached raster without touching LRU order or statistics.
    pub fn peek(&self, key: &PreviewKey) -> Option<&PreviewRaster> {
        let key = key.sanitized();
        let index = *self.index.get(&key)?;
        self.slots[index].as_ref().map(|slot| slot.raster.as_ref())
    }

    /// Hit: touches the LRU and returns a borrowed raster (no allocation).
    /// Miss: records a miss and returns `None`.
    pub fn get(&mut self, key: &PreviewKey) -> Option<&PreviewRaster> {
        let key = key.sanitized();
        let Some(index) = self.index.get(&key).copied() else {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        };
        self.touch(index);
        self.stats.hits = self.stats.hits.saturating_add(1);
        self.slots[index].as_ref().map(|slot| slot.raster.as_ref())
    }

    /// Hit: touches the LRU and returns a cheap `Arc` clone (no heap
    /// allocation). Miss: records a miss and returns `None`.
    pub fn get_arc(&mut self, key: &PreviewKey) -> Option<Arc<PreviewRaster>> {
        let key = key.sanitized();
        let Some(index) = self.index.get(&key).copied() else {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        };
        self.touch(index);
        self.stats.hits = self.stats.hits.saturating_add(1);
        Some(Arc::clone(&self.slots[index].as_ref().unwrap().raster))
    }

    /// Insert or replace a raster entry. Returns a shared reference handle.
    pub fn insert(&mut self, mut raster: PreviewRaster) -> Arc<PreviewRaster> {
        let key = raster.key.sanitized();
        raster.key = key;
        let index = self.insert_arc(key, Arc::new(raster));
        Arc::clone(&self.slots[index].as_ref().unwrap().raster)
    }

    /// Get the cached entry or render it on miss. Only misses allocate pixels.
    pub fn get_or_render(
        &mut self,
        key: PreviewKey,
        render: impl FnOnce() -> PreviewRaster,
    ) -> &PreviewRaster {
        let key = key.sanitized();
        if let Some(index) = self.index.get(&key).copied() {
            self.touch(index);
            self.stats.hits = self.stats.hits.saturating_add(1);
            return self.slots[index].as_ref().unwrap().raster.as_ref();
        }
        self.stats.misses = self.stats.misses.saturating_add(1);
        let mut raster = render();
        raster.key = key;
        let index = self.insert_arc(key, Arc::new(raster));
        self.slots[index].as_ref().unwrap().raster.as_ref()
    }

    /// Shared-handle variant of [`Self::get_or_render`] used by batches.
    pub fn resolve_arc(
        &mut self,
        key: PreviewKey,
        render: impl FnOnce() -> PreviewRaster,
    ) -> Arc<PreviewRaster> {
        let key = key.sanitized();
        if let Some(index) = self.index.get(&key).copied() {
            self.touch(index);
            self.stats.hits = self.stats.hits.saturating_add(1);
            return Arc::clone(&self.slots[index].as_ref().unwrap().raster);
        }
        self.stats.misses = self.stats.misses.saturating_add(1);
        let mut raster = render();
        raster.key = key;
        let index = self.insert_arc(key, Arc::new(raster));
        Arc::clone(&self.slots[index].as_ref().unwrap().raster)
    }

    /// Remove an entry, returning its shared handle if present.
    pub fn remove(&mut self, key: &PreviewKey) -> Option<Arc<PreviewRaster>> {
        let key = key.sanitized();
        let index = self.index.remove(&key)?;
        self.unlink(index);
        let slot = self.slots[index].take()?;
        Some(slot.raster)
    }

    /// Clear all entries while keeping capacity and cumulative stats.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.index.clear();
        self.head = None;
        self.tail = None;
    }

    fn touch(&mut self, index: usize) {
        if self.head == Some(index) {
            return;
        }
        self.unlink(index);
        let old_head = self.head;
        if let Some(slot) = self.slots[index].as_mut() {
            slot.prev = None;
            slot.next = old_head;
        }
        if let Some(old_head) = old_head {
            if let Some(slot) = self.slots[old_head].as_mut() {
                slot.prev = Some(index);
            }
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
    }

    fn unlink(&mut self, index: usize) {
        let Some(slot) = self.slots[index].as_ref() else {
            return;
        };
        let prev = slot.prev;
        let next = slot.next;
        match prev {
            Some(prev) => {
                if let Some(slot) = self.slots[prev].as_mut() {
                    slot.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(next) => {
                if let Some(slot) = self.slots[next].as_mut() {
                    slot.prev = prev;
                }
            }
            None => self.tail = prev,
        }
        if let Some(slot) = self.slots[index].as_mut() {
            slot.prev = None;
            slot.next = None;
        }
    }

    fn insert_arc(&mut self, key: PreviewKey, raster: Arc<PreviewRaster>) -> usize {
        if let Some(index) = self.index.get(&key).copied() {
            if let Some(slot) = self.slots[index].as_mut() {
                slot.raster = raster;
            }
            self.touch(index);
            self.stats.inserts = self.stats.inserts.saturating_add(1);
            return index;
        }
        let index = if self.index.len() < self.capacity {
            if let Some(index) = self.slots.iter().position(Option::is_none) {
                index
            } else {
                let index = self.slots.len();
                self.slots.push(None);
                index
            }
        } else {
            let evicted = self.tail.expect("capacity >= 1 and cache is full");
            self.unlink(evicted);
            let old_key = self.slots[evicted]
                .take()
                .expect("tail slot must exist")
                .key;
            self.index.remove(&old_key);
            self.stats.evictions = self.stats.evictions.saturating_add(1);
            evicted
        };
        let old_head = self.head;
        self.slots[index] = Some(PreviewCacheSlot {
            key,
            raster,
            prev: None,
            next: old_head,
        });
        if let Some(old_head) = old_head {
            if let Some(slot) = self.slots[old_head].as_mut() {
                slot.prev = Some(index);
            }
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
        self.index.insert(key, index);
        self.stats.inserts = self.stats.inserts.saturating_add(1);
        index
    }
}

/// Renderer + LRU cache for phenotype thumbnail previews.
///
/// `PreviewAtlas` renders only cache misses through the headless deterministic
/// renderer; repeated leaderboard/Inspector frames resolve 1000 thumbnails
/// via cache hits without host requests or raster allocations.
#[derive(Debug, Default)]
pub struct PreviewAtlas {
    cache: PreviewCache,
}

impl PreviewAtlas {
    pub fn new(capacity: usize) -> Self {
        Self {
            cache: PreviewCache::new(capacity),
        }
    }

    pub fn key_for(visual: &PhenotypeVisual, size_px: u16, theme: PreviewTheme) -> PreviewKey {
        PreviewKey::from_visual(visual, size_px, theme)
    }

    pub fn key_for_optional(
        visual: Option<&PhenotypeVisual>,
        size_px: u16,
        theme: PreviewTheme,
    ) -> PreviewKey {
        PreviewKey::from_optional_visual(visual, size_px, theme)
    }

    pub fn cache(&self) -> &PreviewCache {
        &self.cache
    }

    pub fn cache_mut(&mut self) -> &mut PreviewCache {
        &mut self.cache
    }

    pub fn stats(&self) -> PreviewCacheStats {
        self.cache.stats()
    }

    pub fn reset_stats(&mut self) {
        self.cache.reset_stats();
    }

    pub fn contains(&self, key: &PreviewKey) -> bool {
        self.cache.contains(key)
    }

    pub fn get(&mut self, key: &PreviewKey) -> Option<&PreviewRaster> {
        self.cache.get(key)
    }

    pub fn get_arc(&mut self, key: &PreviewKey) -> Option<Arc<PreviewRaster>> {
        self.cache.get_arc(key)
    }

    pub fn peek(&self, key: &PreviewKey) -> Option<&PreviewRaster> {
        self.cache.peek(key)
    }

    /// Resolve one preview, rendering only on a cache miss.
    pub fn get_or_render(
        &mut self,
        visual: &PhenotypeVisual,
        size_px: u16,
        theme: PreviewTheme,
    ) -> &PreviewRaster {
        let key = PreviewKey::from_visual(visual, size_px, theme);
        self.cache.get_or_render(key, || {
            let sanitized = visual.sanitized();
            render_preview_keyed(&sanitized, key)
        })
    }

    /// Resolve optional phenotype data; `None` uses the neutral default.
    pub fn get_or_render_optional(
        &mut self,
        visual: Option<&PhenotypeVisual>,
        size_px: u16,
        theme: PreviewTheme,
    ) -> &PreviewRaster {
        let default_visual = PhenotypeVisual::default();
        let resolved = visual.unwrap_or(&default_visual);
        self.get_or_render(resolved, size_px, theme)
    }

    /// Resolve one preview as a shared `Arc` handle.
    pub fn resolve_arc(
        &mut self,
        visual: &PhenotypeVisual,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Arc<PreviewRaster> {
        let key = PreviewKey::from_visual(visual, size_px, theme);
        self.cache.resolve_arc(key, || {
            let sanitized = visual.sanitized();
            render_preview_keyed(&sanitized, key)
        })
    }

    /// Resolve a batch of previews into `out` (cleared and reused).
    ///
    /// Cache hits perform no rendering and no pixel/raster allocation; `out`
    /// only pushes `Arc` refcount clones so repeated frames reuse its capacity.
    pub fn render_batch(
        &mut self,
        visuals: &[PhenotypeVisual],
        size_px: u16,
        theme: PreviewTheme,
        out: &mut Vec<Arc<PreviewRaster>>,
    ) -> PreviewBatchStats {
        let before = self.cache.stats();
        out.clear();
        for visual in visuals {
            let key = PreviewKey::from_visual(visual, size_px, theme);
            let raster = self.cache.resolve_arc(key, || {
                let sanitized = visual.sanitized();
                render_preview_keyed(&sanitized, key)
            });
            out.push(raster);
        }
        let after = self.cache.stats();
        let delta = after.delta_since(before);
        PreviewBatchStats {
            total: visuals.len(),
            hits: delta.hits,
            misses: delta.misses,
            evictions: delta.evictions,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/preview_cache.rs"]
mod tests;

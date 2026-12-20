//! Desktop navigation state (VIT-120): jump-to-cell parsing/search, follow
//! selection and transient navigation notices. All of this is UI-local: no
//! command is sent to the simulation host and no world state is mutated.

#[allow(unused_imports)]
use crate::*;

use std::time::Duration;

use vitagene_protocol::sim::SimFrameV1;
use vitagene_render::{Vec2, fixed_to_f32};

use crate::demo_world::WORLD_BOUNDS;

/// Non-blocking navigation notice auto-hidden after this long.
pub(crate) const NAVIGATION_NOTICE_AUTO_HIDE: Duration = Duration::from_secs(5);

pub(crate) fn navigation_notice_expired(set_at: Option<Instant>, now: Instant) -> bool {
    set_at.is_some_and(|shown_at| {
        now.saturating_duration_since(shown_at) >= NAVIGATION_NOTICE_AUTO_HIDE
    })
}

/// A localized transient notice raised by navigation actions.
#[derive(Debug, Clone)]
pub(crate) struct NavigationNotice {
    pub text: String,
    pub at: Instant,
}

/// Follow-selection binding: stable cell ID plus the context reference it was
/// armed in. The reference is only used for world/branch/epoch comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FollowTarget {
    pub cell_id: u64,
    pub reference: SelectionRef,
}

/// UI-local navigation state (never part of the world or checkpoint).
pub(crate) struct NavigationState {
    pub color_picker_open: bool,
    pub follow_target: Option<FollowTarget>,
    pub notice: Option<NavigationNotice>,
    pub minimap_density: Option<MinimapDensity>,
    pub minimap_layout: MinimapLayout,
    pub minimap_dragging: bool,
    pub last_minimap_update_ms: f32,
}

impl Default for NavigationState {
    fn default() -> Self {
        Self {
            color_picker_open: false,
            follow_target: None,
            notice: None,
            minimap_density: None,
            minimap_layout: MinimapLayout::default(),
            minimap_dragging: false,
            last_minimap_update_ms: 0.0,
        }
    }
}

/// Parses a cell ID from decimal (`42`, `#42`), `0x` hex (`0x2A`, `#0x2a`)
/// or bare hex containing hex letters (`2A`). Rejects signs, separators,
/// whitespace inside the token and overflow.
pub(crate) fn parse_cell_id(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.is_empty() || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    if !trimmed.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_digit())
    {
        return u64::from_str_radix(trimmed, 16).ok();
    }
    trimmed.parse::<u64>().ok()
}

impl DesktopRuntime {
    pub(crate) fn set_navigation_notice(&mut self, text: String, now: Instant) {
        self.navigation.notice = Some(NavigationNotice { text, at: now });
    }

    pub(crate) fn navigation_notice_localized(&mut self, key: &str, args: &[&str], now: Instant) {
        let text = tr_fmt(self.ui.language, key, args);
        self.set_navigation_notice(text, now);
    }

    pub(crate) fn current_minimap_density(&self) -> MinimapDensity {
        if let Some(density) = &self.navigation.minimap_density {
            return density.clone();
        }
        self.frames
            .current_frame
            .as_ref()
            .map(|frame| {
                let bounds = self
                    .bridge
                    .world_configuration(frame)
                    .and_then(|config| physical_world_bounds(&config.geometry))
                    .unwrap_or_else(|| frame_world_bounds(frame));
                MinimapDensity::from_frame(frame, bounds)
            })
            .unwrap_or_else(|| MinimapDensity::empty(WORLD_BOUNDS))
    }

    pub(crate) fn refresh_minimap_density(&mut self, frame: &SimFrameV1, bounds: WorldRect) {
        let started = Instant::now();
        let density = MinimapDensity::from_frame(frame, bounds);
        self.navigation.last_minimap_update_ms = started.elapsed().as_secs_f32() * 1000.0;
        self.navigation.minimap_density = Some(density);
    }

    pub(crate) fn toggle_minimap(&mut self, cx: &mut Context<Self>) {
        self.ui.toggle_minimap_visible();
        // Density is refreshed on every committed frame, even when hidden.
        if !self.ui.minimap_visible {
            self.navigation.minimap_dragging = false;
            self.shared.borrow_mut().has_minimap_bounds = false;
        }
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn stop_follow_keep_selection(&mut self, notice_key: Option<&str>, now: Instant) {
        let had_target = self.navigation.follow_target.take().is_some();
        let pref_changed = self.ui.follow_selection;
        self.ui.set_follow_selection(false);
        if let Some(key) = notice_key {
            self.navigation_notice_localized(key, &[], now);
        }
        if pref_changed || had_target {
            self.sync_ui_session_file();
        }
    }

    pub(crate) fn stop_follow_dead(&mut self, cell_id: u64, now: Instant) {
        self.navigation.follow_target = None;
        self.ui.set_follow_selection(false);
        let id = cell_id.to_string();
        self.navigation_notice_localized("navigation.notice.follow_dead", &[&id], now);
        self.sync_ui_session_file();
    }

    pub(crate) fn stop_follow_context(&mut self, now: Instant) {
        self.navigation.follow_target = None;
        self.ui.set_follow_selection(false);
        self.navigation_notice_localized("navigation.notice.follow_context", &[], now);
        self.sync_ui_session_file();
    }

    pub(crate) fn toggle_follow_selection(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self.ui.follow_selection {
            self.stop_follow_keep_selection(None, now);
            cx.notify();
            return;
        }
        let Some(selection) = self.shared.borrow().selection.clone() else {
            self.navigation_notice_localized("navigation.notice.follow_no_selection", &[], now);
            cx.notify();
            return;
        };
        let Some(frame) = self.frames.current_frame.clone() else {
            self.navigation_notice_localized("navigation.notice.follow_no_frame", &[], now);
            cx.notify();
            return;
        };
        let cell_id = selection.cell_id();
        let Some(cell) =
            find_cell(&frame, cell_id).filter(|_| selection.reference.matches_context(&frame))
        else {
            let id = cell_id.to_string();
            self.navigation_notice_localized("navigation.notice.follow_dead", &[&id], now);
            cx.notify();
            return;
        };
        self.ui.set_follow_selection(true);
        self.navigation.follow_target = Some(FollowTarget {
            cell_id,
            reference: selection.reference.clone(),
        });
        self.focus_cell_camera(cell);
        self.navigation.notice = None;
        self.sync_ui_session_file();
        cx.notify();
    }

    /// Re-centers the camera on the followed cell for every accepted frame;
    /// stops honestly when the cell disappears or the context changes.
    pub(crate) fn apply_follow_to_frame(&mut self, frame: &SimFrameV1, now: Instant) {
        if !self.ui.follow_selection {
            self.navigation.follow_target = None;
            return;
        }
        let Some(target) = self.navigation.follow_target.clone() else {
            return;
        };
        let selection_matches = {
            let shared = self.shared.borrow();
            shared.selection.as_ref().is_some_and(|selection| {
                selection.cell_id() == target.cell_id && selection.reference.matches_context(frame)
            })
        };
        if !target.reference.matches_context(frame) || !selection_matches {
            self.stop_follow_context(now);
            return;
        }
        let coords = find_cell(frame, target.cell_id)
            .map(|cell| (fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16)));
        match coords {
            Some((x, y)) => {
                let mut shared = self.shared.borrow_mut();
                shared.camera.set_center(Vec2::new(x, y));
                shared.mark_camera_manual();
            }
            None => self.stop_follow_dead(target.cell_id, now),
        }
    }

    pub(crate) fn open_go_to_cell_prompt(&mut self, cx: &mut Context<Self>) {
        self.ui.open_overlay(Overlay::CommandPalette);
        self.ui.palette.begin_go_to_cell();
        self.ui.focus.set(FocusRegion::Overlay);
        self.navigation.notice = None;
        cx.notify();
    }

    pub(crate) fn submit_go_to_cell(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let raw = self.ui.palette.query.clone();
        let Some(cell_id) = parse_cell_id(&raw) else {
            self.navigation_notice_localized("navigation.notice.invalid_cell_id", &[], now);
            cx.notify();
            return false;
        };
        if self.jump_to_cell_id(cell_id, cx) {
            self.ui.close_overlay();
            cx.notify();
            true
        } else {
            cx.notify();
            false
        }
    }

    /// Selects and centers an existing cell by stable ID. Missing/dead IDs
    /// leave the current selection untouched and raise an honest notice.
    pub(crate) fn jump_to_cell_id(&mut self, cell_id: u64, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let Some(frame) = self.frames.current_frame.clone() else {
            let id = cell_id.to_string();
            self.navigation_notice_localized("navigation.notice.no_frame", &[&id], now);
            cx.notify();
            return false;
        };
        if find_cell(&frame, cell_id).is_none() {
            let id = cell_id.to_string();
            self.navigation_notice_localized("navigation.notice.cell_missing", &[&id], now);
            cx.notify();
            return false;
        }
        self.navigation.notice = None;
        self.select_cell(cell_id);
        self.focus_selection(cx);
        true
    }
}

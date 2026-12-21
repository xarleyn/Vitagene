//! GPUI 0.3 AccessKit wiring, focus registry and live-status semantics
//! (`docs/06-interface-gpui.md` §6.6, §6.9; VIT-118).
//!
//! GPUI 0.3 builds a real `accesskit::TreeUpdate` for a window whenever
//! assistive technology activates accessibility on the platform (or
//! `TestAppContext` calls `simulate_accessibility_activation`). Elements opt
//! into that tree through `.id(...)`, `.role(...)`, `.aria_*()` and
//! `.track_focus(...)`. This module keeps the Vitagene-specific focus handles
//! stable across frames, assigns a deterministic tab order, applies the
//! focus-ring token to every control, and wraps an element when AccessKit
//! properties exist that GPUI's `Div` API does not expose directly
//! (`set_disabled`, `set_live`, `set_live_atomic`, `set_modal`).
//!
//! Limits are explicit: this wires the real GPUI/AccessKit node tree and
//! keyboard model, not a WCAG/screen-reader certification. GPUI 0.3 does not
//! expose an `aria-disabled` fluent method or live-region helper on `Div`, so
//! those bits are injected by a transparent `Element` wrapper around the
//! inner element; all other semantics use GPUI's own `.role`/`.aria_*` API.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::accesskit::{Live, Node, Role, Toggled};
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, Div, Element, ElementId, FocusHandle, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Stateful, Window,
};

use crate::accessibility::FOCUS_RING;
use crate::ui_session::{FocusRegion, Overlay};

/// Stable focus key for the modal overlay backdrop / card focus sink.
pub(crate) const OVERLAY_ROOT_KEY: &str = "overlay-root";

/// Semantic kind controls tab-stop eligibility and key handling policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlKind {
    /// Action button: Enter/Space activate through GPUI's built-in keyboard
    /// click on the focused element.
    Button,
    /// Selectable list row: Enter/Space activate the focused row.
    Row,
    /// Text-entry-like custom field: typing keys must stay with the root shell
    /// key handler / editor; Space is text, not activation.
    TextInput,
    /// Focusable viewport/canvas region: viewport shortcuts (Space/arrows)
    /// remain active while it holds focus.
    Viewport,
    /// Non-interactive focus container (modal focus sink).
    Container,
}

impl ControlKind {
    pub(crate) const fn tab_stop(self) -> bool {
        matches!(
            self,
            ControlKind::Button | ControlKind::Row | ControlKind::TextInput | ControlKind::Viewport
        )
    }
}

/// Logical region used for deterministic tab order and `FocusRegion` sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum A11yRegion {
    TopBar,
    LeftRail,
    Timeline,
    Inspector,
    Onboarding,
    Viewport,
    Overlay,
    Other,
}

impl A11yRegion {
    /// Explicit tab index ordering (higher sorts later). Viewport sits last so
    /// the legacy region cycle `Viewport -> TopBar -> ... -> Viewport` matches
    /// the real tab order and Shift+Tab from the first control wraps back to
    /// the viewport.
    pub(crate) const fn tab_index(self) -> isize {
        match self {
            A11yRegion::TopBar => 100,
            A11yRegion::LeftRail => 200,
            A11yRegion::Timeline => 300,
            A11yRegion::Inspector => 400,
            A11yRegion::Onboarding => 500,
            A11yRegion::Other => 600,
            A11yRegion::Viewport => 900,
            A11yRegion::Overlay => 1000,
        }
    }

    pub(crate) const fn focus_region(self) -> Option<FocusRegion> {
        match self {
            A11yRegion::TopBar => Some(FocusRegion::TopBar),
            A11yRegion::LeftRail => Some(FocusRegion::LeftRail),
            A11yRegion::Timeline => Some(FocusRegion::Timeline),
            A11yRegion::Inspector => Some(FocusRegion::Inspector),
            A11yRegion::Onboarding => Some(FocusRegion::Onboarding),
            A11yRegion::Viewport => Some(FocusRegion::Viewport),
            A11yRegion::Overlay => Some(FocusRegion::Overlay),
            A11yRegion::Other => None,
        }
    }
}

fn region_for_key(key: &str) -> A11yRegion {
    match key {
        "viewport" | "minimap-map" | "resync-banner" => A11yRegion::Viewport,
        k if k.starts_with("viewport-") => A11yRegion::Viewport,
        "inspector-resize-handle" | "timeline-resize-handle" => A11yRegion::Timeline,
        k if k.starts_with("rail-") => A11yRegion::LeftRail,
        k if k.starts_with("topbar-")
            || matches!(
                k,
                "open-world-wizard"
                    | "open-command-palette"
                    | "open-settings"
                    | "open-help"
                    | "toggle-onboarding"
            ) =>
        {
            A11yRegion::TopBar
        }
        k if k.starts_with("onboarding-") => A11yRegion::Onboarding,
        k if k.starts_with("speed-")
            || matches!(
                k,
                "play-toggle"
                    | "step-one"
                    | "timeline-panel"
                    | "timeline-overlay"
                    | "timeline-resize-handle"
            )
            || k.starts_with("timeline-tab-") =>
        {
            A11yRegion::Timeline
        }
        k if k.starts_with("inspector-")
            || k.starts_with("color-mode-")
            || k.starts_with("field-layer-")
            || k.starts_with("trace-")
            || k.starts_with("bp-")
            || k.starts_with("debugger-")
            || matches!(
                k,
                "fit-view"
                    | "reset-zoom"
                    | "go-to-cell-button"
                    | "follow-selection-button"
                    | "minimap-toggle-button"
                    | "focus-selection"
                    | "clear-selection"
                    | "open-genome-lab"
            ) =>
        {
            A11yRegion::Inspector
        }
        _ => A11yRegion::Other,
    }
}

/// Both windows share focus handles, but either can stop repainting.
#[derive(Clone, Copy)]
pub(crate) enum FocusSurface {
    Main,
    Editor,
}

#[derive(Debug)]
struct RegisteredControl {
    handle: FocusHandle,
    kind: ControlKind,
    region: A11yRegion,
    last_seen: [u64; 2],
}

/// Recorded AccessKit bits that GPUI's debug JSON does not serialize
/// (`disabled`, `live`, `live_atomic`, `modal`), kept for headless verification
/// alongside the real GPUI tree dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecordedA11yExtra {
    pub(crate) disabled: bool,
    pub(crate) live: Option<Live>,
    pub(crate) live_atomic: bool,
    pub(crate) modal: bool,
}

/// Stable per-runtime focus-handle registry. Handles persist across frames so
/// focus survives re-renders (language switches, state updates) and can be
/// restored after a modal closes.
#[derive(Default)]
pub(crate) struct A11yFocusRegistry {
    controls: HashMap<String, RegisteredControl>,
    passes: [u64; 2],
    visible: [usize; 2],
    extras: HashMap<String, RecordedA11yExtra>,
}

impl A11yFocusRegistry {
    fn begin_pass(&mut self, surface: FocusSurface, return_focus: Option<&FocusHandle>) {
        let index = surface as usize;
        // Keep the last pass of each window plus the modal return target.
        // The common unchanged single-window case needs no scan.
        if self.controls.len() > self.visible[index] {
            let passes = self.passes;
            self.controls.retain(|_, control| {
                control
                    .last_seen
                    .iter()
                    .zip(passes)
                    .any(|(&seen, pass)| seen != 0 && seen == pass)
                    || return_focus == Some(&control.handle)
            });
        }
        self.passes[index] += 1;
        self.visible[index] = 0;
        self.extras.clear();
    }

    fn handle_for(
        &mut self,
        app: &App,
        key: String,
        kind: ControlKind,
        region: A11yRegion,
        tab_stop: bool,
        surface: FocusSurface,
    ) -> FocusHandle {
        let control = self
            .controls
            .entry(key)
            .or_insert_with(|| RegisteredControl {
                handle: app
                    .focus_handle()
                    .tab_index(region.tab_index())
                    .tab_stop(tab_stop),
                kind,
                region,
                last_seen: [0; 2],
            });
        let index = surface as usize;
        if control.last_seen[index] != self.passes[index] {
            control.last_seen[index] = self.passes[index];
            self.visible[index] += 1;
        }
        control.handle.clone().tab_stop(tab_stop)
    }

    #[cfg(test)]
    pub(crate) fn registered_len(&self) -> usize {
        self.controls.len()
    }

    /// Returns the focus handle for a rendered control.
    pub(crate) fn control_handle(&self, key: &str) -> Option<FocusHandle> {
        self.controls.get(key).map(|control| control.handle.clone())
    }

    /// Finds the registered control that currently holds focus.
    pub(crate) fn lookup_focused(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<(&str, ControlKind, A11yRegion)> {
        let focused = window.focused(cx)?;
        self.controls
            .iter()
            .find(|(_, control)| control.handle == focused)
            .map(|(key, control)| (key.as_str(), control.kind, control.region))
    }

    pub(crate) fn extra_for(&self, key: &str) -> Option<RecordedA11yExtra> {
        self.extras.get(key).copied()
    }
}

struct RenderScope {
    registry: Rc<RefCell<A11yFocusRegistry>>,
    surface: FocusSurface,
    modal_active: bool,
    in_overlay: bool,
}

thread_local! {
    static RENDER_SCOPE: RefCell<Option<RenderScope>> = const { RefCell::new(None) };
}

/// Guard for one `Render::render` pass; resets the thread-local scope on drop.
pub(crate) struct A11yRenderGuard {
    previous: Option<RenderScope>,
}

impl Drop for A11yRenderGuard {
    fn drop(&mut self) {
        RENDER_SCOPE.with(|scope| {
            *scope.borrow_mut() = self.previous.take();
        });
    }
}

pub(crate) fn enter_a11y_render(
    registry: Rc<RefCell<A11yFocusRegistry>>,
    modal_active: bool,
    surface: FocusSurface,
    return_focus: Option<&FocusHandle>,
) -> A11yRenderGuard {
    registry.borrow_mut().begin_pass(surface, return_focus);
    let previous = RENDER_SCOPE.with(|scope| {
        scope.replace(Some(RenderScope {
            registry,
            surface,
            modal_active,
            in_overlay: false,
        }))
    });
    A11yRenderGuard { previous }
}

/// Run a closure while building the active overlay surface so only overlay
/// controls are tab stops while a modal is open (modal focus trap).
pub(crate) fn with_overlay_surface<R>(f: impl FnOnce() -> R) -> R {
    let previous = RENDER_SCOPE.with(|scope| {
        let mut borrow = scope.borrow_mut();
        borrow.as_mut().map(|render| {
            let previous = render.in_overlay;
            render.in_overlay = true;
            previous
        })
    });
    let result = f();
    if let Some(previous) = previous {
        RENDER_SCOPE.with(|scope| {
            if let Some(render) = scope.borrow_mut().as_mut() {
                render.in_overlay = previous;
            }
        });
    }
    result
}

/// Returns the stable focus handle for `key`. During rendering the handle is
/// registered in the runtime's focus registry; `tab_stop` reflects the current
/// modal state (background controls stay focusable for restoration but are not
/// reachable via Tab while a modal is open).
pub(crate) fn a11y_focus_handle<T>(
    cx: &Context<T>,
    key: impl Into<String>,
    kind: ControlKind,
) -> FocusHandle {
    let key = key.into();
    RENDER_SCOPE.with(|scope| {
        let borrow = scope.borrow();
        let app: &App = cx;
        let Some(render) = borrow.as_ref() else {
            return app
                .focus_handle()
                .tab_index(region_for_key(&key).tab_index())
                .tab_stop(kind.tab_stop());
        };
        let in_overlay = render.in_overlay;
        let modal = render.modal_active;
        let region = if in_overlay {
            A11yRegion::Overlay
        } else {
            region_for_key(&key)
        };
        let tab_stop = kind.tab_stop() && (!modal || in_overlay);
        render
            .registry
            .borrow_mut()
            .handle_for(app, key, kind, region, tab_stop, render.surface)
    })
}

/// Clean accessible label: strips leading state glyphs and whitespace.
pub(crate) fn accessible_label(label: &str) -> String {
    let trimmed = label.trim_start_matches(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '●' | '○'
                    | '▸'
                    | '·'
                    | '◇'
                    | '✓'
                    | '✖'
                    | '…'
                    | '▶'
                    | '‖'
                    | '»'
                    | '↻'
                    | '⚠'
                    | '✎'
                    | '↺'
                    | '⏸'
            )
    });
    let cleaned = trimmed.trim();
    if cleaned.is_empty() {
        label.trim().to_string()
    } else {
        cleaned.to_string()
    }
}

/// Applies GPUI's native AccessKit role/label/focus APIs and the always-visible
/// per-element focus ring token to an interactive `Div` element.
pub(crate) fn a11y_style_control(
    element: Stateful<Div>,
    handle: &FocusHandle,
    key: &str,
    role: Role,
    label: impl Into<String>,
) -> Stateful<Div> {
    element
        .accessibility_id(key.to_string())
        .role(role)
        .aria_label(label.into())
        .track_focus(handle)
        .focus(|style| style.border_2().border_color(gpui::rgb(FOCUS_RING.color)))
}

/// Extra AccessKit node properties that GPUI 0.3's `Div` fluent API does not
/// expose (`aria-disabled`, live region flags, modal flag).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct A11yExtra {
    pub(crate) disabled: bool,
    pub(crate) live: Option<Live>,
    pub(crate) live_atomic: bool,
    pub(crate) modal: bool,
}

impl A11yExtra {
    pub(crate) const fn live_polite() -> Self {
        Self {
            disabled: false,
            live: Some(Live::Polite),
            live_atomic: true,
            modal: false,
        }
    }
}

/// Transparent element wrapper that forwards every GPUI element operation and
/// merges the extra AccessKit properties into the node.
pub(crate) struct A11yElement<E> {
    inner: E,
    extra: A11yExtra,
}

pub(crate) fn with_a11y_extra<E: Element>(inner: E, extra: A11yExtra) -> A11yElement<E> {
    if let Some(id) = inner.id() {
        RENDER_SCOPE.with(|scope| {
            if let Some(render) = scope.borrow().as_ref() {
                render.registry.borrow_mut().extras.insert(
                    id.to_string(),
                    RecordedA11yExtra {
                        disabled: extra.disabled,
                        live: extra.live,
                        live_atomic: extra.live_atomic,
                        modal: extra.modal,
                    },
                );
            }
        });
    }
    A11yElement { inner, extra }
}

impl<E: Element> Element for A11yElement<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }

    fn a11y_role(&self) -> Option<Role> {
        self.inner.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut Node) {
        self.inner.write_a11y_info(node);
        if self.extra.disabled {
            node.set_disabled();
        }
        if let Some(live) = self.extra.live {
            node.set_live(live);
        }
        if self.extra.live_atomic {
            node.set_live_atomic();
        }
        if self.extra.modal {
            node.set_modal();
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut gpui::A11ySubtreeBuilder,
    ) {
        self.inner.a11y_synthetic_children(prepaint, builder);
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }
}

/// Composes the live-region announcement for the important shell statuses.
/// Always includes the simulation state cue (glyph + localized label), and any
/// active FrameGap / TraceDropped / Intervention / breakpoint notice so color
/// is never the only channel and screen readers receive status changes.
#[derive(Debug, Default)]
pub(crate) struct LiveStatusInput<'a> {
    pub(crate) state_glyph: &'a str,
    pub(crate) state_label: &'a str,
    pub(crate) error: Option<String>,
    pub(crate) frame_gap_count: u64,
    pub(crate) gap_banner: Option<&'a str>,
    pub(crate) trace_dropped: Option<(u64, u64)>,
    pub(crate) breakpoint_hit: Option<(u64, u64, u64, u64, u64)>,
    pub(crate) intervention: Option<String>,
}

pub(crate) fn compose_live_status(
    lang: crate::i18n::Language,
    input: &LiveStatusInput<'_>,
) -> String {
    use crate::i18n::{tr, tr_fmt};
    let mut parts = vec![tr_fmt(
        lang,
        "a11y.live.state",
        &[&format!("{} {}", input.state_glyph, input.state_label)],
    )];
    if let Some(error) = input.error.as_deref() {
        parts.push(tr_fmt(lang, "a11y.live.error", &[error]));
    }
    if input.frame_gap_count > 0 || input.gap_banner.is_some() {
        let detail = input
            .gap_banner
            .map(str::to_string)
            .unwrap_or_else(|| input.frame_gap_count.to_string());
        parts.push(tr_fmt(lang, "a11y.live.frame_gap", &[&detail]));
    }
    if let Some((subscription_id, dropped_count)) = input.trace_dropped {
        parts.push(tr_fmt(
            lang,
            "a11y.live.trace_dropped",
            &[&subscription_id.to_string(), &dropped_count.to_string()],
        ));
    }
    if let Some((breakpoint_id, cell_id, gene_index, ip, tick)) = input.breakpoint_hit {
        parts.push(tr_fmt(
            lang,
            "a11y.live.breakpoint",
            &[
                &breakpoint_id.to_string(),
                &cell_id.to_string(),
                &gene_index.to_string(),
                &ip.to_string(),
                &tick.to_string(),
            ],
        ));
    }
    if let Some(intervention) = input.intervention.as_deref() {
        parts.push(tr_fmt(lang, "a11y.live.intervention", &[intervention]));
    }
    let _ = tr(lang, "a11y.status.intervention");
    parts.join(" · ")
}

impl crate::DesktopRuntime {
    /// Captures/restores focus around modal open/close transitions and moves
    /// initial focus to the overlay root so keyboard users land inside the
    /// modal immediately (modal focus trap).
    pub(crate) fn sync_a11y_overlay_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.ui.overlay;
        if current == self.last_rendered_overlay {
            return;
        }
        if self.last_rendered_overlay == Overlay::None && current != Overlay::None {
            self.overlay_return_focus = window
                .focused(cx)
                .or_else(|| Some(self.focus_handle.clone()));
        } else if current == Overlay::None && self.last_rendered_overlay != Overlay::None {
            let target = self
                .overlay_return_focus
                .take()
                .unwrap_or_else(|| self.focus_handle.clone());
            let target = if target.is_rendered(window) {
                target
            } else {
                self.focus_handle.clone()
            };
            window.focus(&target, cx);
            let restored_region = {
                let registry = self.a11y_focus.borrow();
                let app: &App = cx;
                registry
                    .lookup_focused(window, app)
                    .and_then(|(_, _, region)| region.focus_region())
            };
            if let Some(region) = restored_region {
                self.ui.focus.set(region);
            }
        }
        self.last_rendered_overlay = current;
        if current != Overlay::None {
            if current == Overlay::Leaderboard {
                // The standalone leaderboard panel owns its internal keyboard
                // focus areas (Tab/arrows/Enter/Esc) and emits Close/actions;
                // land initial focus on it instead of the inert backdrop.
                let handle = self
                    .leaderboard
                    .panel
                    .read_with(cx, |panel, _| panel.focus_handle_ref());
                window.focus(&handle, cx);
            } else {
                let overlay_root = a11y_focus_handle(cx, OVERLAY_ROOT_KEY, ControlKind::Container);
                window.focus(&overlay_root, cx);
            }
        }
    }

    /// Builds the live-region text for the current frame.
    pub(crate) fn a11y_live_status_text(
        &self,
        lang: crate::i18n::Language,
        status: &crate::sim_bridge::BridgeStatus,
        gap_banner: Option<&str>,
    ) -> String {
        let visual = Self::state_visual_for(lang, status);
        let dev_mode = self.ui.visual.dev_mode;
        let error = Self::bridge_error_notice_for_mode(lang, dev_mode, status).or_else(|| {
            if dev_mode {
                self.live_debugger
                    .last_error
                    .clone()
                    .map(|e| crate::i18n::sanitize_display(&e))
            } else {
                None
            }
        });
        let trace_dropped = self
            .live_debugger
            .last_trace_dropped
            .as_ref()
            .map(|dropped| (dropped.subscription_id.as_u64(), dropped.dropped_count))
            .or_else(|| {
                self.debugger_v2
                    .trace_v2_dropped_count
                    .filter(|count| *count > 0)
                    .map(|count| (0, count))
            })
            .or_else(|| {
                (self.live_debugger.dropped_count > 0)
                    .then_some((0, self.live_debugger.dropped_count))
            });
        let breakpoint_hit = self.live_debugger.last_breakpoint_hit.as_ref().map(|hit| {
            (
                hit.breakpoint_id.as_u64(),
                hit.cell_id,
                u64::from(hit.gene_index),
                u64::from(hit.ip),
                hit.hit_tick,
            )
        });
        let intervention = self.interventions.applied.as_ref().map(|applied| {
            let bytes = applied.proposal_id.as_bytes();
            let prefix: String = bytes
                .iter()
                .take(4)
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join("");
            format!(
                "#{} · {}",
                self.interventions.applied_history.len().max(1),
                prefix
            )
        });
        compose_live_status(
            lang,
            &LiveStatusInput {
                state_glyph: visual.glyph,
                state_label: &visual.label,
                error,
                frame_gap_count: status.frame_gap_count,
                gap_banner,
                trace_dropped,
                breakpoint_hit,
                intervention,
            },
        )
    }
}

/// Returns whether the focused handle is the shell root or one of the
/// registered shell controls; used by the root key handler to distinguish
/// real shell controls from editor-native focus handles.
pub(crate) fn focused_shell_control<T>(
    registry: &A11yFocusRegistry,
    window: &Window,
    cx: &Context<T>,
) -> Option<(String, ControlKind, A11yRegion)> {
    let app: &App = cx;
    registry
        .lookup_focused(window, app)
        .map(|(key, kind, region)| (key.to_string(), kind, region))
}

#[allow(dead_code)]
pub(crate) fn toggled(active: bool) -> Toggled {
    if active {
        Toggled::True
    } else {
        Toggled::False
    }
}

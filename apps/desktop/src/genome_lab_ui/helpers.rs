#[allow(unused_imports)]
use super::*;
use vitagene_ui_kit::ButtonVariant;
use vitagene_ui_kit::theme::{FONT_UI_SM_PX, TOKEN_SELECTION};

/// Keep the desktop focus registry and use the shared kit's emphasis levels.
fn lab_button_variant(id: &str, active: bool) -> ButtonVariant {
    match id {
        "lab-doc-save" | "lab-guard-save" | "lab-start-open" => ButtonVariant::Primary,
        "lab-apply-open" | "lab-apply-propose" | "lab-apply-approve" | "lab-apply-execute"
            if active =>
        {
            ButtonVariant::Primary
        }
        "lab-popout"
        | "lab-close"
        | "lab-doc-new"
        | "lab-doc-save-as"
        | "lab-status-dismiss"
        | "lab-apply-close"
        | "lab-find-close"
        | "lab-window-reattach-editor"
        | "lab-window-close-editor" => ButtonVariant::Ghost,
        _ if id.starts_with("lab-tab-")
            || id.starts_with("lab-doc-tab-")
            || id.starts_with("lab-file-item-")
            || id.starts_with('g') =>
        {
            ButtonVariant::Ghost
        }
        _ => ButtonVariant::Secondary,
    }
}

#[test]
fn lab_button_tiers_and_contrast_follow_the_shared_theme() {
    use crate::accessibility::contrast_ratio;
    for (id, active, expected) in [
        ("lab-doc-save", false, ButtonVariant::Primary),
        ("lab-apply-execute", true, ButtonVariant::Primary),
        ("lab-apply-execute", false, ButtonVariant::Secondary),
        ("lab-editor-format", false, ButtonVariant::Secondary),
        ("lab-close", false, ButtonVariant::Ghost),
    ] {
        assert_eq!(lab_button_variant(id, active), expected);
    }
    for (fg, bg) in [
        (PANEL, CYAN),
        (PANEL, TEXT),
        (TEXT, LINE),
        (TEXT, PANEL),
        (TEXT, PANEL_ALT),
        (CYAN, TOKEN_SELECTION),
        (MUTED, PANEL),
        (MUTED, PANEL_ALT),
        (TEAL, PANEL_ALT),
        (AMBER, PANEL_ALT),
    ] {
        assert!(contrast_ratio(fg, bg) >= 4.5, "{fg:x} over {bg:x}");
    }
    for surface in [PANEL, PANEL_ALT, LINE, TOKEN_SELECTION] {
        assert!(contrast_ratio(FOCUS_RING.color, surface) >= 3.0);
    }
    assert_eq!(FOCUS_RING.width_px, 2.0);
}

pub(crate) fn lab_button_style(button: Stateful<Div>, id: &str, active: bool) -> Stateful<Div> {
    let variant = lab_button_variant(id, active);
    let button = button
        .rounded_sm()
        .cursor_pointer()
        .min_h(px(crate::accessibility::MIN_HIT_AREA_PX))
        .min_w(px(crate::accessibility::MIN_HIT_AREA_PX))
        .text_size(px(FONT_UI_SM_PX))
        .focus(|style| style.border_2().border_color(rgb(CYAN)));
    match variant {
        ButtonVariant::Primary => button
            .bg(rgb(CYAN))
            .text_color(rgb(PANEL))
            .font_weight(FontWeight::BOLD)
            .hover(|s| s.bg(rgb(TEXT)))
            .focus(|s| s.bg(rgb(PANEL)).text_color(rgb(CYAN))),
        ButtonVariant::Ghost if !active => button.text_color(rgb(TEXT)).hover(|s| s.bg(rgb(LINE))),
        _ => button
            .bg(rgb(if active { TOKEN_SELECTION } else { LINE }))
            .text_color(rgb(if active { CYAN } else { TEXT }))
            .when(active, |b| b.border_b_1().border_color(rgb(CYAN)))
            .hover(|s| s.bg(rgb(TOKEN_SELECTION)).text_color(rgb(CYAN))),
    }
}

impl DesktopRuntime {
    /// Genome Lab button variant that focuses the active lab surface (overlay
    /// root in the main window or the detached editor root), so clicks never
    /// steal focus to another window's focus handle.
    pub(super) fn lab_compact_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        _accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut DesktopRuntime, &mut Window, &mut Context<DesktopRuntime>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let tooltip = label.clone();
        let key = id.to_string();
        let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(label.as_ref());
        let focus_for_click = handle.clone();
        let button = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .px(px(8.0))
            .py(px(4.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                on_click(this, window, cx);
            }))
            .child(label);
        let button =
            a11y_ui::a11y_style_control(button, &handle, &key, gpui::Role::Button, accessible)
                .aria_toggled(a11y_ui::toggled(active));
        crate::shell::attach_tooltip(lab_button_style(button, id, active), tooltip)
    }
}

pub(super) fn format_raw_energy(raw: i32) -> String {
    let negative = raw < 0;
    let value = raw.unsigned_abs() as u64;
    let whole = value / 65_536;
    let frac = (value % 65_536) * 10_000 / 65_536;
    format!("{}{}.{:04}", if negative { "-" } else { "" }, whole, frac)
}

pub(super) fn fault_line(lang: Language, fault: &SandboxFaultView) -> String {
    let kind = fault
        .kind
        .map(|kind| kind.name().to_string())
        .unwrap_or_else(|| tr(lang, "lab.sandbox.fault_fallback"));
    format!(
        "⚠ t{} G{}:PC{} word 0x{:08X} · {kind}",
        fault.tick, fault.gene, fault.ip, fault.word,
    )
}

pub(super) fn word_and_opcode(lang: Language, word: Option<u32>, opcode: Option<Opcode>) -> String {
    match word {
        Some(word) => {
            let name = opcode
                .map(|op| op.mnemonic().to_string())
                .unwrap_or_else(|| tr(lang, "lab.raw_unknown"));
            format!("0x{word:08X} [{name}]")
        }
        None => "—".to_string(),
    }
}

pub(super) fn apply_block_text(lang: Language, block: &ApplyBlock) -> String {
    let text = tr(lang, block.label_key());
    let detail = block.detail();
    if detail.is_empty() {
        text
    } else {
        text.replacen("{}", &detail, 1)
    }
}

pub(crate) fn apply_block_from_v2_error(error: V2BridgeError) -> ApplyBlock {
    match &error {
        V2BridgeError::V2(error) => match error.code {
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalExpired) => {
                ApplyBlock::ApprovalExpired
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalAlreadyUsed) => {
                ApplyBlock::ApprovalAlreadyUsed
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid)
            | SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalRequired) => {
                ApplyBlock::ApprovalMismatch
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::TargetBusyWithPendingLifecycle) => {
                ApplyBlock::TargetBusy(error.detail.clone())
            }
            SimV2ErrorCode::Extension(SimV2ExtensionCode::IdempotencyConflict) => {
                ApplyBlock::IdempotencyConflict(error.detail.clone())
            }
            SimV2ErrorCode::Core(SimErrorCode::Busy) => ApplyBlock::Busy(error.detail.clone()),
            SimV2ErrorCode::Core(SimErrorCode::InvalidState)
                if error.detail.contains("policy denied") =>
            {
                ApplyBlock::PolicyDenied(error.detail.clone())
            }
            other => ApplyBlock::HostError {
                code: other.to_string(),
                detail: error.detail.clone(),
            },
        },
        V2BridgeError::Sim(error) => match error.code {
            SimErrorCode::Busy => ApplyBlock::Busy(error.detail.clone()),
            SimErrorCode::InvalidState if error.detail.contains("policy denied") => {
                ApplyBlock::PolicyDenied(error.detail.clone())
            }
            other => ApplyBlock::HostError {
                code: other.name().to_string(),
                detail: error.detail.clone(),
            },
        },
    }
}

pub(super) fn outcome_cell_id(outcome: &vitagene_protocol::sim_v2::InterventionOutcomeV1) -> u64 {
    match outcome {
        vitagene_protocol::sim_v2::InterventionOutcomeV1::InjectedGenome { cell_id, .. }
        | vitagene_protocol::sim_v2::InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id, ..
        } => *cell_id,
        vitagene_protocol::sim_v2::InterventionOutcomeV1::EditedEnvironment { .. } => 0,
    }
}

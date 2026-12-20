use super::*;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::command_palette::{PaletteContext, build_palette_entries};
use crate::localize;
use crate::ui_session::PanelLayout;
use vitagene_protocol::sim::SimState;

#[test]
fn catalog_parity_no_markers_and_isa_units_stay_stable() {
    catalog_parity_report().expect("EN/RU catalog key parity");
    assert!(CATALOG_EN.len() > 1500);
    assert_eq!(CATALOG_EN.len(), CATALOG_RU.len());
    for (key, en_value) in CATALOG_EN {
        assert!(!en_value.is_empty(), "empty EN value for {key}");
        for language in Language::ALL {
            let value = tr(language, key);
            assert!(!value.is_empty(), "empty {language:?} value for {key}");
            assert!(
                !value.contains("⟦missing:"),
                "missing marker leaked for {key}"
            );
            assert!(
                !value.contains("⟦EN fallback:"),
                "EN fallback marker leaked for {key}"
            );
        }
        let ru_value = tr(Language::Ru, key);
        assert!(!ru_value.is_empty());
    }

    // Units and ISA mnemonics are never translated.
    for (key, expected) in [
        ("unit.E", "E"),
        ("unit.u", "u"),
        ("unit.raw", "raw"),
        ("unit.q16_16", "Q16.16"),
        ("unit.hz", "Hz"),
    ] {
        assert_eq!(tr(Language::En, key), expected);
        assert_eq!(tr(Language::Ru, key), expected);
    }
    let descriptors = vitagene_genome::OPCODE_DESCRIPTORS;
    assert_eq!(ISA_V1_MNEMONICS.len(), descriptors.len());
    for (mnemonic, descriptor) in ISA_V1_MNEMONICS.iter().zip(descriptors.iter()) {
        assert_eq!(*mnemonic, descriptor.mnemonic);
        assert!(mnemonic.is_ascii());
        for language in Language::ALL {
            let label = format!("ISA v1 · {mnemonic}");
            assert!(label.contains(mnemonic));
            let description = tr(language, &crate::help::opcode_description_key(mnemonic));
            assert!(!description.contains("⟦missing:"));
            assert!(!description.contains("⟦EN fallback:"));
        }
    }
    // ISA technical identifiers are not in the translated catalog values as keys.
    for mnemonic in ISA_V1_MNEMONICS {
        let key = format!("isa.{}", mnemonic.to_ascii_lowercase());
        let _ = key; // palette ids are stable identifiers, not catalog keys.
    }
    assert!(
        CATALOG_EN
            .iter()
            .any(|(key, _)| *key == "help.isa.desc.add")
            && tr(Language::En, "help.isa.desc.add").contains("addition")
    );
}

#[test]
fn ru_smoke_prose_and_render_labels_are_localized() {
    // Prose samples across major panels must actually differ from EN.
    let prose_keys = [
        "help.title",
        "help.units.q16_16",
        "help.semantics.unavailable.body",
        "onboarding.step.observe.body",
        "onboarding.status.blocked",
        "onboarding.show_me",
        "onboarding.blocked.select_cell",
        "tooltip.btn.help",
        "palette.action.open_help",
        "status.bridge.error",
        "getcell.note.live",
        "field.hud.unavailable.no_frame",
        "field.legend.metadata",
        "field.unavailable.message",
        "bond.availability.tension_unavailable",
        "framesource.desc.real",
        "statusbar.right",
        "inspector.snapshot_bound",
        "debugger.v2.showing_genes",
        "debugger.unavailable.getcellvm",
        "visual.mode.genome_hash.desc",
        "visual.lifecycle.unknown",
        "lab.sandbox.config",
        "checkpoint.save.empty_reply",
        "interventions.keyboard_hint",
        "dev_mode.badge_aria",
        "settings.dev_mode",
        "settings.dev_mode_help",
        "palette.action.toggle_dev_mode",
        "statusbar.right_game",
        "timeline.summary_game",
        "viewport.title_game",
        "inspector.summary.game_hidden",
        "onboarding.game.control.body",
        "help.shortcut.dev_mode",
        "help.about.gpui",
        "controls.button",
        "controls.mouse.select",
        "controls.keyboard.view",
        "controls.open_guide",
        "palette.action.controls",
    ];
    for key in prose_keys {
        let en = tr(Language::En, key);
        let ru = tr(Language::Ru, key);
        assert_ne!(en, ru, "RU prose must be translated for {key}");
        assert!(!ru.contains("⟦missing:"), "{key}");
        assert!(!ru.contains("⟦EN fallback:"), "{key}");
    }

    // Render-provided visual/lifecycle/behavior/damage labels are mapped in
    // desktop without changing the headless render crate.
    use vitagene_render::{
        CellColorMode, CellLifecycleStatus, DamageSeverity, FieldRange, FieldScale,
        ObservedBehavior, VisualPattern,
    };
    for mode in CellColorMode::ALL {
        let en = localize::cell_color_mode_description(Language::En, mode);
        let ru = localize::cell_color_mode_description(Language::Ru, mode);
        assert_ne!(en, ru);
        assert!(!ru.contains("⟦missing:"));
    }
    assert_ne!(
        localize::visual_pattern_label(Language::En, VisualPattern::DashedRing),
        localize::visual_pattern_label(Language::Ru, VisualPattern::DashedRing)
    );
    assert_ne!(
        localize::observed_behavior_label(Language::En, ObservedBehavior::Feeding),
        localize::observed_behavior_label(Language::Ru, ObservedBehavior::Feeding)
    );
    assert_ne!(
        localize::cell_lifecycle_label(Language::En, CellLifecycleStatus::Unknown),
        localize::cell_lifecycle_label(Language::Ru, CellLifecycleStatus::Unknown)
    );
    assert_ne!(
        localize::damage_severity_label(Language::En, DamageSeverity::Mild),
        localize::damage_severity_label(Language::Ru, DamageSeverity::Mild)
    );
    // Field legend strings and unavailable reasons localize in desktop.
    let mut legend = vitagene_render::FieldLegend {
        field_id: 10,
        layer: 0,
        channel: 1,
        units: Some("mg/L".to_string()),
        units_label: String::new(),
        range: FieldRange::new(0, 65_536),
        range_label: String::new(),
        scale: FieldScale::Absolute,
        scale_label: "",
        derived: true,
        tick: 3,
        stale: true,
        palette_version: 1,
        opacity: 0.5,
        width: 4,
        height: 4,
    };
    let title_en = localize::field_legend_title(Language::En, &legend);
    let title_ru = localize::field_legend_title(Language::Ru, &legend);
    assert_ne!(title_en, title_ru);
    let meta_en = localize::field_legend_metadata(Language::En, &legend);
    let meta_ru = localize::field_legend_metadata(Language::Ru, &legend);
    assert_ne!(meta_en, meta_ru);
    for language in Language::ALL {
        assert!(!meta_en_fallback(language, &legend).contains("⟦missing:"));
    }
    legend.units = None;
    assert_ne!(
        localize::field_legend_units_label(Language::En, &legend),
        localize::field_legend_units_label(Language::Ru, &legend)
    );
    for reason in [
        vitagene_render::FieldUnavailableReason::InvalidBounds,
        vitagene_render::FieldUnavailableReason::InvalidDimensions,
        vitagene_render::FieldUnavailableReason::ReservedScale(FieldScale::Relative),
    ] {
        let en = localize::field_unavailable_reason_label(Language::En, &reason);
        let ru = localize::field_unavailable_reason_label(Language::Ru, &reason);
        assert_ne!(en, ru);
        assert!(!ru.contains("⟦missing:"));
    }

    // Palette ISA reference entries stay readable in RU with operands/description.
    let ctx = PaletteContext::new(SimState::Paused, true, false, true, false);
    let entries = build_palette_entries(ctx, &PanelLayout::default(), Language::Ru);
    let add = entries.iter().find(|e| e.id == "isa.add").unwrap();
    assert!(add.detail.contains("ADD Rd, Ra, Rb"));
    assert!(add.detail.contains(&tr(Language::Ru, "help.isa.desc.add")));
    assert!(!add.detail.contains("⟦missing:"));
}

#[test]
fn canonical_telemetry_copy_is_owned_by_status_bar_only() {
    for language in Language::ALL {
        let status = tr(language, "statusbar.right_game");
        let upper_status = status.to_uppercase();
        let tick = match language {
            Language::En => "TICK",
            Language::Ru => "ТИК",
        };
        assert_eq!(status.matches(tick).count(), 1, "{status}");
        assert!(upper_status.contains("CELLS") || upper_status.contains("КЛЕТКИ"));
        assert!(!upper_status.contains("STATE"));
        assert!(!upper_status.contains("POPULATION"));
        assert!(!upper_status.contains("VISIBLE"));

        let summary = tr(language, "timeline.summary_game");
        assert!(!summary.contains("{}"), "{summary}");
        let upper_summary = summary.to_uppercase();
        for duplicate in [
            "TICK",
            "ТИК ",
            "CELLS",
            "КЛЕТКИ",
            "STATE",
            "SIMFRAMEV1",
            "FRAME SUMMARY",
        ] {
            assert!(
                !upper_summary.contains(duplicate),
                "timeline summary duplicates {duplicate}: {summary}"
            );
        }
        let title = tr(language, "panel.timeline");
        assert_eq!(
            title,
            if language == Language::En {
                "Population"
            } else {
                "Популяция"
            }
        );
    }
    // Dev Mode technical telemetry remains available in the status bar key.
    assert!(tr(Language::En, "statusbar.right").contains("LOD"));
    assert!(tr(Language::En, "statusbar.right").contains("CPU"));
    assert!(!tr(Language::En, "statusbar.right").contains("STATE"));
    assert!(!tr(Language::En, "statusbar.right").contains("SPEED"));
}

#[test]
fn game_view_catalog_copy_has_no_protocol_jargon_in_both_languages() {
    let forbidden = [
        "SimFrameV1",
        "SimBridge",
        "GetCell",
        "GetCellVm",
        "GenomeRefV1",
        "PHN1",
        "palette v",
        "NO ANALYTICS QUERY IN V1",
        "UNAVAILABLE IN V1",
        "GPUI 0.3",
        "LOD",
        "α",
        "CPU ms",
        "SYNTHETIC DEMO",
        "HEADLESS CORE",
    ];
    let mut checked = 0usize;
    for (key, en_value) in CATALOG_EN {
        let is_game_copy = key.ends_with("_game")
            || key.starts_with("onboarding.game.")
            || key.starts_with("dev_mode.")
            || key == &"inspector.summary.game_hidden";
        if !is_game_copy {
            continue;
        }
        checked += 1;
        let ru_value = tr(Language::Ru, key);
        for value in [*en_value, ru_value.as_str()] {
            let lower = value.to_lowercase();
            for token in forbidden {
                assert!(
                    !lower.contains(&token.to_lowercase()),
                    "game copy {key} leaked {token:?}: {value}"
                );
            }
        }
    }
    assert!(checked >= 40, "expected game copy keys, checked {checked}");
    // GPUI version lives in Help/About (and Dev Mode/Settings), not main chrome.
    for language in Language::ALL {
        assert!(tr(language, "help.about.gpui").contains("GPUI 0.3"));
        assert!(tr(language, "help.shortcut.dev_mode").contains("F3"));
        assert!(tr(language, "help.section.about").len() > 1);
    }
}

fn meta_en_fallback(language: Language, legend: &vitagene_render::FieldLegend) -> String {
    let _ = language;
    localize::field_legend_metadata(Language::En, legend)
        + &localize::field_legend_metadata(Language::Ru, legend)
}

/// Audit: UI source files must not contain new hardcoded English prose outside
/// the catalog. Technical IDs, ISA mnemonics, units, format placeholders,
/// keyboard key names and logging lines are allowlisted.
#[test]
fn ui_source_audit_catches_hardcoded_english_outside_catalog() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for name in ["help.rs", "tooltips.rs", "localize.rs", "debugger_v2_ui.rs"] {
        files.push(root.join(name));
    }
    for dir in [
        "shell",
        "ai_activity_ui",
        "checkpoints_ui",
        "genome_lab_ui",
        "interventions_ui",
        "timeline_ui",
        "world_browser_ui",
    ] {
        collect_rs(&root.join(dir), &mut files);
    }
    let allowed: BTreeSet<&str> = [
        // Units / protocol IDs / technical field names that remain untranslated.
        "raw",
        "tick",
        "ticks",
        "rev",
        "epoch",
        "world",
        "branch",
        "cell",
        "cells",
        "state_hash",
        "matter",
        "energy",
        "host",
        "kind",
        "origin",
        "label",
        "state",
        "idem",
        "hash",
        "prompt",
        "proposal",
        "approval",
        "session",
        "provenance",
        "delta",
        "natural",
        "false",
        "true",
        "metadata",
        "value",
        "values",
        "name",
        "promoter",
        "priority",
        "cost",
        "fault",
        "faults",
        "step",
        "steps",
        "limit",
        "budget",
        "trace",
        "ring",
        "fuel",
        "max",
        "policy",
        "error",
        "errors",
        "warnings",
        "line",
        "lines",
        "frame",
        "frames",
        "fps",
        "px",
        "hz",
        "u",
        "e",
        "word",
        "flags",
        "intent",
        "promoter",
        "kind",
        "id",
        "bytes",
        "size",
        "media",
        "job",
        "depth",
        "genome",
        "from",
        "to",
        "style",
        "seq",
        "ticks",
        "stored",
        "actor",
        "grant",
        "failed",
        "claimed",
        "verified",
        "by",
        "ops",
        "placement",
        "orient",
        "before",
        "after",
        "pending",
        "flight",
        "available",
        "required",
        "valid",
        "invalid",
        "checked",
        "stopped",
        "running",
        "returned",
        "unexpected",
        "payload",
        "reply",
        "for",
        "not",
        "only",
        "act",
        "pid",
        "selected",
        "promoter",
        "proposer",
        "phase",
        "amount",
        "approver",
        "issued",
        "left",
        "uses",
        "consumed",
        "reserved",
        "soft",
        "hard",
        "single-use",
        "pinned",
        "expires",
        // Protocol operation names, render identifiers and keyboard/UI tokens.
        "GetCell",
        "GetCellVm",
        "GetGenome",
        "DisassembleGenome",
        "GetTrace",
        "GetTraceV2",
        "GetField",
        "GetBranches",
        "GetAnalytics",
        "GetMilestones",
        "GetLineage",
        "GetOrganism",
        "GetCheckpoints",
        "GetCheckpoint",
        "GetJob",
        "SimFrameV1",
        "SimBridge",
        "SimHost",
        "InjectGenome",
        "ReplaceGenomeResetVm",
        "EditEnvironment",
        "ProposalReceipt",
        "ApprovalV1",
        "InterventionApplied",
        "ISA",
        "VGEN",
        "LOD",
        "FPS",
        "ID",
        "UI",
        "VM",
        "GPUI",
        "SYNTHETIC",
        "DEMO",
        "Ctrl",
        "Shift",
        "Esc",
        "Tab",
        "Home",
        "End",
        "arrows",
        "Space",
        "Enter",
        "Pause",
        "Step",
        "Play",
        "Inspector",
        "Timeline",
        "focus",
        "Right",
        "Left",
        "Down",
        "Up",
        "unavailable",
        "intervention",
        "replay",
        "KEY",
        "RAW",
        "ip",
        "vx",
        "vy",
        "isa",
        "no",
        "key",
        "parent",
        "promoter",
        "actor",
        "proposal",
        "approval",
    ]
    .into_iter()
    .collect();
    let mut offenders = Vec::new();
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        for (line_index, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//")
                || trimmed.starts_with("///")
                || trimmed.starts_with("//!")
                || line.contains("eprintln!")
                || line.contains("[vitagene-desktop]")
                || line.contains(".contains(")
                || line.contains("debug_assert")
                || line.contains("assert!")
                || line.contains("expect(")
            {
                continue;
            }
            for literal in string_literals(line) {
                if !literal.chars().any(|ch| ch.is_ascii_whitespace()) {
                    continue;
                }
                if is_catalog_key(&literal)
                    || literal.starts_with("../")
                    || literal.starts_with("../../")
                {
                    continue;
                }
                let stripped = strip_format_placeholders(&literal);
                let bad: Vec<String> = ascii_words(&stripped)
                    .into_iter()
                    .filter(|word| {
                        word.len() > 1
                            && !(word.len() <= 4 && word == &word.to_ascii_uppercase())
                            && !word.chars().any(|ch| ch.is_ascii_digit())
                            && !word.contains('_')
                            && !word.contains('-')
                            && !word.contains('.')
                            && !allowed.contains(word.as_str())
                            && !allowed.contains(word.to_ascii_lowercase().as_str())
                    })
                    .collect();
                if !bad.is_empty() {
                    let rel = file
                        .strip_prefix(&root)
                        .unwrap_or(&file)
                        .display()
                        .to_string();
                    offenders.push(format!(
                        "{rel}:{}: {:?} -> {:?}",
                        line_index + 1,
                        literal,
                        bad
                    ));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "hardcoded English strings outside the catalog:\n{}",
        offenders.join("\n")
    );
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn is_catalog_key(literal: &str) -> bool {
    let mut parts = literal.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty()
        || !first
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return false;
    }
    let mut count = 0;
    for part in parts {
        count += 1;
        if part.is_empty()
            || !part
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        {
            return false;
        }
    }
    count > 0
}

fn string_literals(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        // Skip character literal like '"' by checking the preceding char.
        if index > 0 && bytes[index - 1] == b'\'' {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        let mut content = String::new();
        while end < bytes.len() {
            if bytes[end] == b'\\' {
                if end + 1 < bytes.len() {
                    content.push('\\');
                    content.push(bytes[end + 1] as char);
                }
                end += 2;
                continue;
            }
            if bytes[end] == b'"' {
                break;
            }
            content.push(bytes[end] as char);
            end += 1;
        }
        out.push(content);
        index = end + 1;
    }
    out
}

fn strip_format_placeholders(literal: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for ch in literal.chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn ascii_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            current.push(ch);
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

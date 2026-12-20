//! Localized mappings for render-provided labels and enum names.
//!
//! `vitagene-render` stays UI-agnostic and keeps its deterministic English
//! headless labels/IDs unchanged. The desktop maps those enums and formatted
//! legends to catalog keys here so every visible string follows the active
//! EN/RU UI language without changing headless behaviour.

use vitagene_render::{
    BondOverlayAvailability, CELL_PALETTE_VERSION, CellColorMode, CellLifecycleStatus,
    CellVisualInput, CellVisualStyle, CellWallShape, DamageSeverity, FieldLegend, FieldOverlayPlan,
    FieldRange, FieldScale, FieldUnavailable, FieldUnavailableReason, MAX_FIELD_HEATMAP_PIXELS,
    ObservedBehavior, PALETTE_SLOTS, PhenotypeVisual, VisualPattern,
    damage_fraction_from_integrity, digest_short_hex, energy_fraction, genome_palette_slot,
};

use crate::i18n::{Language, tr, tr_fmt};

pub const fn cell_color_mode_description_key(mode: CellColorMode) -> &'static str {
    match mode {
        CellColorMode::GenomeHash => "visual.mode.genome_hash.desc",
        CellColorMode::PhenotypeNatural => "visual.mode.phenotype_natural.desc",
        CellColorMode::EnergyRawEmax => "visual.mode.energy_raw_emax.desc",
        CellColorMode::DamageVsMutation => "visual.mode.damage_vs_mutation.desc",
        CellColorMode::ObservedBehavior => "visual.mode.observed_behavior.desc",
    }
}

pub const fn cell_wall_shape_label_key(shape: CellWallShape) -> &'static str {
    match shape {
        CellWallShape::Round => "visual.shape.round",
        CellWallShape::Wavy => "visual.shape.wavy",
        CellWallShape::Lobed => "visual.shape.lobed",
        CellWallShape::Rod => "visual.shape.rod",
        CellWallShape::Polygon => "visual.shape.polygon",
    }
}

pub fn cell_wall_shape_label(lang: Language, shape: CellWallShape) -> String {
    tr(lang, cell_wall_shape_label_key(shape))
}

/// Formats the localized phenotype pigment/shape summary used by Inspector
/// and Genome Lab blocks.
pub fn phenotype_summary_label(lang: Language, visual: &PhenotypeVisual) -> String {
    tr_fmt(
        lang,
        "phenotype.summary",
        &[
            &visual.color().r.to_string(),
            &visual.color().g.to_string(),
            &visual.color().b.to_string(),
            &cell_wall_shape_label(lang, visual.shape()),
            &format!("{:.0}", visual.wall_thickness_ratio() * 100.0),
            &format!("{:.0}", visual.wall_waviness_norm() * 100.0),
            &visual.palette_version.to_string(),
        ],
    )
}

pub fn cell_color_mode_description(lang: Language, mode: CellColorMode) -> String {
    tr(lang, cell_color_mode_description_key(mode))
}

pub const fn visual_pattern_label_key(pattern: VisualPattern) -> &'static str {
    match pattern {
        VisualPattern::Solid => "visual.pattern.solid",
        VisualPattern::Ring => "visual.pattern.ring",
        VisualPattern::SegmentedRing => "visual.pattern.segmented_ring",
        VisualPattern::DashedRing => "visual.pattern.dashed_ring",
        VisualPattern::DoubleOutline => "visual.pattern.double_outline",
        VisualPattern::Hatch => "visual.pattern.hatch",
        VisualPattern::CrossGlyph => "visual.pattern.cross_glyph",
    }
}

pub fn visual_pattern_label(lang: Language, pattern: VisualPattern) -> String {
    tr(lang, visual_pattern_label_key(pattern))
}

pub const fn observed_behavior_label_key(behavior: ObservedBehavior) -> &'static str {
    match behavior {
        ObservedBehavior::Quiescent => "visual.behavior.quiescent",
        ObservedBehavior::Motile => "visual.behavior.motile",
        ObservedBehavior::Dividing => "visual.behavior.dividing",
        ObservedBehavior::Signaling => "visual.behavior.signaling",
        ObservedBehavior::Transporting => "visual.behavior.transporting",
        ObservedBehavior::Repairing => "visual.behavior.repairing",
        ObservedBehavior::Photosynthesis => "visual.behavior.photosynthesis",
        ObservedBehavior::Feeding => "visual.behavior.feeding",
        ObservedBehavior::Striking => "visual.behavior.striking",
        ObservedBehavior::Recycling => "visual.behavior.recycling",
        ObservedBehavior::Bonded => "visual.behavior.bonded",
        ObservedBehavior::Newborn => "visual.behavior.newborn",
        ObservedBehavior::Reinforcing => "visual.behavior.reinforcing",
        ObservedBehavior::ReleasingToxin => "visual.behavior.toxin_release",
        ObservedBehavior::TakingUpToxin => "visual.behavior.toxin_uptake",
        ObservedBehavior::Detoxifying => "visual.behavior.detox",
    }
}

pub fn observed_behavior_label(lang: Language, behavior: ObservedBehavior) -> String {
    tr(lang, observed_behavior_label_key(behavior))
}

pub const fn cell_lifecycle_label_key(status: CellLifecycleStatus) -> &'static str {
    match status {
        CellLifecycleStatus::Alive => "visual.lifecycle.alive",
        CellLifecycleStatus::Dividing => "visual.lifecycle.dividing",
        CellLifecycleStatus::Dead => "visual.lifecycle.dead",
        CellLifecycleStatus::Quiescent => "visual.lifecycle.quiescent",
        CellLifecycleStatus::Unknown => "visual.lifecycle.unknown",
    }
}

pub fn cell_lifecycle_label(lang: Language, status: CellLifecycleStatus) -> String {
    tr(lang, cell_lifecycle_label_key(status))
}

pub const fn damage_severity_label_key(severity: DamageSeverity) -> &'static str {
    match severity {
        DamageSeverity::None => "visual.damage.none",
        DamageSeverity::Mild => "visual.damage.mild",
        DamageSeverity::Pronounced => "visual.damage.pronounced",
        DamageSeverity::Critical => "visual.damage.critical",
    }
}

pub fn damage_severity_label(lang: Language, severity: DamageSeverity) -> String {
    tr(lang, damage_severity_label_key(severity))
}

/// Localized primary label for a computed cell visual style. Mirrors the
/// deterministic formatting in `compute_cell_visual` while translating prose.
pub fn cell_visual_label(
    lang: Language,
    style: &CellVisualStyle,
    input: &CellVisualInput,
) -> String {
    match style.mode {
        CellColorMode::GenomeHash => match input.genome_digest {
            Some(digest) => tr_fmt(
                lang,
                "visual.label.genome",
                &[
                    &digest_short_hex(&digest),
                    &genome_palette_slot(&digest, CELL_PALETTE_VERSION).to_string(),
                    &PALETTE_SLOTS.to_string(),
                    &CELL_PALETTE_VERSION.to_string(),
                ],
            ),
            None => tr_fmt(
                lang,
                "visual.label.genome_unavailable",
                &[&CELL_PALETTE_VERSION.to_string()],
            ),
        },
        CellColorMode::PhenotypeNatural => match input.phenotype.or(style.phenotype) {
            Some(phenotype) => tr_fmt(
                lang,
                "visual.label.phenotype",
                &[
                    &phenotype.color().r.to_string(),
                    &phenotype.color().g.to_string(),
                    &phenotype.color().b.to_string(),
                    &cell_wall_shape_label(lang, phenotype.shape()),
                    &format!("{:.0}", phenotype.wall_thickness_ratio() * 100.0),
                    &format!("{:.0}", phenotype.wall_waviness_norm() * 100.0),
                    &phenotype.palette_version.to_string(),
                ],
            ),
            None => tr_fmt(
                lang,
                "visual.label.phenotype_unavailable",
                &[&style.palette_version.to_string()],
            ),
        },
        CellColorMode::EnergyRawEmax => match (input.energy_q16_16, input.energy_capacity_q16_16) {
            (Some(energy), Some(capacity)) if capacity > 0 => {
                let fraction = energy_fraction(energy, capacity).unwrap_or(0.0);
                tr_fmt(
                    lang,
                    "visual.label.energy",
                    &[
                        &energy.to_string(),
                        &capacity.to_string(),
                        &format!("{:.1}", fraction * 100.0),
                    ],
                )
            }
            (Some(energy), Some(capacity)) => tr_fmt(
                lang,
                "visual.label.energy_invalid",
                &[&energy.to_string(), &capacity.to_string()],
            ),
            (Some(energy), None) => tr_fmt(
                lang,
                "visual.label.energy_no_capacity",
                &[&energy.to_string()],
            ),
            (None, _) => tr(lang, "visual.label.energy_absent"),
        },
        CellColorMode::DamageVsMutation => match input.integrity_q16_16 {
            Some(integrity) => {
                let fraction = damage_fraction_from_integrity(integrity);
                let severity = DamageSeverity::from_fraction(fraction);
                tr_fmt(
                    lang,
                    "visual.label.damage",
                    &[
                        &format!("{:.0}", fraction * 100.0),
                        &damage_severity_label(lang, severity),
                        &integrity.to_string(),
                    ],
                )
            }
            None => tr(lang, "visual.label.damage_unavailable"),
        },
        CellColorMode::ObservedBehavior => match input.observed_behavior {
            Some(behavior) => tr_fmt(
                lang,
                "visual.label.behavior",
                &[behavior.glyph(), &observed_behavior_label(lang, behavior)],
            ),
            None => tr(lang, "visual.label.behavior_unavailable"),
        },
    }
}

/// Localized secondary channel label (mutation marker) for damage mode.
pub fn cell_visual_secondary_label(
    lang: Language,
    mode: CellColorMode,
    input: &CellVisualInput,
) -> Option<String> {
    if mode != CellColorMode::DamageVsMutation {
        return None;
    }
    Some(match input.mutation_marker {
        Some(true) => tr(lang, "visual.label.mutation_marker"),
        Some(false) => tr(lang, "visual.label.no_mutation_marker"),
        None => tr(lang, "visual.label.mutation_unavailable"),
    })
}

/// Localized unavailable reason for a computed cell visual style.
pub fn cell_visual_unavailable_reason(
    lang: Language,
    style: &CellVisualStyle,
    input: &CellVisualInput,
) -> Option<String> {
    let key = match style.mode {
        CellColorMode::GenomeHash => "visual.reason.genome_digest_unavailable",
        CellColorMode::PhenotypeNatural => "visual.reason.phenotype_unavailable",
        CellColorMode::EnergyRawEmax => match (input.energy_q16_16, input.energy_capacity_q16_16) {
            (Some(_), Some(capacity)) if capacity <= 0 => "visual.reason.energy_capacity_invalid",
            (Some(_), None) => "visual.reason.energy_capacity_unavailable",
            (None, _) => "visual.reason.energy_raw_unavailable",
            _ => return None,
        },
        CellColorMode::DamageVsMutation => {
            if style.available {
                if input.integrity_q16_16.is_none() {
                    "visual.reason.integrity_unavailable"
                } else {
                    return None;
                }
            } else {
                "visual.reason.integrity_and_mutation_unavailable"
            }
        }
        CellColorMode::ObservedBehavior => "visual.reason.observed_behavior_unavailable",
    };
    Some(tr(lang, key))
}

pub const fn field_scale_key(scale: FieldScale) -> &'static str {
    match scale {
        FieldScale::Absolute => "field_scale.absolute",
        FieldScale::Relative => "field_scale.relative_reserved",
        FieldScale::Log => "field_scale.log_reserved",
    }
}

pub fn field_legend_units_label(lang: Language, legend: &FieldLegend) -> String {
    match legend
        .units
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(units) => units.to_string(),
        None => tr(lang, "field.units_unavailable"),
    }
}

pub fn field_legend_range_label(lang: Language, range: FieldRange) -> String {
    if !range.is_valid() {
        return tr_fmt(
            lang,
            "field.range_invalid",
            &[&range.min.to_string(), &range.max.to_string()],
        );
    }
    let min = f64::from(range.min) / 65536.0;
    let max = f64::from(range.max) / 65536.0;
    tr_fmt(
        lang,
        "field.range_valid",
        &[
            &range.min.to_string(),
            &range.max.to_string(),
            &format!("{min:.4}"),
            &format!("{max:.4}"),
        ],
    )
}

pub fn field_legend_title(lang: Language, legend: &FieldLegend) -> String {
    tr_fmt(
        lang,
        "field.legend.title",
        &[
            &legend.field_id.to_string(),
            &legend.layer.to_string(),
            &legend.channel.to_string(),
            &legend.palette_version.to_string(),
        ],
    )
}

pub fn field_legend_metadata(lang: Language, legend: &FieldLegend) -> String {
    let staleness = if legend.stale {
        tr_fmt(lang, "field.legend.stale", &[&legend.tick.to_string()])
    } else {
        String::new()
    };
    tr_fmt(
        lang,
        "field.legend.metadata",
        &[
            &field_legend_units_label(lang, legend),
            &tr(lang, field_scale_key(legend.scale)),
            &field_legend_range_label(lang, legend.range),
            &tr(
                lang,
                if legend.derived {
                    "field.legend.yes"
                } else {
                    "field.legend.no"
                },
            ),
            &legend.tick.to_string(),
            &staleness,
            &legend.width.to_string(),
            &legend.height.to_string(),
            &format!("{:.2}", legend.opacity),
        ],
    )
}

pub fn field_size_limit(lang: Language, width: u32, height: u32) -> String {
    tr_fmt(
        lang,
        "field.unavailable.too_large",
        &[
            &width.to_string(),
            &height.to_string(),
            &MAX_FIELD_HEATMAP_PIXELS.to_string(),
        ],
    )
}

pub fn field_unavailable_reason_label(lang: Language, reason: &FieldUnavailableReason) -> String {
    match reason {
        FieldUnavailableReason::InvalidBounds => tr(lang, "field.unavailable.invalid_bounds"),
        FieldUnavailableReason::InvalidDimensions => {
            tr(lang, "field.unavailable.invalid_dimensions")
        }
        FieldUnavailableReason::TooLarge { width, height } => {
            field_size_limit(lang, u32::from(*width), u32::from(*height))
        }
        FieldUnavailableReason::ValueCountMismatch { expected, actual } => tr_fmt(
            lang,
            "field.unavailable.value_count_mismatch",
            &[&actual.to_string(), &expected.to_string()],
        ),
        FieldUnavailableReason::InvalidRange { min, max } => tr_fmt(
            lang,
            "field.unavailable.invalid_range",
            &[&min.to_string(), &max.to_string()],
        ),
        FieldUnavailableReason::ReservedScale(scale) => tr_fmt(
            lang,
            "field.unavailable.reserved_scale",
            &[&tr(lang, field_scale_key(*scale))],
        ),
        FieldUnavailableReason::InvalidOpacity => tr(lang, "field.unavailable.invalid_opacity"),
    }
}

pub fn field_unavailable_message(lang: Language, unavailable: &FieldUnavailable) -> String {
    tr_fmt(
        lang,
        "field.unavailable.message",
        &[
            &unavailable.field_id.to_string(),
            &unavailable.layer.to_string(),
            &field_unavailable_reason_label(lang, &unavailable.reason),
        ],
    )
}

pub fn field_plan_summary<T>(lang: Language, plan: &FieldOverlayPlan<T>) -> String {
    if plan.active.is_empty() {
        if let Some(first) = plan.unavailable.first() {
            return field_unavailable_message(lang, first);
        }
        return tr(lang, "field.plan.no_layers");
    }
    tr_fmt(
        lang,
        "field.plan.active",
        &[
            &plan.active.len().to_string(),
            &plan.requested_layers.to_string(),
            &plan.max_layers.to_string(),
            &vitagene_render::MAX_FIELD_OVERLAY_LAYERS.to_string(),
            &plan.unavailable.len().to_string(),
            &plan.skipped_due_to_limit.len().to_string(),
        ],
    )
}

/// Localized bond availability rows paired with their availability flag.
pub fn bond_availability_lines(
    lang: Language,
    availability: &BondOverlayAvailability,
) -> Vec<(bool, String)> {
    let endpoints_available = !availability.endpoints.contains("Unavailable")
        && !availability.endpoints.contains("cell centers");
    let endpoints_key = if availability.endpoints.contains("supplied") {
        "bond.availability.endpoints_points"
    } else {
        "bond.availability.endpoints_centers"
    };
    let tension_available = !availability.tension.contains("Unavailable");
    let signal_available = !availability.signal.contains("Unavailable");
    let transport_available = !availability.transport.contains("Unavailable");
    vec![
        (endpoints_available, tr(lang, endpoints_key)),
        (
            tension_available,
            tr(
                lang,
                if tension_available {
                    "bond.availability.tension_available"
                } else {
                    "bond.availability.tension_unavailable"
                },
            ),
        ),
        (
            signal_available,
            tr(
                lang,
                if signal_available {
                    "bond.availability.signal_available"
                } else {
                    "bond.availability.signal_unavailable"
                },
            ),
        ),
        (
            transport_available,
            tr(
                lang,
                if transport_available {
                    "bond.availability.transport_available"
                } else {
                    "bond.availability.transport_unavailable"
                },
            ),
        ),
    ]
}

pub fn bond_strain_note(lang: Language) -> String {
    tr(lang, "bond.strain_note")
}

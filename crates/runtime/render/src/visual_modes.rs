//! Explicit cell colour modes and non-colour visual encodings.
//!
//! Implements `docs/research/visual-encoding.md` §3 and `08-ux-ui` §08.8:
//! - one explicit, versioned colour mode at a time (genome hash, energy
//!   raw/Emax, damage vs mutation, observed behaviour);
//! - genome colour is a deterministic function of the canonical digest and
//!   `palette_version`, independent of cell order and never consuming RNG;
//! - energy is shown as raw / `E_max` only when a capacity exists, otherwise
//!   the raw value stays visible and normalization is `Unavailable`;
//! - damage (`integrity`) and mutation are separate channels (different glyph,
//!   colour and text) and never share one meaning;
//! - observed behaviour uses explicit observable labels only — there are no
//!   `Predator`/`Worker`/`Queen`/`Soldier` role classes anywhere;
//! - every visual style carries a text label, a glyph and a pattern so status
//!   is never communicated by colour alone.

use crate::GLOW_PALETTE;
use crate::atlas::Rgb8;
use crate::phenotype_visual::{PHENOTYPE_PALETTE_VERSION, PhenotypeVisual};

/// Version of the cell colour function and categorical palette mapping.
pub const CELL_PALETTE_VERSION: u16 = 1;

/// Explicit primary cell colour mode (UI-local, never persisted in the world).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CellColorMode {
    GenomeHash,
    #[default]
    PhenotypeNatural,
    EnergyRawEmax,
    DamageVsMutation,
    ObservedBehavior,
}

impl CellColorMode {
    /// All selectable modes in UI order.
    pub const ALL: [Self; 5] = [
        Self::GenomeHash,
        Self::PhenotypeNatural,
        Self::EnergyRawEmax,
        Self::DamageVsMutation,
        Self::ObservedBehavior,
    ];

    /// Short, non-colour UI label.
    pub const fn label(self) -> &'static str {
        match self {
            CellColorMode::GenomeHash => "GENOME HASH",
            CellColorMode::PhenotypeNatural => "PHENOTYPE NATURAL",
            CellColorMode::EnergyRawEmax => "ENERGY raw / E_max",
            CellColorMode::DamageVsMutation => "DAMAGE vs MUTATION",
            CellColorMode::ObservedBehavior => "OBSERVED BEHAVIOR",
        }
    }

    /// Non-colour glyph/badge for the mode.
    pub const fn glyph(self) -> &'static str {
        match self {
            CellColorMode::GenomeHash => "◈",
            CellColorMode::PhenotypeNatural => "❖",
            CellColorMode::EnergyRawEmax => "E",
            CellColorMode::DamageVsMutation => "△",
            CellColorMode::ObservedBehavior => "◎",
        }
    }

    /// Honest explanation of the data source and what is unavailable in v1.
    pub const fn description(self) -> &'static str {
        match self {
            CellColorMode::GenomeHash => {
                "Deterministic digest hash + palette_version; frame cells without a digest stay unresolved (GetCell carries digest for the selected cell only)."
            }
            CellColorMode::PhenotypeNatural => {
                "Pigment mix from the PHN1 phenotype cassette (warm/cool/dark/sat) with wall thickness and membrane shapes; GenomeHash stays diagnostic. Shape/wall are cosmetic in v1 and never change collision radius."
            }
            CellColorMode::EnergyRawEmax => {
                "Raw energy and raw/Emax fraction when capacity is supplied; Emax is absent from SimFrameV1/CellDetailsV1 so normalization is Unavailable."
            }
            CellColorMode::DamageVsMutation => {
                "Integrity damage and genome mutation use separate glyph/colour/text channels; mutation DTO is not available in v1."
            }
            CellColorMode::ObservedBehavior => {
                "Recent actions and current bonds from the simulation frame. A cell can change colour as it changes behaviour."
            }
        }
    }

    /// Next mode in UI cycling order.
    pub const fn next(self) -> Self {
        match self {
            CellColorMode::GenomeHash => CellColorMode::PhenotypeNatural,
            CellColorMode::PhenotypeNatural => CellColorMode::EnergyRawEmax,
            CellColorMode::EnergyRawEmax => CellColorMode::DamageVsMutation,
            CellColorMode::DamageVsMutation => CellColorMode::ObservedBehavior,
            CellColorMode::ObservedBehavior => CellColorMode::GenomeHash,
        }
    }
}

/// Non-colour pattern channel (rendered as outline style/text; dashed strokes
/// depend on GPUI 0.3 `PathBuilder` support and are reported as shapes/labels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisualPattern {
    Solid,
    Ring,
    SegmentedRing,
    DashedRing,
    DoubleOutline,
    Hatch,
    CrossGlyph,
}

impl VisualPattern {
    pub const fn label(self) -> &'static str {
        match self {
            VisualPattern::Solid => "solid",
            VisualPattern::Ring => "ring",
            VisualPattern::SegmentedRing => "segmented ring",
            VisualPattern::DashedRing => "dashed ring",
            VisualPattern::DoubleOutline => "double outline",
            VisualPattern::Hatch => "hatch",
            VisualPattern::CrossGlyph => "cross glyph",
        }
    }
}

/// Observable behaviour labels only (no engine roles/species classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObservedBehavior {
    Quiescent,
    Motile,
    Dividing,
    Signaling,
    Transporting,
    Repairing,
    Photosynthesis,
    Feeding,
    Striking,
    Recycling,
    Bonded,
    Newborn,
    Reinforcing,
    ReleasingToxin,
    TakingUpToxin,
    Detoxifying,
}

impl ObservedBehavior {
    pub const ALL: [Self; 16] = [
        Self::Quiescent,
        Self::Motile,
        Self::Dividing,
        Self::Signaling,
        Self::Transporting,
        Self::Repairing,
        Self::Photosynthesis,
        Self::Feeding,
        Self::Striking,
        Self::Recycling,
        Self::Bonded,
        Self::Newborn,
        Self::Reinforcing,
        Self::ReleasingToxin,
        Self::TakingUpToxin,
        Self::Detoxifying,
    ];

    pub const fn palette_slot(self) -> u8 {
        match self {
            Self::Photosynthesis => 1,
            Self::Feeding | Self::Striking => 3,
            Self::Recycling => 6,
            Self::Reinforcing => 5,
            Self::ReleasingToxin => 7,
            Self::TakingUpToxin => 6,
            Self::Detoxifying => 0,
            Self::Bonded | Self::Transporting => 0,
            Self::Newborn => 2,
            Self::Quiescent => 4,
            _ => self as u8 % crate::PALETTE_SLOTS,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ObservedBehavior::Quiescent => "quiescent",
            ObservedBehavior::Motile => "motile",
            ObservedBehavior::Dividing => "dividing",
            ObservedBehavior::Signaling => "signaling",
            ObservedBehavior::Transporting => "transporting",
            ObservedBehavior::Repairing => "repairing",
            Self::Photosynthesis => "photosynthesis",
            Self::Feeding => "contact feeding",
            Self::Striking => "attack",
            Self::Recycling => "detritus digestion",
            Self::Bonded => "bonded",
            Self::Newborn => "newborn",
            Self::Reinforcing => "membrane reinforcement",
            Self::ReleasingToxin => "toxin release",
            Self::TakingUpToxin => "toxin uptake",
            Self::Detoxifying => "toxin breakdown",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            ObservedBehavior::Quiescent => "·",
            ObservedBehavior::Motile => "→",
            ObservedBehavior::Dividing => "÷",
            ObservedBehavior::Signaling => "≋",
            ObservedBehavior::Transporting => "⇄",
            ObservedBehavior::Repairing => "✚",
            Self::Photosynthesis => "☀",
            Self::Feeding => "◈",
            Self::Striking => "✦",
            Self::Recycling => "↻",
            Self::Bonded => "∞",
            Self::Newborn => "✧",
            Self::Reinforcing => "⬡",
            Self::ReleasingToxin => "⁂",
            Self::TakingUpToxin => "↓",
            Self::Detoxifying => "◇",
        }
    }

    pub const fn pattern(self) -> VisualPattern {
        match self {
            ObservedBehavior::Quiescent => VisualPattern::Solid,
            ObservedBehavior::Motile => VisualPattern::Ring,
            ObservedBehavior::Dividing => VisualPattern::DoubleOutline,
            ObservedBehavior::Signaling => VisualPattern::DashedRing,
            ObservedBehavior::Transporting => VisualPattern::Hatch,
            ObservedBehavior::Repairing => VisualPattern::CrossGlyph,
            Self::Photosynthesis | Self::Bonded | Self::Recycling => VisualPattern::Solid,
            Self::Feeding | Self::Striking | Self::Newborn => VisualPattern::Ring,
            Self::Reinforcing => VisualPattern::DoubleOutline,
            Self::ReleasingToxin => VisualPattern::DashedRing,
            Self::TakingUpToxin => VisualPattern::Hatch,
            Self::Detoxifying => VisualPattern::DoubleOutline,
        }
    }
}

/// Lifecycle status supplied by the core; UI never guesses it from energy or
/// velocity. `Unknown` means the frame/DTO lacks a status catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CellLifecycleStatus {
    Alive,
    Dividing,
    Dead,
    Quiescent,
    #[default]
    Unknown,
}

impl CellLifecycleStatus {
    pub const ALL: [Self; 5] = [
        Self::Alive,
        Self::Dividing,
        Self::Dead,
        Self::Quiescent,
        Self::Unknown,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            CellLifecycleStatus::Alive => "ALIVE",
            CellLifecycleStatus::Dividing => "DIVIDING",
            CellLifecycleStatus::Dead => "DEAD / NOT IN CURRENT FRAME",
            CellLifecycleStatus::Quiescent => "QUIESCENT",
            CellLifecycleStatus::Unknown => "STATUS Unavailable (no lifecycle DTO in v1)",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            CellLifecycleStatus::Alive => "✓",
            CellLifecycleStatus::Dividing => "÷",
            CellLifecycleStatus::Dead => "✖",
            CellLifecycleStatus::Quiescent => "‖",
            CellLifecycleStatus::Unknown => "◇",
        }
    }

    pub const fn pattern(self) -> VisualPattern {
        match self {
            CellLifecycleStatus::Alive => VisualPattern::Solid,
            CellLifecycleStatus::Dividing => VisualPattern::DoubleOutline,
            CellLifecycleStatus::Dead => VisualPattern::CrossGlyph,
            CellLifecycleStatus::Quiescent => VisualPattern::Ring,
            CellLifecycleStatus::Unknown => VisualPattern::DashedRing,
        }
    }

    pub const fn is_available(self) -> bool {
        !matches!(self, CellLifecycleStatus::Unknown)
    }
}

/// Data available for one cell when computing its visual style.
///
/// All fields are optional: absence means `Unavailable`, never zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellVisualInput {
    pub genome_digest: Option<[u8; 32]>,
    pub energy_q16_16: Option<i32>,
    /// `E_max` capacity in raw Q16.16 units, when supplied by the model/DTO.
    pub energy_capacity_q16_16: Option<i32>,
    pub integrity_q16_16: Option<i32>,
    /// Explicit mutation marker/event; `false` means "known false".
    pub mutation_marker: Option<bool>,
    pub observed_behavior: Option<ObservedBehavior>,
    /// Derived visual phenotype (`VisualPhenotypeV1`/PHN1) when available.
    pub phenotype: Option<PhenotypeVisual>,
}

/// Complete non-colour + colour description of one cell in a colour mode.
#[derive(Debug, Clone, PartialEq)]
pub struct CellVisualStyle {
    pub mode: CellColorMode,
    pub palette_version: u16,
    /// `true` only when the mode's primary data is present.
    pub available: bool,
    pub color: Rgb8,
    /// Visual intensity in `0.0..=1.0` for glow/alpha modulation.
    pub intensity: f32,
    pub label: String,
    pub glyph: &'static str,
    pub pattern: VisualPattern,
    pub secondary_glyph: Option<&'static str>,
    pub secondary_color: Option<Rgb8>,
    pub secondary_label: Option<String>,
    pub unavailable_reason: Option<&'static str>,
    /// Phenotype fields attached when `PhenotypeNatural` has data.
    pub phenotype: Option<PhenotypeVisual>,
}

/// Deterministic 64-bit visual hash (FNV-1a + splitmix64 finalizer).
pub fn stable_visual_hash(domain: &[u8], palette_version: u16, digest: &[u8; 32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in domain
        .iter()
        .chain(palette_version.to_le_bytes().iter())
        .chain(digest.iter())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut mixed = hash.wrapping_add(0x9e37_79b9_7f4a_7c15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

/// Deterministic palette slot `0..8` for a genome digest and palette version.
///
/// The palette version rotates the slot, so bumping the version is an explicit
/// visual change. No simulation RNG is involved.
pub fn genome_palette_slot(digest: &[u8; 32], palette_version: u16) -> u8 {
    let base = stable_visual_hash(b"vitagene-genome-color", palette_version, digest)
        % u64::from(crate::PALETTE_SLOTS);
    let slot = (base + u64::from(palette_version % u16::from(crate::PALETTE_SLOTS)))
        % u64::from(crate::PALETTE_SLOTS);
    slot as u8
}

/// Genome colour for a digest under `palette_version`.
pub fn genome_color(digest: &[u8; 32], palette_version: u16) -> Rgb8 {
    GLOW_PALETTE[usize::from(genome_palette_slot(digest, palette_version))]
}

/// First 8 hex characters of a digest for labels.
pub fn digest_short_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(8);
    for byte in &digest[..4] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02X}");
    }
    out
}

const MUTED_CELL: Rgb8 = Rgb8::new(108, 140, 163);
const MUTATION_COLOR: Rgb8 = Rgb8::new(255, 92, 214);
const ENERGY_RAMP_DARK: Rgb8 = Rgb8::new(70, 48, 18);
const ENERGY_RAMP_BRIGHT: Rgb8 = Rgb8::new(255, 216, 138);
const DAMAGE_RAMP_DARK: Rgb8 = Rgb8::new(76, 52, 18);
const DAMAGE_RAMP_BRIGHT: Rgb8 = Rgb8::new(255, 200, 87);

fn mix_rgb(a: Rgb8, b: Rgb8, t: f32) -> Rgb8 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb8::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

/// Normalized energy fraction `E / E_max`, clamped to `0..=1`.
///
/// Returns `None` when capacity is absent/invalid (`<= 0`); callers must show
/// raw energy and `Unavailable` instead of inventing a capacity.
pub fn energy_fraction(energy_q16_16: i32, capacity_q16_16: i32) -> Option<f32> {
    if capacity_q16_16 <= 0 {
        return None;
    }
    let ratio = f64::from(energy_q16_16) / f64::from(capacity_q16_16);
    if !ratio.is_finite() {
        return None;
    }
    Some(ratio.clamp(0.0, 1.0) as f32)
}

/// Thresholds of the explicitly labelled visual damage normalization.
pub const DAMAGE_MILD_MAX: f32 = 0.25;
pub const DAMAGE_PRONOUNCED_MAX: f32 = 0.75;

/// Damage fraction `1 - integrity/1.0`, clamped to `0..=1`.
pub fn damage_fraction_from_integrity(integrity_q16_16: i32) -> f32 {
    let integrity = f64::from(integrity_q16_16) / 65536.0;
    (1.0 - integrity).clamp(0.0, 1.0) as f32
}

/// Explicit, labelled damage severity buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageSeverity {
    None,
    Mild,
    Pronounced,
    Critical,
}

impl DamageSeverity {
    pub fn from_fraction(fraction: f32) -> Self {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if fraction <= 0.0 {
            DamageSeverity::None
        } else if fraction <= DAMAGE_MILD_MAX {
            DamageSeverity::Mild
        } else if fraction <= DAMAGE_PRONOUNCED_MAX {
            DamageSeverity::Pronounced
        } else {
            DamageSeverity::Critical
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            DamageSeverity::None => "none",
            DamageSeverity::Mild => "mild",
            DamageSeverity::Pronounced => "pronounced",
            DamageSeverity::Critical => "critical",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            DamageSeverity::None => "✓",
            DamageSeverity::Mild => "△",
            DamageSeverity::Pronounced => "▲",
            DamageSeverity::Critical => "⚠",
        }
    }

    pub const fn pattern(self) -> VisualPattern {
        match self {
            DamageSeverity::None => VisualPattern::Solid,
            DamageSeverity::Mild => VisualPattern::Hatch,
            DamageSeverity::Pronounced => VisualPattern::SegmentedRing,
            DamageSeverity::Critical => VisualPattern::DoubleOutline,
        }
    }
}

/// Computes the cell visual style for `mode` from available data.
pub fn compute_cell_visual(mode: CellColorMode, input: CellVisualInput) -> CellVisualStyle {
    match mode {
        CellColorMode::GenomeHash => {
            if let Some(digest) = input.genome_digest {
                let slot = genome_palette_slot(&digest, CELL_PALETTE_VERSION);
                let color = GLOW_PALETTE[usize::from(slot)];
                CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: true,
                    color,
                    intensity: 1.0,
                    label: format!(
                        "GENOME {}… · slot {}/{} · palette v{}",
                        digest_short_hex(&digest),
                        slot,
                        crate::PALETTE_SLOTS,
                        CELL_PALETTE_VERSION
                    ),
                    glyph: "◈",
                    pattern: VisualPattern::Solid,
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: None,
                }
            } else {
                CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: false,
                    color: MUTED_CELL,
                    intensity: 0.4,
                    label: format!(
                        "GENOME Unavailable — digest absent in SimFrameV1 (GetCell only) · palette v{}",
                        CELL_PALETTE_VERSION
                    ),
                    glyph: "◌",
                    pattern: VisualPattern::DashedRing,
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: Some("Genome digest unavailable in frame"),
                }
            }
        }
        CellColorMode::PhenotypeNatural => match input.phenotype {
            Some(phenotype) => {
                let color = phenotype.color();
                let thickness_pct = phenotype.wall_thickness_ratio() * 100.0;
                let waviness_pct = phenotype.wall_waviness_norm() * 100.0;
                CellVisualStyle {
                    mode,
                    palette_version: phenotype.palette_version,
                    phenotype: Some(phenotype),
                    available: true,
                    color,
                    intensity: 0.9,
                    label: format!(
                        "PHENOTYPE RGB({},{},{}) · shape {} · wall {:.0}% · waviness {:.0}% · palette v{}",
                        color.r,
                        color.g,
                        color.b,
                        phenotype.shape().label(),
                        thickness_pct,
                        waviness_pct,
                        phenotype.palette_version
                    ),
                    glyph: phenotype.shape().glyph(),
                    pattern: VisualPattern::Solid,
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: None,
                }
            }
            None => CellVisualStyle {
                mode,
                palette_version: PHENOTYPE_PALETTE_VERSION,
                phenotype: None,
                available: false,
                color: MUTED_CELL,
                intensity: 0.35,
                label: format!(
                    "PHENOTYPE Unavailable — no PHN1/VisualPhenotype in snapshot · palette v{PHENOTYPE_PALETTE_VERSION}"
                ),
                glyph: "◌",
                pattern: VisualPattern::DashedRing,
                secondary_glyph: None,
                secondary_color: None,
                secondary_label: None,
                unavailable_reason: Some("Visual phenotype unavailable (no PHN1/GetPhenotype)"),
            },
        },
        CellColorMode::EnergyRawEmax => match (
            input.energy_q16_16,
            input.energy_capacity_q16_16,
        ) {
            (Some(energy), Some(capacity)) if capacity > 0 => {
                let fraction = energy_fraction(energy, capacity).unwrap_or(0.0);
                let color = mix_rgb(ENERGY_RAMP_DARK, ENERGY_RAMP_BRIGHT, fraction);
                CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: true,
                    color,
                    intensity: 0.35 + 0.65 * fraction,
                    label: format!(
                        "ENERGY raw {energy} / E_max {capacity} raw · {:.1}%",
                        fraction * 100.0
                    ),
                    glyph: "E",
                    pattern: VisualPattern::Ring,
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: None,
                }
            }
            (Some(energy), Some(capacity)) => CellVisualStyle {
                mode,
                palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                available: false,
                color: mix_rgb(ENERGY_RAMP_DARK, ENERGY_RAMP_BRIGHT, 0.35),
                intensity: 0.4,
                label: format!(
                    "ENERGY raw {energy} · E_max invalid (capacity raw {capacity} <= 0) · normalization Unavailable"
                ),
                glyph: "E",
                pattern: VisualPattern::DashedRing,
                secondary_glyph: None,
                secondary_color: None,
                secondary_label: None,
                unavailable_reason: Some("Energy capacity (E_max) invalid"),
            },
            (Some(energy), None) => CellVisualStyle {
                mode,
                palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                available: false,
                color: mix_rgb(ENERGY_RAMP_DARK, ENERGY_RAMP_BRIGHT, 0.35),
                intensity: 0.4,
                label: format!(
                    "ENERGY raw {energy} · E_max Unavailable (capacity absent from DTO) — raw shown, no normalization"
                ),
                glyph: "E",
                pattern: VisualPattern::DashedRing,
                secondary_glyph: None,
                secondary_color: None,
                secondary_label: None,
                unavailable_reason: Some("Energy capacity (E_max) unavailable"),
            },
            (None, _) => CellVisualStyle {
                mode,
                palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                available: false,
                color: MUTED_CELL,
                intensity: 0.35,
                label: "ENERGY Unavailable — raw energy absent".to_string(),
                glyph: "◌",
                pattern: VisualPattern::DashedRing,
                secondary_glyph: None,
                secondary_color: None,
                secondary_label: None,
                unavailable_reason: Some("Energy raw unavailable"),
            },
        },
        CellColorMode::DamageVsMutation => {
            let damage = input.integrity_q16_16.map(|integrity| {
                let fraction = damage_fraction_from_integrity(integrity);
                (integrity, fraction, DamageSeverity::from_fraction(fraction))
            });
            let primary = match damage {
                Some((integrity, fraction, severity)) => CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: true,
                    color: mix_rgb(
                        DAMAGE_RAMP_DARK,
                        DAMAGE_RAMP_BRIGHT,
                        fraction.clamp(0.0, 1.0),
                    ),
                    intensity: 0.4 + 0.6 * fraction.clamp(0.0, 1.0),
                    label: format!(
                        "DAMAGE {:.0}% · severity {} · integrity raw {integrity}",
                        fraction * 100.0,
                        severity.label()
                    ),
                    glyph: severity.glyph(),
                    pattern: severity.pattern(),
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: None,
                },
                None => CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: false,
                    color: MUTED_CELL,
                    intensity: 0.35,
                    label: "DAMAGE Unavailable (integrity absent in SimFrameV1; GetCell only)"
                        .to_string(),
                    glyph: "◌",
                    pattern: VisualPattern::DashedRing,
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: Some("Integrity/damage unavailable"),
                },
            };
            let (secondary_glyph, secondary_color, secondary_label) = match input.mutation_marker
            {
                Some(true) => (
                    Some("✦"),
                    Some(MUTATION_COLOR),
                    Some("MUTATION MARKER · genome change (not damage)".to_string()),
                ),
                Some(false) => (
                    Some("○"),
                    Some(MUTED_CELL),
                    Some("NO MUTATION MARKER".to_string()),
                ),
                None => (
                    Some("◇"),
                    Some(MUTED_CELL),
                    Some("MUTATION Unavailable (no mutation DTO in v1)".to_string()),
                ),
            };
            let available = primary.available || input.mutation_marker.is_some();
            let unavailable_reason =
                if available {
                    primary.unavailable_reason
                } else {
                    Some("Integrity/damage and mutation data unavailable in v1 DTOs")
                };
            CellVisualStyle {
                secondary_glyph,
                secondary_color,
                secondary_label,
                available,
                unavailable_reason,
                ..primary
            }
        }
        CellColorMode::ObservedBehavior => match input.observed_behavior {
            Some(behavior) => {
                let slot = usize::from(behavior.palette_slot());
                CellVisualStyle {
                    mode,
                    palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                    available: true,
                    color: GLOW_PALETTE[slot],
                    intensity: 0.85,
                    label: format!("BEHAVIOR {} {}", behavior.glyph(), behavior.label()),
                    glyph: behavior.glyph(),
                    pattern: behavior.pattern(),
                    secondary_glyph: None,
                    secondary_color: None,
                    secondary_label: None,
                    unavailable_reason: None,
                }
            }
            None => CellVisualStyle {
                mode,
                palette_version: CELL_PALETTE_VERSION,
                    phenotype: None,
                available: false,
                color: MUTED_CELL,
                intensity: 0.35,
                label: "BEHAVIOR Unavailable — no observed-behavior DTO in v1; roles are never inferred"
                    .to_string(),
                glyph: "◌",
                pattern: VisualPattern::DashedRing,
                secondary_glyph: None,
                secondary_color: None,
                secondary_label: None,
                unavailable_reason: Some("Observed behavior unavailable"),
            },
        },
    }
}

/// Returns `true` when `label` contains a forbidden engine-role class name.
pub fn contains_role_class_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    [
        "predator",
        "worker",
        "queen",
        "soldier",
        "herbivore",
        "carnivore",
    ]
    .iter()
    .any(|role| lower.contains(role))
}

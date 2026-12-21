//! Headless, deterministic cell VFX model (ADR-0025, docs/18 §3–6).
//!
//! This module is presentation-only and dependency-free: it knows nothing
//! about GPUI, the protocol crate, OS timers or simulation RNG. Callers ingest
//! [`FxEvent`] values carrying the event identity `(world_id, world_epoch,
//! branch_id, tick, sequence)`, then call [`FxTimeline::update`] with a frame
//! clock, a [`FxSceneSource`] (normally a [`crate::ViewFrame`]) and
//! [`FxUpdateOptions`]. The output is a sorted list of render-ready
//! [`FxInstance`] descriptors plus explicit unavailable records and counters.
//!
//! Determinism rules:
//! - all geometry is a pure function of sanitized events, frame positions,
//!   the configured [`FxStyle`]/[`FxPalette`] and the supplied clock;
//! - visual variation (shard directions, arc start angles) comes from
//!   [`fx_visual_hash`], implemented in this file without touching simulation
//!   RNG or `visual_modes.rs`;
//! - duplicate event identities are ignored, repeated events coalesce by the
//!   documented keys, and the active set is bounded with deterministic eviction.

use std::collections::{HashMap, HashSet, VecDeque};
use std::f32::consts::{PI, TAU};

use crate::atlas::Rgb8;
use crate::camera::Camera;
use crate::frame::{LodLevel, LodTier, ViewFrame, topology};
use crate::math::{ScreenRect, Vec2, ViewSize};

// ---------------------------------------------------------------------------
// Public constants (timings/easing/budgets from docs/18 §4–6)
// ---------------------------------------------------------------------------

/// Version of the starter VFX palette ([`FxPalette::v1`]).
pub const FX_PALETTE_VERSION: u16 = 1;

/// Default active-effect budget. docs/18 §6 starts at 256–512; 384 is the
/// midpoint.
pub const FX_DEFAULT_ACTIVE_BUDGET: usize = 384;
/// Recommended lower bound for the active-effect budget.
pub const FX_BUDGET_RECOMMENDED_MIN: usize = 256;
/// Recommended upper bound for the active-effect budget.
pub const FX_BUDGET_RECOMMENDED_MAX: usize = 512;
/// Coalescence window (UI ms) for repeated transfer/damage events.
pub const FX_COALESCE_WINDOW_MS: u32 = 100;
/// Maximum flash-producing onsets per cell in a sliding one-second window
/// (docs/18 §1 accessibility rule: no more than ~3 flashes/s per cell).
pub const FX_MAX_FLASHES_PER_CELL_PER_SECOND: u32 = 3;
/// Sliding window for [`FX_MAX_FLASHES_PER_CELL_PER_SECOND`] in UI ms.
pub const FX_FLASH_WINDOW_MS: u64 = 1_000;
/// Upper bound of cells remembered by the per-cell flash limiter.
const FX_MAX_TRACKED_FLASH_CELLS: usize = 8_192;

/// Puncture/Digest wedge/spike formation duration (70–90 ms).
pub const FX_ATTACK_SPIKE_MS: u32 = 80;
/// Puncture/Digest impact-ring duration (180–220 ms).
pub const FX_ATTACK_RING_MS: u32 = 200;
/// Attack afterglow fade end (fade to 260 ms).
pub const FX_ATTACK_FADE_MS: u32 = 260;
/// Digest extraction packets start delay (~60 ms).
pub const FX_DIGEST_PACKET_DELAY_MS: u32 = 60;
/// Digest extraction packet flight time (220–300 ms).
pub const FX_DIGEST_PACKET_MS: u32 = 260;
/// Attack ruptured ring transition duration (350–450 ms).
pub const FX_RUPTURE_ATTACK_MS: u32 = 400;

/// Damage outer mitigated arc lifetime (150–200 ms).
pub const FX_DAMAGE_MITIGATED_MS: u32 = 180;
/// Damage inner applied layer lifetime (160–220 ms).
pub const FX_DAMAGE_APPLIED_MS: u32 = 200;
/// Damage overall fade end (fade to 280 ms).
pub const FX_DAMAGE_FADE_MS: u32 = 280;

/// Death: membrane rupture (350–450 ms).
pub const FX_DEATH_RUPTURE_MS: u32 = 400;
/// Death: damage limit / toxin (300–400 ms).
pub const FX_DEATH_DAMAGE_MS: u32 = 350;
/// Death: starvation / biomass collapse (350–450 ms).
pub const FX_DEATH_QUIET_MS: u32 = 400;
/// Death: environmental / user command (250–350 ms).
pub const FX_DEATH_NEUTRAL_MS: u32 = 300;

/// Transfer packet flight time (220–320 ms).
pub const FX_TRANSFER_PACKET_MS: u32 = 280;
/// Transfer arrival marker at the receiver (150–200 ms).
pub const FX_TRANSFER_ARRIVAL_MS: u32 = 180;
/// Post-arrival marker for a late transmission impulse (150–220 ms).
pub const FX_IMPULSE_ARRIVAL_MS: u32 = 180;
/// Transmission threshold-fire ring lifetime (150–220 ms).
pub const FX_TRANSMISSION_FIRE_MS: u32 = 180;
/// Transmission plasticity glyph lifetime (short afterglow).
pub const FX_PLASTICITY_MS: u32 = 350;
/// Broadcast `SignalEmit` ring lifetime (300–450 ms).
pub const FX_SIGNAL_EMIT_MS: u32 = 380;

/// Raw damage threshold for the first severity bucket (0.25 Q16.16).
pub const FX_SEVERITY_MILD_MAX_RAW: i64 = 16_384;
/// Raw damage threshold for the second severity bucket (0.75 Q16.16).
pub const FX_SEVERITY_PRONOUNCED_MAX_RAW: i64 = 49_152;

/// Deterministic rupture shard count bounds (4–6).
pub const FX_RUPTURE_SHARDS_MIN: u8 = 4;
/// Deterministic rupture shard count bounds (4–6).
pub const FX_RUPTURE_SHARDS_MAX: u8 = 6;
/// Maximum transfer packets/intensity steps (1–3).
pub const FX_TRANSFER_MAX_INTENSITY: u8 = 3;

/// Reduced-motion static progress for expanding/flight shapes.
pub const FX_REDUCED_MOTION_PROGRESS: f32 = 1.0;
/// Safety clamp for raw signed quantities in sanitized events.
pub const FX_RAW_CLAMP: i64 = 1_000_000_000_000_000;
/// Safety clamp for absolute world/screen coordinates in sanitized events.
pub const FX_COORD_CLAMP: f32 = 1_000_000_000.0;
/// Safety clamp for radii in sanitized events.
pub const FX_RADIUS_CLAMP: f32 = 1_000_000.0;
/// Conservative geometry margin used by early viewport culling.
pub const FX_CULL_MARGIN_PX: f32 = 48.0;
/// Bounded number of remembered event identities for deduplication.
const FX_MAX_SEEN_IDS: usize = 65_536;

// ---------------------------------------------------------------------------
// Event identity and render-owned event payloads (docs/18 §3)
// ---------------------------------------------------------------------------

/// Event identity matching docs/18 §3:
/// `(world_id, world_epoch, branch_id, tick, sequence)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct FxEventId {
    pub world_id: u64,
    pub world_epoch: u64,
    pub branch_id: u64,
    pub tick: u64,
    pub sequence: u64,
}

impl FxEventId {
    /// Identity with zero world/epoch/branch and explicit `(tick, sequence)`.
    pub const fn new(tick: u64, sequence: u64) -> Self {
        Self {
            world_id: 0,
            world_epoch: 0,
            branch_id: 0,
            tick,
            sequence,
        }
    }

    pub const fn with_world(mut self, world_id: u64) -> Self {
        self.world_id = world_id;
        self
    }

    pub const fn with_epoch(mut self, world_epoch: u64) -> Self {
        self.world_epoch = world_epoch;
        self
    }

    pub const fn with_branch(mut self, branch_id: u64) -> Self {
        self.branch_id = branch_id;
        self
    }

    pub const fn tick(self) -> u64 {
        self.tick
    }

    pub const fn sequence(self) -> u64 {
        self.sequence
    }
}

/// Contact attack flavor (`Puncture=1`, `Digest=2` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FxAttackKind {
    #[default]
    Puncture,
    Digest,
}

impl FxAttackKind {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Puncture),
            2 => Some(Self::Digest),
            _ => None,
        }
    }

    pub const fn code(self) -> u8 {
        match self {
            Self::Puncture => 1,
            Self::Digest => 2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Puncture => "PUNCTURE",
            Self::Digest => "DIGEST",
        }
    }
}

/// Non-contact/contact damage source (`Contact=1` … `Other=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FxDamageKind {
    Contact,
    Toxin,
    Photo,
    Thermal,
    #[default]
    Other,
}

impl FxDamageKind {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Contact),
            2 => Some(Self::Toxin),
            3 => Some(Self::Photo),
            4 => Some(Self::Thermal),
            5 => Some(Self::Other),
            _ => None,
        }
    }

    /// Lossy decoding for untrusted wire input: unknown codes become `Other`.
    pub const fn from_code_lossy(code: u8) -> Self {
        match Self::from_code(code) {
            Some(kind) => kind,
            None => Self::Other,
        }
    }

    pub const fn code(self) -> u8 {
        match self {
            Self::Contact => 1,
            Self::Toxin => 2,
            Self::Photo => 3,
            Self::Thermal => 4,
            Self::Other => 5,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Contact => "Contact",
            Self::Toxin => "Toxin",
            Self::Photo => "Photo",
            Self::Thermal => "Thermal",
            Self::Other => "Other",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Contact => "✦",
            Self::Toxin => "☠",
            Self::Photo => "☀",
            Self::Thermal => "≈",
            Self::Other => "?",
        }
    }
}

/// Non-color shape of a transfer substance (docs/18 §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxSubstanceShape {
    /// `N` — dots/diamond.
    Diamond,
    /// `F` — zigzag/flame (energy carrier; never labelled `energy_raw`).
    Zigzag,
    /// `B` — square.
    Square,
    /// `M` — arc/ring.
    Arc,
    /// `D` — granule.
    Granule,
    /// `X` — cross/triangle.
    Cross,
    /// Direct energy, distinct from fuel.
    Bolt,
}

impl FxSubstanceShape {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Diamond => "diamond",
            Self::Zigzag => "zigzag",
            Self::Square => "square",
            Self::Arc => "arc",
            Self::Granule => "granule",
            Self::Cross => "cross",
            Self::Bolt => "bolt",
        }
    }
}

/// Matter (`0..=5`) and direct energy (`6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxSubstance {
    N,
    F,
    B,
    M,
    D,
    X,
    Energy,
}

impl FxSubstance {
    pub const ALL: [Self; 7] = [
        Self::N,
        Self::F,
        Self::B,
        Self::M,
        Self::D,
        Self::X,
        Self::Energy,
    ];

    pub const fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::N),
            1 => Some(Self::F),
            2 => Some(Self::B),
            3 => Some(Self::M),
            4 => Some(Self::D),
            5 => Some(Self::X),
            6 => Some(Self::Energy),
            _ => None,
        }
    }

    pub const fn raw(self) -> u8 {
        match self {
            Self::N => 0,
            Self::F => 1,
            Self::B => 2,
            Self::M => 3,
            Self::D => 4,
            Self::X => 5,
            Self::Energy => 6,
        }
    }

    /// Non-color letter glyph. `F` is a fuel substance, not raw `energy_raw`.
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::N => "N",
            Self::F => "F",
            Self::B => "B",
            Self::M => "M",
            Self::D => "D",
            Self::X => "X",
            Self::Energy => "E",
        }
    }

    pub const fn shape(self) -> FxSubstanceShape {
        match self {
            Self::N => FxSubstanceShape::Diamond,
            Self::F => FxSubstanceShape::Zigzag,
            Self::B => FxSubstanceShape::Square,
            Self::M => FxSubstanceShape::Arc,
            Self::D => FxSubstanceShape::Granule,
            Self::X => FxSubstanceShape::Cross,
            Self::Energy => FxSubstanceShape::Bolt,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::N => "N",
            Self::F => "F (fuel)",
            Self::B => "B (biomass)",
            Self::M => "M (membrane)",
            Self::D => "D",
            Self::X => "X",
            Self::Energy => "E",
        }
    }
}

/// Visual death group from docs/18 §4.3 (4 animation families).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxDeathGroup {
    Rupture,
    DamageLimitToxin,
    StarvationBiomass,
    EnvironmentalUserCommand,
}

impl FxDeathGroup {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rupture => "Rupture",
            Self::DamageLimitToxin => "DamageLimit+Toxin",
            Self::StarvationBiomass => "Starvation+Biomass",
            Self::EnvironmentalUserCommand => "Environmental+UserCommand",
        }
    }

    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::Rupture => FX_DEATH_RUPTURE_MS,
            Self::DamageLimitToxin => FX_DEATH_DAMAGE_MS,
            Self::StarvationBiomass => FX_DEATH_QUIET_MS,
            Self::EnvironmentalUserCommand => FX_DEATH_NEUTRAL_MS,
        }
    }

    pub const fn easing(self) -> FxEasing {
        match self {
            Self::Rupture => FxEasing::EaseOut,
            Self::DamageLimitToxin => FxEasing::EaseIn,
            Self::StarvationBiomass => FxEasing::EaseInOut,
            Self::EnvironmentalUserCommand => FxEasing::EaseOut,
        }
    }
}

/// Seven `DeathCause` groups plus an explicit unknown-code fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FxDeathCause {
    MaintenanceUnpaid,
    MembraneRuptured,
    DamageLimitExceeded,
    BiomassCollapsed,
    #[default]
    Environmental,
    ToxinDamage,
    UserCommand,
    Unknown(u16),
}

impl FxDeathCause {
    pub const ALL: [Self; 7] = [
        Self::MaintenanceUnpaid,
        Self::MembraneRuptured,
        Self::DamageLimitExceeded,
        Self::BiomassCollapsed,
        Self::Environmental,
        Self::ToxinDamage,
        Self::UserCommand,
    ];

    /// Canonical 0-based code matching `snapshot_v2` death cause codes.
    pub const fn from_code(code: u16) -> Self {
        match code {
            0 => Self::MaintenanceUnpaid,
            1 => Self::MembraneRuptured,
            2 => Self::DamageLimitExceeded,
            3 => Self::BiomassCollapsed,
            4 => Self::Environmental,
            5 => Self::UserCommand,
            6 => Self::ToxinDamage,
            other => Self::Unknown(other),
        }
    }

    pub const fn code(self) -> u16 {
        match self {
            Self::MaintenanceUnpaid => 0,
            Self::MembraneRuptured => 1,
            Self::DamageLimitExceeded => 2,
            Self::BiomassCollapsed => 3,
            Self::Environmental => 4,
            Self::UserCommand => 5,
            Self::ToxinDamage => 6,
            Self::Unknown(code) => code,
        }
    }

    /// Stable lowercase identifier matching `DeathCause::name()`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::MaintenanceUnpaid => "maintenance_unpaid",
            Self::MembraneRuptured => "membrane_ruptured",
            Self::DamageLimitExceeded => "damage_limit_exceeded",
            Self::BiomassCollapsed => "biomass_collapsed",
            Self::Environmental => "environmental",
            Self::ToxinDamage => "toxin_damage",
            Self::UserCommand => "user_command",
            Self::Unknown(_) => "unknown",
        }
    }

    /// Display label used in legends/aria text (CamelCase like docs/18).
    pub const fn label(self) -> &'static str {
        match self {
            Self::MaintenanceUnpaid => "MaintenanceUnpaid",
            Self::MembraneRuptured => "MembraneRuptured",
            Self::DamageLimitExceeded => "DamageLimitExceeded",
            Self::BiomassCollapsed => "BiomassCollapsed",
            Self::Environmental => "Environmental",
            Self::ToxinDamage => "ToxinDamage",
            Self::UserCommand => "UserCommand",
            Self::Unknown(_) => "Unknown",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::MembraneRuptured => "✸",
            Self::DamageLimitExceeded => "×",
            Self::BiomassCollapsed => "▽",
            Self::MaintenanceUnpaid => "↓",
            Self::Environmental => "?",
            Self::ToxinDamage => "☠",
            Self::UserCommand => "×",
            Self::Unknown(_) => "?",
        }
    }

    pub const fn group(self) -> FxDeathGroup {
        match self {
            Self::MembraneRuptured => FxDeathGroup::Rupture,
            Self::DamageLimitExceeded | Self::ToxinDamage => FxDeathGroup::DamageLimitToxin,
            Self::MaintenanceUnpaid | Self::BiomassCollapsed => FxDeathGroup::StarvationBiomass,
            Self::Environmental | Self::UserCommand | Self::Unknown(_) => {
                FxDeathGroup::EnvironmentalUserCommand
            }
        }
    }
}

/// Interval event kind tag, usable even when the payload is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxEventType {
    Attack,
    Damage,
    Death,
    Transfer,
    TransmissionImpulse,
    TransmissionFire,
    TransmissionPlasticity,
    SignalEmit,
}

impl FxEventType {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Attack => "attack",
            Self::Damage => "damage",
            Self::Death => "death",
            Self::Transfer => "transfer",
            Self::TransmissionImpulse => "transmission_impulse",
            Self::TransmissionFire => "transmission_fire",
            Self::TransmissionPlasticity => "transmission_plasticity",
            Self::SignalEmit => "signal_emit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxAttackEvent {
    pub source_cell: u64,
    pub target_cell: u64,
    pub kind: FxAttackKind,
    pub damage_applied_raw: i64,
    pub damage_mitigated_raw: i64,
    pub energy_received_raw: i64,
    pub biomass_raw: i64,
    pub membrane_raw: i64,
    pub ruptured: bool,
}

impl FxAttackEvent {
    pub fn new(source_cell: u64, target_cell: u64, kind: FxAttackKind) -> Self {
        Self {
            source_cell,
            target_cell,
            kind,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxDamageEvent {
    pub target_cell: u64,
    pub kind: FxDamageKind,
    pub requested_raw: i64,
    pub envelope_mitigated_raw: i64,
    pub pigment_mitigated_raw: i64,
    pub reinforcement_mitigated_raw: i64,
    pub applied_raw: i64,
}

impl FxDamageEvent {
    pub fn new(target_cell: u64, kind: FxDamageKind) -> Self {
        Self {
            target_cell,
            kind,
            ..Self::default()
        }
    }

    /// Sum of all three protection layers, saturating and non-negative.
    pub fn mitigated_raw(&self) -> i64 {
        self.envelope_mitigated_raw
            .max(0)
            .saturating_add(self.pigment_mitigated_raw.max(0))
            .saturating_add(self.reinforcement_mitigated_raw.max(0))
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxDeathEvent {
    pub cell_id: u64,
    pub cause: FxDeathCause,
    /// World-space x of the last rendered ghost pose.
    pub x: f32,
    /// World-space y of the last rendered ghost pose.
    pub y: f32,
    /// World-space cell radius of the last rendered ghost pose.
    pub radius: f32,
    /// `false` means no last-frame pose is known (log only, no burst).
    pub pose_available: bool,
    pub genome: Option<[u8; 32]>,
    pub color: Option<Rgb8>,
    /// Convenience flag for the selected-cell persistent marker.
    pub selected: bool,
}

impl FxDeathEvent {
    /// Death event with a known last-frame world pose.
    pub fn with_pose(cell_id: u64, cause: FxDeathCause, x: f32, y: f32, radius: f32) -> Self {
        let pose_available = x.is_finite() && y.is_finite() && radius.is_finite() && radius > 0.0;
        Self {
            cell_id,
            cause,
            x,
            y,
            radius,
            pose_available,
            genome: None,
            color: None,
            selected: false,
        }
    }

    /// Death event without a pose (representative of a gap/restore loss).
    pub fn without_pose(cell_id: u64, cause: FxDeathCause) -> Self {
        Self {
            cell_id,
            cause,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxTransferEvent {
    pub source_cell: u64,
    pub target_cell: u64,
    pub bond_id: Option<u64>,
    /// Wire code `0..=6` (matter or energy).
    pub substance: u8,
    pub amount_raw: u64,
}

impl FxTransferEvent {
    pub fn new(
        source_cell: u64,
        target_cell: u64,
        bond_id: Option<u64>,
        substance: u8,
        amount_raw: u64,
    ) -> Self {
        Self {
            source_cell,
            target_cell,
            bond_id,
            substance,
            amount_raw,
        }
    }

    pub const fn substance_kind(&self) -> Option<FxSubstance> {
        FxSubstance::from_raw(self.substance)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxTransmissionImpulseEvent {
    pub source_cell: u64,
    pub target_cell: u64,
    pub bond_id: u64,
    pub due_tick: u64,
    /// Signed amplitude: positive = excitation, negative = inhibition.
    pub amplitude_raw: i64,
}

impl FxTransmissionImpulseEvent {
    pub fn new(
        source_cell: u64,
        target_cell: u64,
        bond_id: u64,
        due_tick: u64,
        amplitude_raw: i64,
    ) -> Self {
        Self {
            source_cell,
            target_cell,
            bond_id,
            due_tick,
            amplitude_raw,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxTransmissionFireEvent {
    pub cell_id: u64,
    pub bond_id: u64,
    pub potential_before_raw: i64,
    pub threshold_raw: i64,
    pub potential_after_raw: i64,
}

impl FxTransmissionFireEvent {
    pub fn new(
        cell_id: u64,
        bond_id: u64,
        potential_before_raw: i64,
        threshold_raw: i64,
        potential_after_raw: i64,
    ) -> Self {
        Self {
            cell_id,
            bond_id,
            potential_before_raw,
            threshold_raw,
            potential_after_raw,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxTransmissionPlasticityEvent {
    pub cell_id: u64,
    pub bond_id: u64,
    pub old_weight_raw: i64,
    pub new_weight_raw: i64,
    pub strengthened: bool,
    pub energy_spent_raw: i64,
}

impl FxTransmissionPlasticityEvent {
    pub fn new(
        cell_id: u64,
        bond_id: u64,
        old_weight_raw: i64,
        new_weight_raw: i64,
        strengthened: bool,
        energy_spent_raw: i64,
    ) -> Self {
        Self {
            cell_id,
            bond_id,
            old_weight_raw,
            new_weight_raw,
            strengthened,
            energy_spent_raw,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxSignalEmitEvent {
    pub cell_id: u64,
    /// Field channel identifier (opaque u8 from the event).
    pub channel: u8,
    pub strength_raw: i64,
}

impl FxSignalEmitEvent {
    pub fn new(cell_id: u64, channel: u8, strength_raw: i64) -> Self {
        Self {
            cell_id,
            channel,
            strength_raw,
        }
    }
}

/// Render-owned event payload union (no protocol dependency).
#[derive(Debug, Clone, PartialEq)]
pub enum FxEventKind {
    Attack(FxAttackEvent),
    Damage(FxDamageEvent),
    Death(FxDeathEvent),
    Transfer(FxTransferEvent),
    TransmissionImpulse(FxTransmissionImpulseEvent),
    TransmissionFire(FxTransmissionFireEvent),
    TransmissionPlasticity(FxTransmissionPlasticityEvent),
    SignalEmit(FxSignalEmitEvent),
}

impl Default for FxEventKind {
    fn default() -> Self {
        Self::Attack(FxAttackEvent::default())
    }
}

impl FxEventKind {
    pub fn event_type(&self) -> FxEventType {
        match self {
            Self::Attack(_) => FxEventType::Attack,
            Self::Damage(_) => FxEventType::Damage,
            Self::Death(_) => FxEventType::Death,
            Self::Transfer(_) => FxEventType::Transfer,
            Self::TransmissionImpulse(_) => FxEventType::TransmissionImpulse,
            Self::TransmissionFire(_) => FxEventType::TransmissionFire,
            Self::TransmissionPlasticity(_) => FxEventType::TransmissionPlasticity,
            Self::SignalEmit(_) => FxEventType::SignalEmit,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Attack(event) => event.kind.label(),
            Self::Damage(event) => event.kind.label(),
            Self::Death(event) => event.cause.label(),
            Self::Transfer(event) => match event.substance_kind() {
                Some(substance) => substance.label(),
                None => "TRANSFER",
            },
            Self::TransmissionImpulse(_) => "TRANSMISSION",
            Self::TransmissionFire(_) => "TRANSMISSION FIRE",
            Self::TransmissionPlasticity(_) => "PLASTICITY",
            Self::SignalEmit(_) => "SIGNAL",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            Self::Attack(event) => match event.kind {
                FxAttackKind::Puncture => "✦",
                FxAttackKind::Digest => "◈",
            },
            Self::Damage(event) => event.kind.glyph(),
            Self::Death(event) => event.cause.glyph(),
            Self::Transfer(event) => event.substance_kind().map_or("?", FxSubstance::glyph),
            Self::TransmissionImpulse(_) => "+",
            Self::TransmissionFire(_) => "+",
            Self::TransmissionPlasticity(_) => "↑",
            Self::SignalEmit(_) => "((•))",
        }
    }
}

/// One normalized observation event with its identity.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxEvent {
    pub id: FxEventId,
    pub kind: FxEventKind,
}

impl FxEvent {
    pub fn new(id: FxEventId, kind: FxEventKind) -> Self {
        Self { id, kind }
    }

    /// Convenience constructor with zero world/epoch/branch identity.
    pub fn at(tick: u64, sequence: u64, kind: FxEventKind) -> Self {
        Self::new(FxEventId::new(tick, sequence), kind)
    }

    pub fn tick(&self) -> u64 {
        self.id.tick
    }

    pub fn sequence(&self) -> u64 {
        self.id.sequence
    }

    /// Structural validation. Negative raw values are rejected here and are
    /// repaired to `0` by [`Self::sanitize`]; unknown/missing geometry is
    /// reported as unavailable during ingest/update instead of panicking.
    pub fn validate(&self) -> Result<(), FxEventError> {
        match &self.kind {
            FxEventKind::Attack(event) => {
                if event.source_cell == event.target_cell {
                    return Err(FxEventError::SelfTargetAttack);
                }
                for (name, value) in [
                    ("damage_applied_raw", event.damage_applied_raw),
                    ("damage_mitigated_raw", event.damage_mitigated_raw),
                    ("energy_received_raw", event.energy_received_raw),
                    ("biomass_raw", event.biomass_raw),
                    ("membrane_raw", event.membrane_raw),
                ] {
                    if value < 0 {
                        return Err(FxEventError::NegativeRawValue(name));
                    }
                }
                Ok(())
            }
            FxEventKind::Damage(event) => {
                for (name, value) in [
                    ("requested_raw", event.requested_raw),
                    ("envelope_mitigated_raw", event.envelope_mitigated_raw),
                    ("pigment_mitigated_raw", event.pigment_mitigated_raw),
                    (
                        "reinforcement_mitigated_raw",
                        event.reinforcement_mitigated_raw,
                    ),
                    ("applied_raw", event.applied_raw),
                ] {
                    if value < 0 {
                        return Err(FxEventError::NegativeRawValue(name));
                    }
                }
                if event.applied_raw == 0 && event.mitigated_raw() == 0 {
                    return Err(FxEventError::NoDamageLayers);
                }
                Ok(())
            }
            FxEventKind::Death(event) => {
                if !event.pose_available
                    || !event.x.is_finite()
                    || !event.y.is_finite()
                    || !event.radius.is_finite()
                    || event.radius <= 0.0
                {
                    return Err(FxEventError::InvalidDeathPose);
                }
                Ok(())
            }
            FxEventKind::Transfer(event) => {
                if event.substance_kind().is_none() {
                    return Err(FxEventError::UnknownSubstance(event.substance));
                }
                if event.amount_raw == 0 {
                    return Err(FxEventError::ZeroTransferAmount);
                }
                Ok(())
            }
            FxEventKind::TransmissionImpulse(_) | FxEventKind::TransmissionFire(_) => Ok(()),
            FxEventKind::TransmissionPlasticity(event) => {
                if event.energy_spent_raw < 0 {
                    return Err(FxEventError::NegativeRawValue("energy_spent_raw"));
                }
                Ok(())
            }
            FxEventKind::SignalEmit(_) => Ok(()),
        }
    }

    /// Clamps/repairs untrusted values in place. Never panics.
    pub fn sanitize(&mut self) {
        match &mut self.kind {
            FxEventKind::Attack(event) => {
                event.damage_applied_raw = clamp_nonneg(event.damage_applied_raw);
                event.damage_mitigated_raw = clamp_nonneg(event.damage_mitigated_raw);
                event.energy_received_raw = clamp_nonneg(event.energy_received_raw);
                event.biomass_raw = clamp_nonneg(event.biomass_raw);
                event.membrane_raw = clamp_nonneg(event.membrane_raw);
            }
            FxEventKind::Damage(event) => {
                event.requested_raw = clamp_nonneg(event.requested_raw);
                event.envelope_mitigated_raw = clamp_nonneg(event.envelope_mitigated_raw);
                event.pigment_mitigated_raw = clamp_nonneg(event.pigment_mitigated_raw);
                event.reinforcement_mitigated_raw = clamp_nonneg(event.reinforcement_mitigated_raw);
                event.applied_raw = clamp_nonneg(event.applied_raw);
            }
            FxEventKind::Death(event) => {
                let valid_pose = event.pose_available
                    && event.x.is_finite()
                    && event.y.is_finite()
                    && event.radius.is_finite()
                    && event.radius > 0.0;
                event.pose_available = valid_pose;
                event.x = clamp_coord(event.x);
                event.y = clamp_coord(event.y);
                event.radius = clamp_radius(event.radius);
            }
            FxEventKind::Transfer(_) => {}
            FxEventKind::TransmissionImpulse(event) => {
                event.amplitude_raw = clamp_signed(event.amplitude_raw);
            }
            FxEventKind::TransmissionFire(event) => {
                event.potential_before_raw = clamp_signed(event.potential_before_raw);
                event.threshold_raw = clamp_signed(event.threshold_raw);
                event.potential_after_raw = clamp_signed(event.potential_after_raw);
            }
            FxEventKind::TransmissionPlasticity(event) => {
                event.old_weight_raw = clamp_signed(event.old_weight_raw);
                event.new_weight_raw = clamp_signed(event.new_weight_raw);
                event.energy_spent_raw = clamp_nonneg(event.energy_spent_raw);
            }
            FxEventKind::SignalEmit(event) => {
                event.strength_raw = clamp_signed(event.strength_raw);
            }
        }
    }

    /// Returns a sanitized copy.
    pub fn sanitized(&self) -> Self {
        let mut copy = self.clone();
        copy.sanitize();
        copy
    }
}

/// Validation errors returned by [`FxEvent::validate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxEventError {
    SelfTargetAttack,
    UnknownSubstance(u8),
    ZeroTransferAmount,
    NoDamageLayers,
    InvalidDeathPose,
    NegativeRawValue(&'static str),
}

impl std::fmt::Display for FxEventError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SelfTargetAttack => write!(f, "attack source_cell equals target_cell"),
            Self::UnknownSubstance(code) => write!(f, "unknown transfer substance {code}"),
            Self::ZeroTransferAmount => write!(f, "transfer amount_raw is zero"),
            Self::NoDamageLayers => write!(f, "damage event has neither applied nor mitigated raw"),
            Self::InvalidDeathPose => write!(f, "death event pose is missing or invalid"),
            Self::NegativeRawValue(name) => write!(f, "negative raw value in {name}"),
        }
    }
}

impl std::error::Error for FxEventError {}

fn clamp_nonneg(value: i64) -> i64 {
    value.clamp(0, FX_RAW_CLAMP)
}

fn clamp_signed(value: i64) -> i64 {
    value.clamp(-FX_RAW_CLAMP, FX_RAW_CLAMP)
}

fn clamp_coord(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-FX_COORD_CLAMP, FX_COORD_CLAMP)
    } else {
        0.0
    }
}

fn clamp_radius(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, FX_RADIUS_CLAMP)
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------
// Palette, style and configuration
// ---------------------------------------------------------------------------

/// Starting VFX palette. Colour is always a secondary channel; every effect
/// also exposes a glyph/label/aria text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FxPalette {
    pub palette_version: u16,
    pub attack: Rgb8,
    pub digest: Rgb8,
    pub damage_contact: Rgb8,
    pub damage_toxin: Rgb8,
    pub damage_photo: Rgb8,
    pub damage_thermal: Rgb8,
    pub damage_other: Rgb8,
    pub mitigated: Rgb8,
    pub death: Rgb8,
    pub death_ghost: Rgb8,
    pub transfer: [Rgb8; 7],
    pub signal_excite: Rgb8,
    pub signal_inhibit: Rgb8,
    pub signal_emit: Rgb8,
    pub plasticity_up: Rgb8,
    pub plasticity_down: Rgb8,
}

impl FxPalette {
    /// Starter v1 palette (stable values, version is part of the visual hash).
    pub const fn v1() -> Self {
        Self {
            palette_version: FX_PALETTE_VERSION,
            attack: Rgb8::from_rgb_hex(0xFF7A59),
            digest: Rgb8::from_rgb_hex(0xFFB347),
            damage_contact: Rgb8::from_rgb_hex(0xFF7A59),
            damage_toxin: Rgb8::from_rgb_hex(0x9BE564),
            damage_photo: Rgb8::from_rgb_hex(0xFFE066),
            damage_thermal: Rgb8::from_rgb_hex(0xFF9F43),
            damage_other: Rgb8::from_rgb_hex(0xB8C7D9),
            mitigated: Rgb8::from_rgb_hex(0x6FA8FF),
            death: Rgb8::from_rgb_hex(0xC7D2DE),
            death_ghost: Rgb8::from_rgb_hex(0xC7D2DE),
            transfer: [
                Rgb8::from_rgb_hex(0x4DE8FF),
                Rgb8::from_rgb_hex(0xFF9F43),
                Rgb8::from_rgb_hex(0x2AE6B4),
                Rgb8::from_rgb_hex(0xFF5CD6),
                Rgb8::from_rgb_hex(0xFFE08A),
                Rgb8::from_rgb_hex(0xB39DFF),
                Rgb8::from_rgb_hex(0xFFF641),
            ],
            signal_excite: Rgb8::from_rgb_hex(0x4DE8FF),
            signal_inhibit: Rgb8::from_rgb_hex(0xFF5CD6),
            signal_emit: Rgb8::from_rgb_hex(0x9AF3FF),
            plasticity_up: Rgb8::from_rgb_hex(0x2AE6B4),
            plasticity_down: Rgb8::from_rgb_hex(0xFF9F43),
        }
    }

    pub fn damage_color(&self, kind: FxDamageKind) -> Rgb8 {
        match kind {
            FxDamageKind::Contact => self.damage_contact,
            FxDamageKind::Toxin => self.damage_toxin,
            FxDamageKind::Photo => self.damage_photo,
            FxDamageKind::Thermal => self.damage_thermal,
            FxDamageKind::Other => self.damage_other,
        }
    }

    pub fn transfer_color(&self, substance: FxSubstance) -> Rgb8 {
        self.transfer
            .get(usize::from(substance.raw()))
            .copied()
            .unwrap_or(self.death)
    }
}

impl Default for FxPalette {
    fn default() -> Self {
        Self::v1()
    }
}

/// Tunable timings/easing durations. Defaults are the starter values from
/// docs/18 §4; sanitization keeps every duration non-zero and bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxStyle {
    pub attack_spike_ms: u32,
    pub attack_ring_ms: u32,
    pub attack_fade_ms: u32,
    pub digest_packet_delay_ms: u32,
    pub digest_packet_ms: u32,
    pub rupture_attack_ms: u32,
    pub damage_mitigated_ms: u32,
    pub damage_applied_ms: u32,
    pub damage_fade_ms: u32,
    pub death_rupture_ms: u32,
    pub death_damage_ms: u32,
    pub death_quiet_ms: u32,
    pub death_neutral_ms: u32,
    pub transfer_packet_ms: u32,
    pub transfer_arrival_ms: u32,
    pub impulse_arrival_ms: u32,
    pub transmission_fire_ms: u32,
    pub plasticity_ms: u32,
    pub signal_emit_ms: u32,
}

impl Default for FxStyle {
    fn default() -> Self {
        Self {
            attack_spike_ms: FX_ATTACK_SPIKE_MS,
            attack_ring_ms: FX_ATTACK_RING_MS,
            attack_fade_ms: FX_ATTACK_FADE_MS,
            digest_packet_delay_ms: FX_DIGEST_PACKET_DELAY_MS,
            digest_packet_ms: FX_DIGEST_PACKET_MS,
            rupture_attack_ms: FX_RUPTURE_ATTACK_MS,
            damage_mitigated_ms: FX_DAMAGE_MITIGATED_MS,
            damage_applied_ms: FX_DAMAGE_APPLIED_MS,
            damage_fade_ms: FX_DAMAGE_FADE_MS,
            death_rupture_ms: FX_DEATH_RUPTURE_MS,
            death_damage_ms: FX_DEATH_DAMAGE_MS,
            death_quiet_ms: FX_DEATH_QUIET_MS,
            death_neutral_ms: FX_DEATH_NEUTRAL_MS,
            transfer_packet_ms: FX_TRANSFER_PACKET_MS,
            transfer_arrival_ms: FX_TRANSFER_ARRIVAL_MS,
            impulse_arrival_ms: FX_IMPULSE_ARRIVAL_MS,
            transmission_fire_ms: FX_TRANSMISSION_FIRE_MS,
            plasticity_ms: FX_PLASTICITY_MS,
            signal_emit_ms: FX_SIGNAL_EMIT_MS,
        }
    }
}

impl FxStyle {
    pub fn sanitized(mut self) -> Self {
        for duration in [
            &mut self.attack_spike_ms,
            &mut self.attack_ring_ms,
            &mut self.attack_fade_ms,
            &mut self.digest_packet_delay_ms,
            &mut self.digest_packet_ms,
            &mut self.rupture_attack_ms,
            &mut self.damage_mitigated_ms,
            &mut self.damage_applied_ms,
            &mut self.damage_fade_ms,
            &mut self.death_rupture_ms,
            &mut self.death_damage_ms,
            &mut self.death_quiet_ms,
            &mut self.death_neutral_ms,
            &mut self.transfer_packet_ms,
            &mut self.transfer_arrival_ms,
            &mut self.impulse_arrival_ms,
            &mut self.transmission_fire_ms,
            &mut self.plasticity_ms,
            &mut self.signal_emit_ms,
        ] {
            *duration = (*duration).clamp(1, 60_000);
        }
        // Keep the damage fade at least as long as its applied layer.
        self.damage_fade_ms = self.damage_fade_ms.max(self.damage_applied_ms);
        self.attack_fade_ms = self.attack_fade_ms.max(self.attack_ring_ms);
        self
    }
}

/// Configuration for [`FxTimeline`].
#[derive(Debug, Clone, PartialEq)]
pub struct FxConfig {
    pub palette: FxPalette,
    pub style: FxStyle,
    /// Reduced motion freezes descriptors into static markers without
    /// progress motion or fade.
    pub reduced_motion: bool,
    /// Maximum number of tracked active effects. Defaults to 384 (docs/18
    /// recommends 256–512). Sanitization clamps to `1..=4096` so tests and
    /// constrained hosts can still set a smaller/larger deterministic budget.
    pub max_active_effects: usize,
    /// Coalescence window in UI milliseconds (default 100).
    pub coalesce_window_ms: u32,
    /// Maximum flash-producing onsets per cell in a sliding one-second window
    /// (default 3; `0` disables the limiter for diagnostic scenes).
    pub max_flashes_per_cell_per_second: u32,
    /// Keep a selected death ghost as a static dashed ring + `×` marker.
    pub keep_selected_death_marker: bool,
}

impl Default for FxConfig {
    fn default() -> Self {
        Self {
            palette: FxPalette::v1(),
            style: FxStyle::default(),
            reduced_motion: false,
            max_active_effects: FX_DEFAULT_ACTIVE_BUDGET,
            coalesce_window_ms: FX_COALESCE_WINDOW_MS,
            max_flashes_per_cell_per_second: FX_MAX_FLASHES_PER_CELL_PER_SECOND,
            keep_selected_death_marker: true,
        }
    }
}

impl FxConfig {
    pub fn sanitized(mut self) -> Self {
        self.style = self.style.sanitized();
        self.max_active_effects = self.max_active_effects.clamp(1, 4096);
        self.coalesce_window_ms = self.coalesce_window_ms.min(60_000);
        self.max_flashes_per_cell_per_second = self.max_flashes_per_cell_per_second.min(60);
        self
    }
}

// ---------------------------------------------------------------------------
// Severity, easing, hashing and geometric helpers
// ---------------------------------------------------------------------------

/// Explicit damage/amount severity bucket (no invented zeros).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum FxSeverityBucket {
    #[default]
    None,
    Mild,
    Pronounced,
    Critical,
}

/// Convenience alias for [`FxSeverityBucket`].
pub type FxSeverity = FxSeverityBucket;

impl FxSeverityBucket {
    /// Thresholds use Q16.16-like raw units: `0.25 * 65536` / `0.75 * 65536`.
    pub const fn from_raw(raw: i64) -> Self {
        if raw <= 0 {
            Self::None
        } else if raw <= FX_SEVERITY_MILD_MAX_RAW {
            Self::Mild
        } else if raw <= FX_SEVERITY_PRONOUNCED_MAX_RAW {
            Self::Pronounced
        } else {
            Self::Critical
        }
    }

    pub fn from_fraction(fraction: f32) -> Self {
        if !fraction.is_finite() || fraction <= 0.0 {
            return Self::None;
        }
        Self::from_raw((fraction.clamp(0.0, 1.0) as f64 * 65_536.0).round() as i64)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Mild => "mild",
            Self::Pronounced => "pronounced",
            Self::Critical => "critical",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::None => "·",
            Self::Mild => "△",
            Self::Pronounced => "▲",
            Self::Critical => "⚠",
        }
    }

    pub const fn is_visible(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Easing curves used by descriptor progress fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FxEasing {
    #[default]
    Linear,
    EaseOut,
    EaseIn,
    EaseInOut,
}

impl FxEasing {
    pub fn apply(self, progress: f32) -> f32 {
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self {
            Self::Linear => t,
            Self::EaseOut => 1.0 - (1.0 - t).powi(3),
            Self::EaseIn => t * t * t,
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
                }
            }
        }
    }
}

/// Level-of-detail tier for VFX (`Near` = full geometry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum FxLodTier {
    /// Far: no particles/shards/flows; only short death/selected ring/point.
    Far,
    /// Mid: simplified rings, one chevron/packet, up to three shards.
    Mid,
    /// Near: full geometry.
    #[default]
    Near,
}

impl FxLodTier {
    pub const fn from_frame_tier(tier: LodTier) -> Self {
        match tier {
            LodTier::Far => Self::Far,
            LodTier::Mid => Self::Mid,
            LodTier::Near => Self::Near,
        }
    }

    /// Maps the target five-level viewport LOD (`1.5 / 4 / 12 / 32 px` cell
    /// screen-radius thresholds) to the three VFX tiers used by the renderer.
    ///
    /// VFX deliberately keep full geometry only at close zoom (`Lod3+`, cell
    /// radius >= 12 px), simplify to arrows/rings/packets at normal zoom
    /// (`Lod1/Lod2`) and suppress transient effects when cells collapse to
    /// points (`Lod0`). Text labels are separately gated by the desktop
    /// painter on the same close-zoom threshold.
    pub const fn from_lod_level(level: LodLevel) -> Self {
        match level {
            LodLevel::Lod4 | LodLevel::Lod3 => Self::Near,
            LodLevel::Lod2 | LodLevel::Lod1 => Self::Mid,
            LodLevel::Lod0 => Self::Far,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Far => "FAR",
            Self::Mid => "MID",
            Self::Near => "NEAR",
        }
    }
}

impl From<LodTier> for FxLodTier {
    fn from(tier: LodTier) -> Self {
        Self::from_frame_tier(tier)
    }
}

/// World torus dimensions (simulation units). Used for shortest contact
/// vectors on toroidal maps.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FxWorldSize {
    pub width: f32,
    pub height: f32,
}

impl FxWorldSize {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn is_valid(self) -> bool {
        self.width.is_finite() && self.height.is_finite() && self.width > 0.0 && self.height > 0.0
    }
}

/// Own deterministic visual hash (FNV-1a feed + splitmix64 finalizer).
/// Depends only on this module's constants, never simulation RNG or
/// `visual_modes.rs`.
pub fn fx_visual_hash(domain: &[u8], palette_version: u16, event_id: FxEventId) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in domain {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for bytes in [
        palette_version.to_le_bytes().as_slice(),
        event_id.world_id.to_le_bytes().as_slice(),
        event_id.world_epoch.to_le_bytes().as_slice(),
        event_id.branch_id.to_le_bytes().as_slice(),
        event_id.tick.to_le_bytes().as_slice(),
        event_id.sequence.to_le_bytes().as_slice(),
    ] {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    mix64(hash)
}

fn mix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// Severity helper re-exported for callers/tests.
pub const fn severity_from_raw(raw: i64) -> FxSeverityBucket {
    FxSeverityBucket::from_raw(raw)
}

/// Transfer intensity step `0..=3` from `amount_raw` (0 means no flow).
pub const fn transfer_intensity(amount_raw: u64) -> u8 {
    let raw = if amount_raw > i64::MAX as u64 {
        i64::MAX
    } else {
        amount_raw as i64
    };
    match FxSeverityBucket::from_raw(raw) {
        FxSeverityBucket::None => 0,
        FxSeverityBucket::Mild => 1,
        FxSeverityBucket::Pronounced => 2,
        FxSeverityBucket::Critical => 3,
    }
}

/// Normalizes a vector; `None` for zero/non-finite vectors.
pub fn normalize_vec2(vector: Vec2) -> Option<Vec2> {
    if !vector.is_finite() {
        return None;
    }
    let len = (vector.x * vector.x + vector.y * vector.y).sqrt();
    if !len.is_finite() || len <= f32::EPSILON {
        return None;
    }
    Some(Vec2::new(vector.x / len, vector.y / len))
}

/// Shortest toroidal displacement `from -> to` on a wrapping world.
pub fn toroidal_wrap_delta(from: Vec2, to: Vec2, world_size: FxWorldSize) -> Option<Vec2> {
    if !from.is_finite() || !to.is_finite() || !world_size.is_valid() {
        return None;
    }
    let wrap = |delta: f64, size: f64| -> f64 {
        let mut wrapped = delta - size * (delta / size).round();
        // Guard against tiny floating overshoot at the half-wrap boundary.
        if wrapped > size * 0.5 {
            wrapped -= size;
        } else if wrapped < -size * 0.5 {
            wrapped += size;
        }
        wrapped
    };
    let dx = wrap(
        f64::from(to.x) - f64::from(from.x),
        f64::from(world_size.width),
    );
    let dy = wrap(
        f64::from(to.y) - f64::from(from.y),
        f64::from(world_size.height),
    );
    let result = Vec2::new(dx as f32, dy as f32);
    if result.is_finite() {
        Some(result)
    } else {
        None
    }
}

/// Shortest toroidal contact vector normalized to a unit direction.
pub fn toroidal_contact_vector(
    source: Vec2,
    target: Vec2,
    world_size: FxWorldSize,
) -> Option<Vec2> {
    normalize_vec2(toroidal_wrap_delta(source, target, world_size)?)
}

// ---------------------------------------------------------------------------
// Scene anchors and projection source
// ---------------------------------------------------------------------------

/// One visible cell anchor in both world and screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxCellAnchor {
    pub cell_id: u64,
    pub world: Vec2,
    pub screen: Vec2,
    pub screen_radius_px: f32,
    pub tier: FxLodTier,
}

impl FxCellAnchor {
    pub const fn new(
        cell_id: u64,
        world: Vec2,
        screen: Vec2,
        screen_radius_px: f32,
        tier: FxLodTier,
    ) -> Self {
        Self {
            cell_id,
            world,
            screen,
            screen_radius_px,
            tier,
        }
    }
}

/// One visible bond anchor in screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxBondAnchor {
    pub bond_id: u64,
    pub a_cell: u64,
    pub b_cell: u64,
    pub a: Vec2,
    pub b: Vec2,
    pub tier: FxLodTier,
}

impl FxBondAnchor {
    pub const fn new(
        bond_id: u64,
        a_cell: u64,
        b_cell: u64,
        a: Vec2,
        b: Vec2,
        tier: FxLodTier,
    ) -> Self {
        Self {
            bond_id,
            a_cell,
            b_cell,
            a,
            b,
            tier,
        }
    }

    pub fn midpoint(&self) -> Vec2 {
        Vec2::new((self.a.x + self.b.x) * 0.5, (self.a.y + self.b.y) * 0.5)
    }
}

/// Read-only view of the frame/scene for FX geometry.
pub trait FxSceneSource {
    fn cell(&self, cell_id: u64) -> Option<FxCellAnchor>;
    fn bond(&self, bond_id: u64) -> Option<FxBondAnchor>;

    /// Bond effects can need a culled endpoint across a visible world seam.
    fn bond_endpoint(&self, cell_id: u64) -> Option<FxCellAnchor> {
        self.cell(cell_id)
    }

    fn viewport(&self) -> Option<ScreenRect> {
        None
    }

    /// Projects a world point to screen pixels. Identity by default.
    fn world_to_screen(&self, world: Vec2) -> Option<Vec2> {
        world.is_finite().then_some(world)
    }

    /// Screen pixels per world unit. Identity projection uses `1.0`.
    fn zoom(&self) -> f32 {
        1.0
    }

    /// Optional toroidal world dimensions attached to the scene.
    fn world_size(&self) -> Option<FxWorldSize> {
        None
    }
}

impl FxSceneSource for ViewFrame {
    fn world_size(&self) -> Option<FxWorldSize> {
        self.torus
    }

    fn bond_endpoint(&self, cell_id: u64) -> Option<FxCellAnchor> {
        FxSceneSource::cell(self, cell_id).or_else(|| {
            self.offscreen_bond_cells
                .binary_search_by_key(&cell_id, |anchor| anchor.cell_id)
                .ok()
                .map(|index| self.offscreen_bond_cells[index])
        })
    }

    fn cell(&self, cell_id: u64) -> Option<FxCellAnchor> {
        ViewFrame::cell(self, cell_id).map(|cell| {
            FxCellAnchor::new(
                cell.id,
                Vec2::new(cell.world_x, cell.world_y),
                Vec2::new(cell.screen_x, cell.screen_y),
                cell.screen_radius,
                FxLodTier::from_lod_level(cell.lod_level),
            )
        })
    }

    fn bond(&self, bond_id: u64) -> Option<FxBondAnchor> {
        self.bonds
            .binary_search_by_key(&bond_id, |bond| bond.bond_id)
            .ok()
            .map(|index| {
                let bond = &self.bonds[index];
                let a_level = ViewFrame::cell(self, bond.a_id).map(|cell| cell.lod_level);
                let b_level = ViewFrame::cell(self, bond.b_id).map(|cell| cell.lod_level);
                let level = match (a_level, b_level) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(level), None) | (None, Some(level)) => Some(level),
                    (None, None) => None,
                };
                let tier = level.map_or_else(
                    || FxLodTier::from_frame_tier(bond.tier),
                    FxLodTier::from_lod_level,
                );
                FxBondAnchor::new(bond.bond_id, bond.a_id, bond.b_id, bond.a, bond.b, tier)
            })
    }

    fn viewport(&self) -> Option<ScreenRect> {
        if self.viewport.width.is_finite()
            && self.viewport.height.is_finite()
            && self.viewport.width > 0.0
            && self.viewport.height > 0.0
        {
            Some(ScreenRect::from_viewport(self.viewport))
        } else {
            None
        }
    }

    fn world_to_screen(&self, world: Vec2) -> Option<Vec2> {
        let screen = self.camera.world_to_screen(world, self.viewport);
        screen.is_finite().then_some(screen)
    }

    fn zoom(&self) -> f32 {
        self.camera.zoom()
    }
}

/// Lightweight scene map for tests/headless callers that do not build a full
/// [`ViewFrame`].
#[derive(Debug, Clone, Default)]
pub struct FxSceneMap {
    cells: Vec<FxCellAnchor>,
    bonds: Vec<FxBondAnchor>,
    viewport: Option<ScreenRect>,
    projection: Option<(Camera, ViewSize)>,
    world_size: Option<FxWorldSize>,
}

impl FxSceneMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_viewport(mut self, viewport: ScreenRect) -> Self {
        self.viewport = Some(viewport);
        self
    }

    pub fn with_projection(mut self, camera: Camera, viewport: ViewSize) -> Self {
        self.projection = Some((camera, viewport));
        self
    }

    pub fn with_world_size(mut self, world_size: FxWorldSize) -> Self {
        self.world_size = Some(world_size);
        self
    }

    pub fn add_cell(&mut self, cell: FxCellAnchor) -> &mut Self {
        self.cells
            .retain(|existing| existing.cell_id != cell.cell_id);
        self.cells.push(cell);
        self.cells.sort_by_key(|anchor| anchor.cell_id);
        self
    }

    pub fn add_bond(&mut self, bond: FxBondAnchor) -> &mut Self {
        self.bonds
            .retain(|existing| existing.bond_id != bond.bond_id);
        self.bonds.push(bond);
        self.bonds.sort_by_key(|anchor| anchor.bond_id);
        self
    }

    pub fn cells(&self) -> &[FxCellAnchor] {
        &self.cells
    }

    pub fn bonds(&self) -> &[FxBondAnchor] {
        &self.bonds
    }
}

impl FxSceneSource for FxSceneMap {
    fn cell(&self, cell_id: u64) -> Option<FxCellAnchor> {
        self.cells
            .binary_search_by_key(&cell_id, |anchor| anchor.cell_id)
            .ok()
            .map(|index| self.cells[index])
    }

    fn bond(&self, bond_id: u64) -> Option<FxBondAnchor> {
        self.bonds
            .binary_search_by_key(&bond_id, |anchor| anchor.bond_id)
            .ok()
            .map(|index| self.bonds[index])
    }

    fn viewport(&self) -> Option<ScreenRect> {
        self.viewport
    }

    fn world_to_screen(&self, world: Vec2) -> Option<Vec2> {
        if let Some((camera, viewport)) = self.projection {
            let screen = camera.world_to_screen(world, viewport);
            screen.is_finite().then_some(screen)
        } else {
            world.is_finite().then_some(world)
        }
    }

    fn zoom(&self) -> f32 {
        self.projection.map_or(1.0, |(camera, _)| camera.zoom())
    }

    fn world_size(&self) -> Option<FxWorldSize> {
        self.world_size
    }
}

// ---------------------------------------------------------------------------
// Render-ready descriptors
// ---------------------------------------------------------------------------

/// Screen-space anchor with both world and screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxAnchor {
    pub cell_id: u64,
    pub world: Vec2,
    pub screen: Vec2,
    pub radius_px: f32,
    pub tier: FxLodTier,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxRing {
    pub center: Vec2,
    pub radius_px: f32,
    pub stroke_px: f32,
    pub progress: f32,
    pub alpha: f32,
    pub dashed: bool,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxSegment {
    pub a: Vec2,
    pub b: Vec2,
    pub width_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxArc {
    pub center: Vec2,
    pub radius_px: f32,
    /// Angle in screen space (radians, y down).
    pub start_angle_rad: f32,
    pub sweep_rad: f32,
    pub width_px: f32,
    pub progress: f32,
    pub alpha: f32,
    pub dashed: bool,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxCross {
    pub center: Vec2,
    pub size_px: f32,
    pub rotation_rad: f32,
    pub width_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxWedge {
    pub base_a: Vec2,
    pub base_b: Vec2,
    pub tip: Vec2,
    pub double_contour: bool,
    pub progress: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxShard {
    /// Deterministic starting point (on the ghost/membrane rim).
    pub origin: Vec2,
    /// Unit direction of travel in screen space.
    pub direction: Vec2,
    pub length_px: f32,
    pub width_px: f32,
    pub distance_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxGlyph {
    pub position: Vec2,
    pub glyph: &'static str,
    pub size_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxPacket {
    pub substance: FxSubstance,
    pub shape: FxSubstanceShape,
    pub glyph: &'static str,
    /// True for `DIGEST` reverse extraction packets (`target -> attacker`).
    pub extraction: bool,
    pub from: Vec2,
    pub to: Vec2,
    pub position: Vec2,
    /// Unit direction of travel in screen space.
    pub direction: Vec2,
    pub progress: f32,
    /// Intensity step `1..=3`.
    pub intensity: u8,
    pub amount_raw: u64,
    pub size_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

/// Non-color shape family of a damage visual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxDamageShape {
    /// Contact cross/arc.
    Contact,
    /// Toxin droplets/inward strokes plus dashed ring.
    ToxinDroplets,
    /// Photo radial rays.
    PhotoRays,
    /// Thermal rim wave.
    ThermalWave,
    /// Neutral unknown/environmental ring/cross.
    NeutralRing,
}

impl FxDamageShape {
    pub const fn from_kind(kind: FxDamageKind) -> Self {
        match kind {
            FxDamageKind::Contact => Self::Contact,
            FxDamageKind::Toxin => Self::ToxinDroplets,
            FxDamageKind::Photo => Self::PhotoRays,
            FxDamageKind::Thermal => Self::ThermalWave,
            FxDamageKind::Other => Self::NeutralRing,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Contact => "contact",
            Self::ToxinDroplets => "toxin_droplets",
            Self::PhotoRays => "photo_rays",
            Self::ThermalWave => "thermal_wave",
            Self::NeutralRing => "neutral_ring",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxAttackDescriptor {
    pub attack_kind: FxAttackKind,
    pub source: FxAnchor,
    pub target: FxAnchor,
    /// Point on the source rim facing the target.
    pub contact_from: Vec2,
    /// Point on the target rim facing the source (clamped to a short wedge).
    pub contact_to: Vec2,
    /// Unit contact direction `source -> target` in screen space.
    pub contact_direction: Vec2,
    pub wedge: Option<FxWedge>,
    pub impact_ring: FxRing,
    pub notches: Vec<FxSegment>,
    /// `DIGEST` only: nonzero `B`/`M`/`F` extraction packets (`target -> source`).
    pub packets: Vec<FxPacket>,
    /// Outer mitigated layer (only when `damage_mitigated_raw > 0`).
    pub mitigated_arc: Option<FxArc>,
    pub ruptured: bool,
    /// Deterministic 4–6 shard directions for `ruptured=true` (Near/Mid only).
    pub rupture_shards: Vec<FxShard>,
    pub applied_raw: i64,
    pub mitigated_raw: i64,
    pub applied_severity: FxSeverityBucket,
    pub mitigated_severity: FxSeverityBucket,
    pub energy_received_raw: i64,
    pub biomass_raw: i64,
    pub membrane_raw: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxDamageDescriptor {
    pub damage_kind: FxDamageKind,
    pub shape: FxDamageShape,
    pub target: FxAnchor,
    pub requested_raw: i64,
    pub applied_raw: i64,
    pub envelope_mitigated_raw: i64,
    pub pigment_mitigated_raw: i64,
    pub reinforcement_mitigated_raw: i64,
    pub mitigated_raw: i64,
    pub applied_severity: FxSeverityBucket,
    pub mitigated_severity: FxSeverityBucket,
    /// Outer protection segment (only when `mitigated_raw > 0`).
    pub mitigated_arc: Option<FxArc>,
    /// Inner applied flash/arc (only when `applied_raw > 0`).
    pub applied_arc: Option<FxArc>,
    pub rays: Vec<FxSegment>,
    pub droplets: Vec<FxSegment>,
    pub wave: Option<FxArc>,
    pub cross: Option<FxCross>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxGhostPose {
    pub center_world: Vec2,
    pub center_screen: Vec2,
    pub radius_px: f32,
    pub color: Rgb8,
    pub genome: Option<[u8; 32]>,
    pub alpha: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxDeathDescriptor {
    pub cause: FxDeathCause,
    pub group: FxDeathGroup,
    pub ghost: FxGhostPose,
    pub ring: FxRing,
    pub shards: Vec<FxShard>,
    pub cross: Option<FxCross>,
    pub evaporation_strokes: Vec<FxSegment>,
    pub glyphs: Vec<FxGlyph>,
    /// Persistent static dashed ring + `×` for a selected death ghost.
    pub persistent_marker: bool,
    pub marker_label: Option<&'static str>,
    pub genome: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxTransferDescriptor {
    pub substance: FxSubstance,
    pub shape: FxSubstanceShape,
    pub glyph: &'static str,
    pub source: FxAnchor,
    pub target: FxAnchor,
    pub bond_id: Option<u64>,
    /// First displayed segment, also used to anchor the label.
    pub line_start: Vec2,
    pub line_end: Vec2,
    pub direction: Vec2,
    pub amount_raw: u64,
    /// Intensity step `1..=3` from the (coalesced) `amount_raw`.
    pub intensity: u8,
    pub packets: Vec<FxPacket>,
    pub chevrons: Vec<Vec2>,
    pub baseline: FxSegment,
    /// Up to two further visible pieces after crossing the world edges.
    pub continuation: Vec<FxSegment>,
    pub arrival_ring: Option<FxRing>,
    pub color: Rgb8,
}

/// Polarity of neural signals (`+` excitation / `−` inhibition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxSignalPolarity {
    Excite,
    Inhibit,
    Neutral,
}

impl FxSignalPolarity {
    pub const fn from_amplitude(amplitude_raw: i64) -> Self {
        if amplitude_raw > 0 {
            Self::Excite
        } else if amplitude_raw < 0 {
            Self::Inhibit
        } else {
            Self::Neutral
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Excite => "+",
            Self::Inhibit => "−",
            Self::Neutral => "•",
        }
    }

    pub const fn filled(self) -> bool {
        matches!(self, Self::Excite)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Excite => "excite",
            Self::Inhibit => "inhibit",
            Self::Neutral => "neutral",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxImpulseDescriptor {
    pub source: Option<FxAnchor>,
    pub target: FxAnchor,
    pub bond_id: u64,
    pub source_tick: u64,
    pub due_tick: u64,
    pub amplitude_raw: i64,
    pub polarity: FxSignalPolarity,
    pub glyph: &'static str,
    pub filled: bool,
    /// Tick-bound progress `(tick - source_tick) / (due_tick - source_tick)`.
    pub progress: f32,
    pub position: Vec2,
    pub direction: Option<Vec2>,
    pub radius_px: f32,
    pub arrival_only: bool,
    pub frozen: bool,
    pub color: Rgb8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxFireDescriptor {
    pub cell: FxAnchor,
    pub bond_id: u64,
    pub potential_before_raw: i64,
    pub threshold_raw: i64,
    pub potential_after_raw: i64,
    pub polarity: FxSignalPolarity,
    pub glyph: &'static str,
    pub filled: bool,
    pub threshold_ratio: Option<f32>,
    pub ring: FxRing,
    pub threshold_ring: Option<FxRing>,
    pub color: Rgb8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxPlasticityDescriptor {
    pub cell_id: u64,
    pub bond_id: u64,
    pub midpoint: Vec2,
    pub direction: Vec2,
    pub old_weight_raw: i64,
    pub new_weight_raw: i64,
    pub delta_raw: i64,
    pub strengthened: bool,
    pub energy_spent_raw: i64,
    pub glyph: &'static str,
    pub size_px: f32,
    pub alpha: f32,
    pub color: Rgb8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxSignalDescriptor {
    pub emitter: FxAnchor,
    pub channel: u8,
    pub strength_raw: i64,
    pub rings: Vec<FxRing>,
    pub glyph: &'static str,
    pub color: Rgb8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FxDescriptor {
    Attack(FxAttackDescriptor),
    Damage(FxDamageDescriptor),
    Death(FxDeathDescriptor),
    Transfer(FxTransferDescriptor),
    TransmissionImpulse(FxImpulseDescriptor),
    TransmissionFire(FxFireDescriptor),
    TransmissionPlasticity(FxPlasticityDescriptor),
    SignalEmit(FxSignalDescriptor),
}

/// Rich effect kind used for legend/label lookup and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxEffectKind {
    Attack(FxAttackKind),
    Damage(FxDamageKind),
    Death(FxDeathCause),
    Transfer(FxSubstance),
    TransmissionImpulse,
    TransmissionFire,
    TransmissionPlasticity,
    SignalEmit,
}

impl FxEffectKind {
    pub fn event_type(self) -> FxEventType {
        match self {
            Self::Attack(_) => FxEventType::Attack,
            Self::Damage(_) => FxEventType::Damage,
            Self::Death(_) => FxEventType::Death,
            Self::Transfer(_) => FxEventType::Transfer,
            Self::TransmissionImpulse => FxEventType::TransmissionImpulse,
            Self::TransmissionFire => FxEventType::TransmissionFire,
            Self::TransmissionPlasticity => FxEventType::TransmissionPlasticity,
            Self::SignalEmit => FxEventType::SignalEmit,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Attack(kind) => kind.label(),
            Self::Damage(kind) => kind.label(),
            Self::Death(cause) => cause.label(),
            Self::Transfer(substance) => substance.glyph(),
            Self::TransmissionImpulse => "Impulse",
            Self::TransmissionFire => "TransmissionFire",
            Self::TransmissionPlasticity => "Plasticity",
            Self::SignalEmit => "SignalEmit",
        }
    }
}

/// One render-ready VFX descriptor for a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FxInstance {
    pub event_id: FxEventId,
    pub kind: FxEffectKind,
    /// Linear 0..1 progress over the UI afterglow (or tick progress for
    /// impulses). In reduced motion this is a fixed static value.
    pub progress: f32,
    /// `easing.apply(progress)` (or the static reduced-motion value).
    pub eased_progress: f32,
    pub easing: FxEasing,
    pub alpha: f32,
    pub severity: FxSeverityBucket,
    pub lod: FxLodTier,
    pub reduced_motion: bool,
    /// `true` while the UI clock is paused (progress frozen).
    pub frozen: bool,
    pub glyph: &'static str,
    pub label: &'static str,
    pub short_description: String,
    pub aria_text: String,
    pub color: Rgb8,
    pub palette_version: u16,
    pub descriptor: FxDescriptor,
}

/// Why an event/effect could not be rendered as geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxUnavailableReason {
    SelfTargetAttack,
    UnknownSubstance(u8),
    ZeroTransferAmount,
    NoDamageLayers,
    MissingDeathPose,
    MissingSourceCell,
    MissingTargetCell,
    MissingBond,
    InvalidGeometry,
    NonFiniteGeometry,
}

impl FxUnavailableReason {
    pub const fn label(self) -> &'static str {
        match self {
            Self::SelfTargetAttack => "self_target_attack",
            Self::UnknownSubstance(_) => "unknown_substance",
            Self::ZeroTransferAmount => "zero_transfer_amount",
            Self::NoDamageLayers => "no_damage_layers",
            Self::MissingDeathPose => "missing_death_pose",
            Self::MissingSourceCell => "missing_source_cell",
            Self::MissingTargetCell => "missing_target_cell",
            Self::MissingBond => "missing_bond",
            Self::InvalidGeometry => "invalid_geometry",
            Self::NonFiniteGeometry => "non_finite_geometry",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxUnavailableEffect {
    pub event_id: FxEventId,
    pub event_type: FxEventType,
    pub reason: FxUnavailableReason,
}

/// Result of ingesting one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxIngestStatus {
    Accepted,
    Coalesced,
    Duplicate,
    /// The event was structurally valid and identity-deduplicated, but its
    /// flash onset exceeded the per-cell one-second flash budget. The event
    /// remains in the caller's log; only the visual flash is suppressed.
    SuppressedFlash,
    Rejected(FxUnavailableReason),
}

/// Per-frame counters. `evicted`/`coalesced` may include work done between
/// updates that is flushed on the next update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FxFrameStats {
    pub active_effects: usize,
    pub emitted_instances: usize,
    pub expired: usize,
    pub evicted: usize,
    pub coalesced: usize,
    pub culled_offscreen: usize,
    pub suppressed_lod: usize,
    pub flashes_suppressed: usize,
    pub unavailable: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FxFrameOutput {
    pub instances: Vec<FxInstance>,
    pub unavailable: Vec<FxUnavailableEffect>,
    pub stats: FxFrameStats,
    pub effective_now_ms: u64,
    pub effective_tick: u64,
    pub paused: bool,
    pub reduced_motion: bool,
    pub palette_version: u16,
}

impl FxFrameOutput {
    pub fn instance(&self, event_id: FxEventId) -> Option<&FxInstance> {
        self.instances
            .iter()
            .find(|instance| instance.event_id == event_id)
    }
}

/// Optional per-update scene overrides.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FxUpdateOptions {
    /// Toroidal world dimensions for contacts, packets and impulses.
    pub world_size: Option<FxWorldSize>,
    /// Explicit viewport bounds for early culling (overrides scene viewport).
    pub viewport: Option<ScreenRect>,
    /// Selected cell id (drives persistent death ghost marker).
    pub selected_cell: Option<u64>,
    /// Explicit LOD override for effects (e.g. death ghosts outside the frame).
    pub lod_override: Option<FxLodTier>,
}

// ---------------------------------------------------------------------------
// Clock and timeline
// ---------------------------------------------------------------------------

/// Frame clock supplied by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FxClock {
    /// Raw UI time in milliseconds (monotonic; paused intervals are removed
    /// internally so effects freeze without jumping after resume).
    pub now_ms: u64,
    /// Simulation tick used for `due_tick`-bound transmission impulses and
    /// other tick-addressed facts.
    pub tick: u64,
    /// When `true`, UI progress and tick progress are frozen at the last
    /// unpaused values.
    pub paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TransferCoalesceKey {
    bond_id: Option<u64>,
    substance: u8,
    source_cell: u64,
    target_cell: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct DamageCoalesceKey {
    target_cell: u64,
    kind: FxDamageKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ImpulseCoalesceKey {
    bond_id: u64,
    source_cell: u64,
    target_cell: u64,
    due_tick: u64,
}

#[derive(Debug, Clone)]
struct ActiveEffect {
    event_id: FxEventId,
    kind: FxEventKind,
    started_ms: u64,
    last_update_ms: u64,
    /// The impulse arrived after its `due_tick` (or was immediate).
    late_delivery: bool,
    /// Effective UI time when the impulse reached its target.
    arrival_ms: Option<u64>,
}

impl ActiveEffect {
    fn instant(event: FxEvent, now: u64) -> Self {
        Self {
            event_id: event.id,
            kind: event.kind,
            started_ms: now,
            last_update_ms: now,
            late_delivery: false,
            arrival_ms: None,
        }
    }

    fn death_cell(&self) -> Option<u64> {
        match &self.kind {
            FxEventKind::Death(death) => Some(death.cell_id),
            _ => None,
        }
    }
}

/// Cumulative counters for diagnostics/tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FxTimelineCounters {
    pub ingested: u64,
    pub duplicates: u64,
    pub coalesced: u64,
    pub evicted: u64,
    pub expired: u64,
    pub flashes_suppressed: u64,
    pub rejected: u64,
}

/// Deterministic event-to-descriptor timeline.
#[derive(Debug, Clone)]
pub struct FxTimeline {
    config: FxConfig,
    active: Vec<ActiveEffect>,
    /// A selected cell may outlive its transient death effect across a gap.
    /// Reserve one budget slot without treating this marker as a new event.
    selected_marker: Option<ActiveEffect>,
    seen_ids: HashSet<FxEventId>,
    seen_order: VecDeque<FxEventId>,
    seen_impulse_keys: HashSet<ImpulseCoalesceKey>,
    /// Per-cell flash onset times (effective UI ms) within the sliding window.
    flash_history: HashMap<u64, VecDeque<u64>>,
    pending_coalesced: usize,
    pending_evicted: usize,
    pending_flashes_suppressed: usize,
    pending_unavailable: Vec<FxUnavailableEffect>,
    counters: FxTimelineCounters,
    clock_seen: bool,
    effective_now_ms: u64,
    effective_tick: u64,
    paused_offset_ms: u64,
    paused_at_raw_ms: Option<u64>,
    was_paused: bool,
}

impl Default for FxTimeline {
    fn default() -> Self {
        Self::new(FxConfig::default())
    }
}

impl FxTimeline {
    pub fn new(config: FxConfig) -> Self {
        Self {
            config: config.sanitized(),
            active: Vec::new(),
            selected_marker: None,
            seen_ids: HashSet::new(),
            seen_order: VecDeque::new(),
            seen_impulse_keys: HashSet::new(),
            flash_history: HashMap::new(),
            pending_coalesced: 0,
            pending_evicted: 0,
            pending_flashes_suppressed: 0,
            pending_unavailable: Vec::new(),
            counters: FxTimelineCounters::default(),
            clock_seen: false,
            effective_now_ms: 0,
            effective_tick: 0,
            paused_offset_ms: 0,
            paused_at_raw_ms: None,
            was_paused: false,
        }
    }

    pub fn config(&self) -> &FxConfig {
        &self.config
    }

    /// Updates reduced-motion mode while keeping active effects and identity
    /// deduplication intact (used by the desktop settings toggle).
    pub fn set_reduced_motion(&mut self, reduced_motion: bool) {
        self.config.reduced_motion = reduced_motion;
    }

    pub fn counters(&self) -> FxTimelineCounters {
        self.counters
    }

    pub fn effective_now_ms(&self) -> u64 {
        self.effective_now_ms
    }

    pub fn effective_tick(&self) -> u64 {
        self.effective_tick
    }

    pub fn active_count(&self) -> usize {
        self.active.len() + usize::from(self.selected_marker.is_some())
    }

    pub fn is_empty(&self) -> bool {
        self.active_count() == 0
    }

    /// Observes a clock without rendering; useful before ingesting a batch so
    /// instant afterglows start at the intended UI time.
    pub fn set_clock(&mut self, clock: FxClock) {
        self.observe_clock(clock);
    }

    /// Clears active effects (e.g. on `FrameGap`/restore/fork) while retaining
    /// deduplication memory so repeated old event ids are still ignored.
    pub fn clear_active(&mut self) {
        self.active.clear();
        self.selected_marker = None;
        self.seen_impulse_keys.clear();
        self.flash_history.clear();
        self.pending_unavailable.clear();
        self.pending_coalesced = 0;
        self.pending_evicted = 0;
        self.pending_flashes_suppressed = 0;
    }

    /// Full reset: active effects, dedup memory, impulse coalescence keys,
    /// pending counters and clock tracking.
    pub fn reset(&mut self) {
        self.active.clear();
        self.selected_marker = None;
        self.seen_ids.clear();
        self.seen_order.clear();
        self.seen_impulse_keys.clear();
        self.flash_history.clear();
        self.pending_coalesced = 0;
        self.pending_evicted = 0;
        self.pending_flashes_suppressed = 0;
        self.pending_unavailable.clear();
        self.counters = FxTimelineCounters::default();
        self.clock_seen = false;
        self.effective_now_ms = 0;
        self.effective_tick = 0;
        self.paused_offset_ms = 0;
        self.paused_at_raw_ms = None;
        self.was_paused = false;
    }

    fn observe_clock(&mut self, clock: FxClock) {
        let raw = clock.now_ms;
        if !self.clock_seen {
            self.clock_seen = true;
            self.effective_now_ms = raw;
            self.effective_tick = clock.tick;
            self.was_paused = clock.paused;
            if clock.paused {
                self.paused_at_raw_ms = Some(raw);
            }
            return;
        }
        if clock.paused {
            if !self.was_paused {
                // Account for the unpaused interval up to the pause transition,
                // then freeze effective time/tick until resume.
                self.effective_now_ms = raw.saturating_sub(self.paused_offset_ms);
                self.effective_tick = clock.tick;
                self.paused_at_raw_ms = Some(raw);
                self.was_paused = true;
            }
            // Keep effective_now_ms/effective_tick frozen while paused.
        } else {
            if self.was_paused {
                if let Some(paused_raw) = self.paused_at_raw_ms.take() {
                    self.paused_offset_ms = self
                        .paused_offset_ms
                        .saturating_add(raw.saturating_sub(paused_raw));
                }
                self.was_paused = false;
            }
            self.effective_now_ms = raw.saturating_sub(self.paused_offset_ms);
            self.effective_tick = clock.tick;
        }
    }

    fn remember_seen(&mut self, id: FxEventId) {
        self.seen_ids.insert(id);
        self.seen_order.push_back(id);
        while self.seen_order.len() > FX_MAX_SEEN_IDS {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen_ids.remove(&old);
            }
        }
    }

    fn eviction_key(active: &ActiveEffect) -> (u8, u64, FxEventId) {
        let protected = matches!(&active.kind, FxEventKind::Death(death) if death.selected);
        (u8::from(protected), active.started_ms, active.event_id)
    }

    fn enforce_budget(&mut self) {
        let budget = self.config.max_active_effects.max(1);
        while self.active_count() > budget {
            let mut victim = 0usize;
            for index in 1..self.active.len() {
                if Self::eviction_key(&self.active[index])
                    < Self::eviction_key(&self.active[victim])
                {
                    victim = index;
                }
            }
            self.active.remove(victim);
            self.pending_evicted += 1;
            self.counters.evicted = self.counters.evicted.saturating_add(1);
        }
    }

    /// Restores a static selection marker without replaying a flash, reserving
    /// an event id or replacing a real death animation still on the timeline.
    pub fn set_selected_death_marker(&mut self, marker: Option<(FxEventId, FxDeathEvent)>) {
        let Some((id, death)) = marker.filter(|_| self.config.keep_selected_death_marker) else {
            self.selected_marker = None;
            return;
        };
        if self.selected_marker.as_ref().is_some_and(|active| {
            active.event_id == id && active.death_cell() == Some(death.cell_id)
        }) {
            return;
        }
        self.selected_marker = None;
        if self
            .active
            .iter()
            .any(|active| active.death_cell() == Some(death.cell_id))
        {
            return;
        }
        let mut event = FxEvent::new(id, FxEventKind::Death(death));
        event.sanitize();
        if matches!(&event.kind, FxEventKind::Death(death) if death.pose_available) {
            self.selected_marker = Some(ActiveEffect::instant(event, self.effective_now_ms));
            self.enforce_budget();
        }
    }

    /// Cells that receive a flash-like transient for this event (attack impact,
    /// damage flash, death burst, threshold fire, broadcast signal). Directed
    /// flows (`TRANSFER`) and neural impulse markers are not counted as flashes.
    fn flash_cells_for(kind: &FxEventKind) -> ([u64; 2], usize) {
        match kind {
            FxEventKind::Attack(attack) => ([attack.target_cell, 0], 1),
            FxEventKind::Damage(damage) => ([damage.target_cell, 0], 1),
            FxEventKind::Death(death) => ([death.cell_id, 0], 1),
            FxEventKind::TransmissionFire(fire) => ([fire.cell_id, 0], 1),
            FxEventKind::SignalEmit(signal) => ([signal.cell_id, 0], 1),
            FxEventKind::Transfer(_)
            | FxEventKind::TransmissionImpulse(_)
            | FxEventKind::TransmissionPlasticity(_) => ([0, 0], 0),
        }
    }

    /// Applies the per-cell flash limiter (docs/18 §1: no more than ~3 flashes
    /// per second per cell). Events sharing the same effective UI millisecond
    /// belong to one visual burst and count once. Returns `true` when the new
    /// onset must be suppressed.
    fn note_flash(&mut self, now: u64, cells: &[u64]) -> bool {
        let limit = self.config.max_flashes_per_cell_per_second.min(60);
        if limit == 0 || cells.is_empty() {
            return false;
        }
        let window = FX_FLASH_WINDOW_MS;
        for &cell in cells {
            let Some(history) = self.flash_history.get(&cell) else {
                continue;
            };
            let mut onsets_in_window = 0u32;
            let mut same_burst = false;
            for &onset in history.iter().rev() {
                if now.saturating_sub(onset) >= window {
                    break;
                }
                if onset == now {
                    same_burst = true;
                }
                onsets_in_window = onsets_in_window.saturating_add(1);
            }
            if !same_burst && onsets_in_window >= limit {
                return true;
            }
        }
        for &cell in cells {
            if !self.flash_history.contains_key(&cell)
                && self.flash_history.len() >= FX_MAX_TRACKED_FLASH_CELLS
            {
                self.flash_history.retain(|_, history| {
                    while let Some(&front) = history.front() {
                        if now.saturating_sub(front) >= window {
                            history.pop_front();
                        } else {
                            break;
                        }
                    }
                    !history.is_empty()
                });
                if !self.flash_history.contains_key(&cell)
                    && self.flash_history.len() >= FX_MAX_TRACKED_FLASH_CELLS
                    && let Some(oldest_cell) = self.flash_history.keys().min().copied()
                {
                    self.flash_history.remove(&oldest_cell);
                }
            }
            let history = self.flash_history.entry(cell).or_default();
            while let Some(&front) = history.front() {
                if now.saturating_sub(front) >= window {
                    history.pop_front();
                } else {
                    break;
                }
            }
            if history.back().copied() != Some(now) {
                history.push_back(now);
            }
        }
        false
    }

    fn push_unavailable(
        &mut self,
        event_id: FxEventId,
        event_type: FxEventType,
        reason: FxUnavailableReason,
    ) -> FxIngestStatus {
        self.pending_unavailable.push(FxUnavailableEffect {
            event_id,
            event_type,
            reason,
        });
        self.counters.rejected = self.counters.rejected.saturating_add(1);
        FxIngestStatus::Rejected(reason)
    }

    /// Ingests one observation event. Unknown/negative/large values are
    /// sanitized; duplicate identities are ignored; transfer, damage and
    /// impulse events coalesce by their documented keys.
    pub fn ingest(&mut self, event: FxEvent) -> FxIngestStatus {
        let event = event.sanitized();
        let id = event.id;
        if self.seen_ids.contains(&id) {
            self.counters.duplicates = self.counters.duplicates.saturating_add(1);
            return FxIngestStatus::Duplicate;
        }
        self.remember_seen(id);
        self.counters.ingested = self.counters.ingested.saturating_add(1);
        let now = self.effective_now_ms;
        let window = u64::from(self.config.coalesce_window_ms);

        match &event.kind {
            FxEventKind::Attack(attack) => {
                if attack.source_cell == attack.target_cell {
                    return self.push_unavailable(
                        id,
                        FxEventType::Attack,
                        FxUnavailableReason::SelfTargetAttack,
                    );
                }
            }
            FxEventKind::Damage(damage) => {
                if damage.applied_raw <= 0 && damage.mitigated_raw() <= 0 {
                    return self.push_unavailable(
                        id,
                        FxEventType::Damage,
                        FxUnavailableReason::NoDamageLayers,
                    );
                }
                let key = DamageCoalesceKey {
                    target_cell: damage.target_cell,
                    kind: damage.kind,
                };
                for active in &mut self.active {
                    if now.saturating_sub(active.last_update_ms) > window {
                        continue;
                    }
                    if let FxEventKind::Damage(existing) = &mut active.kind
                        && existing.target_cell == key.target_cell
                        && existing.kind == key.kind
                    {
                        existing.requested_raw =
                            existing.requested_raw.saturating_add(damage.requested_raw);
                        existing.envelope_mitigated_raw = existing
                            .envelope_mitigated_raw
                            .saturating_add(damage.envelope_mitigated_raw);
                        existing.pigment_mitigated_raw = existing
                            .pigment_mitigated_raw
                            .saturating_add(damage.pigment_mitigated_raw);
                        existing.reinforcement_mitigated_raw = existing
                            .reinforcement_mitigated_raw
                            .saturating_add(damage.reinforcement_mitigated_raw);
                        existing.applied_raw =
                            existing.applied_raw.saturating_add(damage.applied_raw);
                        active.last_update_ms = now;
                        self.pending_coalesced += 1;
                        self.counters.coalesced = self.counters.coalesced.saturating_add(1);
                        return FxIngestStatus::Coalesced;
                    }
                }
            }
            FxEventKind::Death(death) => {
                if !death.pose_available || death.radius <= 0.0 {
                    return self.push_unavailable(
                        id,
                        FxEventType::Death,
                        FxUnavailableReason::MissingDeathPose,
                    );
                }
                // A late fact supplies the cause and real identity for the
                // existing marker. The disappearance was already presented.
                if self
                    .selected_marker
                    .as_ref()
                    .and_then(ActiveEffect::death_cell)
                    == Some(death.cell_id)
                {
                    self.selected_marker = Some(ActiveEffect::instant(event, now));
                    return FxIngestStatus::Accepted;
                }
            }
            FxEventKind::Transfer(transfer) => {
                if transfer.substance_kind().is_none() {
                    return self.push_unavailable(
                        id,
                        FxEventType::Transfer,
                        FxUnavailableReason::UnknownSubstance(transfer.substance),
                    );
                }
                if transfer.amount_raw == 0 {
                    return self.push_unavailable(
                        id,
                        FxEventType::Transfer,
                        FxUnavailableReason::ZeroTransferAmount,
                    );
                }
                let key = TransferCoalesceKey {
                    bond_id: transfer.bond_id,
                    substance: transfer.substance,
                    source_cell: transfer.source_cell,
                    target_cell: transfer.target_cell,
                };
                for active in &mut self.active {
                    if now.saturating_sub(active.last_update_ms) > window {
                        continue;
                    }
                    if let FxEventKind::Transfer(existing) = &mut active.kind {
                        let existing_key = TransferCoalesceKey {
                            bond_id: existing.bond_id,
                            substance: existing.substance,
                            source_cell: existing.source_cell,
                            target_cell: existing.target_cell,
                        };
                        if existing_key == key {
                            existing.amount_raw =
                                existing.amount_raw.saturating_add(transfer.amount_raw);
                            active.last_update_ms = now;
                            self.pending_coalesced += 1;
                            self.counters.coalesced = self.counters.coalesced.saturating_add(1);
                            return FxIngestStatus::Coalesced;
                        }
                    }
                }
            }
            FxEventKind::TransmissionImpulse(impulse) => {
                let key = ImpulseCoalesceKey {
                    bond_id: impulse.bond_id,
                    source_cell: impulse.source_cell,
                    target_cell: impulse.target_cell,
                    due_tick: impulse.due_tick,
                };
                if !self.seen_impulse_keys.insert(key) {
                    self.pending_coalesced += 1;
                    self.counters.coalesced = self.counters.coalesced.saturating_add(1);
                    return FxIngestStatus::Coalesced;
                }
                let late_delivery = impulse.due_tick <= id.tick
                    || (self.clock_seen && self.effective_tick >= impulse.due_tick);
                let arrival_ms = late_delivery.then_some(now);
                let kind = event.kind;
                self.active.push(ActiveEffect {
                    event_id: id,
                    kind,
                    started_ms: now,
                    last_update_ms: now,
                    late_delivery,
                    arrival_ms,
                });
                self.enforce_budget();
                return FxIngestStatus::Accepted;
            }
            FxEventKind::TransmissionFire(_)
            | FxEventKind::TransmissionPlasticity(_)
            | FxEventKind::SignalEmit(_) => {}
        }

        let (flash_cells, flash_len) = Self::flash_cells_for(&event.kind);
        if flash_len > 0 && self.note_flash(now, &flash_cells[..flash_len]) {
            self.pending_flashes_suppressed += 1;
            self.counters.flashes_suppressed = self.counters.flashes_suppressed.saturating_add(1);
            return FxIngestStatus::SuppressedFlash;
        }
        self.active.push(ActiveEffect::instant(event, now));
        self.enforce_budget();
        FxIngestStatus::Accepted
    }

    /// Ingests a batch in order and returns each event's status.
    pub fn ingest_batch<I>(&mut self, events: I) -> Vec<FxIngestStatus>
    where
        I: IntoIterator<Item = FxEvent>,
    {
        events.into_iter().map(|event| self.ingest(event)).collect()
    }

    /// Advances the clock, expires finished effects and builds sorted
    /// render-ready descriptors for the current frame.
    pub fn update<S: FxSceneSource + ?Sized>(
        &mut self,
        clock: FxClock,
        scene: &S,
        options: FxUpdateOptions,
    ) -> FxFrameOutput {
        self.observe_clock(clock);
        let now = self.effective_now_ms;
        let tick = self.effective_tick;
        let paused = self.was_paused;
        let style = self.config.style;
        let selected_override = options.selected_cell;
        let keep_selected_marker = self.config.keep_selected_death_marker;
        let mut expired = 0usize;
        let mut expired_impulse_keys = Vec::new();

        if self
            .selected_marker
            .as_ref()
            .is_some_and(|marker| marker.death_cell() != selected_override)
        {
            self.selected_marker = None;
        }

        self.active.retain_mut(|active| {
            if let FxEventKind::TransmissionImpulse(impulse) = &active.kind
                && active.arrival_ms.is_none()
                && (active.late_delivery
                    || tick >= impulse.due_tick
                    || impulse.due_tick <= active.event_id.tick)
            {
                active.arrival_ms = Some(now);
            }
            let keep = match &active.kind {
                FxEventKind::Death(death) => {
                    let selected = match selected_override {
                        Some(selected) => selected == death.cell_id,
                        None => death.selected,
                    };
                    if selected && keep_selected_marker {
                        true
                    } else {
                        now.saturating_sub(active.started_ms)
                            < duration_for_kind(&active.kind, &style)
                    }
                }
                FxEventKind::TransmissionImpulse(_) => match active.arrival_ms {
                    Some(arrived) => {
                        now.saturating_sub(arrived) < u64::from(style.impulse_arrival_ms)
                    }
                    None => true,
                },
                _ => {
                    now.saturating_sub(active.started_ms) < duration_for_kind(&active.kind, &style)
                }
            };
            if !keep {
                expired += 1;
                if let FxEventKind::TransmissionImpulse(impulse) = &active.kind {
                    expired_impulse_keys.push(ImpulseCoalesceKey {
                        bond_id: impulse.bond_id,
                        source_cell: impulse.source_cell,
                        target_cell: impulse.target_cell,
                        due_tick: impulse.due_tick,
                    });
                }
            }
            keep
        });
        for key in expired_impulse_keys {
            self.seen_impulse_keys.remove(&key);
        }
        self.counters.expired = self.counters.expired.saturating_add(expired as u64);

        let mut stats = FxFrameStats {
            expired,
            evicted: std::mem::take(&mut self.pending_evicted),
            coalesced: std::mem::take(&mut self.pending_coalesced),
            flashes_suppressed: std::mem::take(&mut self.pending_flashes_suppressed),
            ..FxFrameStats::default()
        };
        let mut unavailable = std::mem::take(&mut self.pending_unavailable);
        let viewport = options.viewport.or_else(|| scene.viewport());
        let world_size = options.world_size.or_else(|| scene.world_size());
        let ctx = BuildCtx {
            config: &self.config,
            scene,
            options,
            now_ms: now,
            tick,
            paused,
            reduced_motion: self.config.reduced_motion,
            viewport,
            world_size,
        };
        let mut instances = Vec::with_capacity(self.active_count());
        for (active, marker_only) in self
            .active
            .iter()
            .map(|effect| (effect, false))
            .chain(self.selected_marker.iter().map(|effect| (effect, true)))
        {
            match build_instance(active, &ctx, marker_only) {
                Ok(instance) => instances.push(instance),
                Err(BuildSkip::Unavailable(reason)) => unavailable.push(FxUnavailableEffect {
                    event_id: active.event_id,
                    event_type: active.kind.event_type(),
                    reason,
                }),
                Err(BuildSkip::SuppressedLod) => stats.suppressed_lod += 1,
                Err(BuildSkip::Offscreen) => stats.culled_offscreen += 1,
            }
        }
        instances.sort_by_key(|instance| instance.event_id);
        unavailable.sort_by_key(|item| item.event_id);
        stats.active_effects = self.active_count();
        stats.emitted_instances = instances.len();
        stats.unavailable = unavailable.len();
        FxFrameOutput {
            instances,
            unavailable,
            stats,
            effective_now_ms: now,
            effective_tick: tick,
            paused,
            reduced_motion: self.config.reduced_motion,
            palette_version: self.config.palette.palette_version,
        }
    }
}

// `FxSceneSource` world-size discovery is optional. Keeping it as an inherent
// method on the trait's default implementation avoids requiring every scene to
// carry torus dimensions.
fn attack_duration_ms(attack: &FxAttackEvent, style: &FxStyle) -> u32 {
    let base = match attack.kind {
        FxAttackKind::Puncture => style.attack_fade_ms,
        FxAttackKind::Digest => style
            .digest_packet_delay_ms
            .saturating_add(style.digest_packet_ms)
            .max(style.attack_fade_ms),
    };
    if attack.ruptured {
        base.max(style.rupture_attack_ms)
    } else {
        base
    }
}

fn damage_duration_ms(damage: &FxDamageEvent, style: &FxStyle) -> u32 {
    if damage.applied_raw > 0 {
        style.damage_fade_ms.max(style.damage_applied_ms)
    } else {
        style.damage_mitigated_ms
    }
}

fn death_duration_ms(group: FxDeathGroup, style: &FxStyle) -> u32 {
    match group {
        FxDeathGroup::Rupture => style.death_rupture_ms,
        FxDeathGroup::DamageLimitToxin => style.death_damage_ms,
        FxDeathGroup::StarvationBiomass => style.death_quiet_ms,
        FxDeathGroup::EnvironmentalUserCommand => style.death_neutral_ms,
    }
}

fn duration_for_kind(kind: &FxEventKind, style: &FxStyle) -> u64 {
    match kind {
        FxEventKind::Attack(attack) => u64::from(attack_duration_ms(attack, style)),
        FxEventKind::Damage(damage) => u64::from(damage_duration_ms(damage, style)),
        FxEventKind::Death(death) => u64::from(death_duration_ms(death.cause.group(), style)),
        FxEventKind::Transfer(_) => u64::from(
            style
                .transfer_packet_ms
                .saturating_add(style.transfer_arrival_ms),
        ),
        FxEventKind::TransmissionImpulse(_) => 0,
        FxEventKind::TransmissionFire(_) => u64::from(style.transmission_fire_ms),
        FxEventKind::TransmissionPlasticity(_) => u64::from(style.plasticity_ms),
        FxEventKind::SignalEmit(_) => u64::from(style.signal_emit_ms),
    }
}

// ---------------------------------------------------------------------------
// Descriptor builders
// ---------------------------------------------------------------------------

struct BuildCtx<'a, S: FxSceneSource + ?Sized> {
    config: &'a FxConfig,
    scene: &'a S,
    options: FxUpdateOptions,
    now_ms: u64,
    tick: u64,
    paused: bool,
    reduced_motion: bool,
    viewport: Option<ScreenRect>,
    world_size: Option<FxWorldSize>,
}

enum BuildSkip {
    Unavailable(FxUnavailableReason),
    SuppressedLod,
    Offscreen,
}

struct CommonFx {
    progress: f32,
    eased_progress: f32,
    easing: FxEasing,
    alpha: f32,
    severity: FxSeverityBucket,
    lod: FxLodTier,
    glyph: &'static str,
    label: &'static str,
    color: Rgb8,
    short_description: String,
    aria_text: String,
}

impl CommonFx {
    fn into_instance<S: FxSceneSource + ?Sized>(
        self,
        event_id: FxEventId,
        ctx: &BuildCtx<'_, S>,
        kind: FxEffectKind,
        descriptor: FxDescriptor,
    ) -> FxInstance {
        FxInstance {
            event_id,
            kind,
            progress: self.progress,
            eased_progress: self.eased_progress,
            easing: self.easing,
            alpha: self.alpha,
            severity: self.severity,
            lod: self.lod,
            reduced_motion: ctx.reduced_motion,
            frozen: ctx.paused,
            glyph: self.glyph,
            label: self.label,
            short_description: self.short_description,
            aria_text: self.aria_text,
            color: self.color,
            palette_version: ctx.config.palette.palette_version,
            descriptor,
        }
    }
}

fn progress_fraction(elapsed: u64, duration: u64) -> f32 {
    if duration == 0 {
        1.0
    } else {
        (elapsed as f64 / duration as f64).clamp(0.0, 1.0) as f32
    }
}

fn fade_tail_alpha(elapsed: u64, hold_ms: u64, duration_ms: u64) -> f32 {
    if elapsed <= hold_ms {
        1.0
    } else {
        let span = duration_ms.saturating_sub(hold_ms).max(1);
        (1.0 - (elapsed - hold_ms) as f64 / span as f64).clamp(0.0, 1.0) as f32
    }
}

fn anchor_from_cell(cell: FxCellAnchor) -> Result<FxAnchor, BuildSkip> {
    if !cell.world.is_finite()
        || !cell.screen.is_finite()
        || !cell.screen_radius_px.is_finite()
        || cell.screen_radius_px < 0.0
    {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ));
    }
    Ok(FxAnchor {
        cell_id: cell.cell_id,
        world: cell.world,
        screen: cell.screen,
        radius_px: cell.screen_radius_px,
        tier: cell.tier,
    })
}

fn resolve_tier<S: FxSceneSource + ?Sized>(ctx: &BuildCtx<'_, S>, tier: FxLodTier) -> FxLodTier {
    ctx.options.lod_override.unwrap_or(tier)
}

fn intersects_viewport(viewport: Option<ScreenRect>, center: Vec2, half_extent: f32) -> bool {
    let Some(rect) = viewport else {
        return true;
    };
    if !rect.min_x.is_finite()
        || !rect.min_y.is_finite()
        || !rect.max_x.is_finite()
        || !rect.max_y.is_finite()
        || rect.max_x < rect.min_x
        || rect.max_y < rect.min_y
    {
        return true;
    }
    if !center.is_finite() || !half_extent.is_finite() {
        return true;
    }
    let half = half_extent.abs();
    center.x + half >= rect.min_x
        && center.x - half <= rect.max_x
        && center.y + half >= rect.min_y
        && center.y - half <= rect.max_y
}

fn segment_bounds(a: Vec2, b: Vec2, extra_pad: f32) -> (Vec2, f32) {
    let center = Vec2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let half = (dx * dx + dy * dy).sqrt() * 0.5 + extra_pad.abs() + FX_CULL_MARGIN_PX;
    (center, half)
}

fn point_bounds(center: Vec2, radius_px: f32) -> (Vec2, f32) {
    (center, radius_px.max(0.0) + FX_CULL_MARGIN_PX)
}

fn lerp_vec2(a: Vec2, b: Vec2, t: f32) -> Vec2 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

fn hash_angle(hash: u64, shift: u32) -> f32 {
    let degrees = ((hash >> shift) % 360) as f32;
    degrees * PI / 180.0
}

fn severity_arc_sweep(severity: FxSeverityBucket) -> f32 {
    match severity {
        FxSeverityBucket::None => 0.0,
        FxSeverityBucket::Mild => 0.9,
        FxSeverityBucket::Pronounced => 1.7,
        FxSeverityBucket::Critical => 2.6,
    }
}

fn severity_stroke(severity: FxSeverityBucket) -> f32 {
    match severity {
        FxSeverityBucket::None => 0.0,
        FxSeverityBucket::Mild => 1.5,
        FxSeverityBucket::Pronounced => 2.5,
        FxSeverityBucket::Critical => 4.0,
    }
}

fn severity_radius(severity: FxSeverityBucket) -> f32 {
    match severity {
        FxSeverityBucket::None => 0.0,
        FxSeverityBucket::Mild => 1.0,
        FxSeverityBucket::Pronounced => 1.6,
        FxSeverityBucket::Critical => 2.2,
    }
}

fn amount_u64_to_i64(amount: u64) -> i64 {
    if amount > i64::MAX as u64 {
        i64::MAX
    } else {
        amount as i64
    }
}

fn packet_progress(t_frac: f32, index: usize, count: usize) -> f32 {
    if count <= 1 {
        return t_frac.clamp(0.0, 1.0);
    }
    let step = 0.18_f32;
    let usable = (1.0 - step * (count as f32 - 1.0)).max(0.2);
    let start = index as f32 * step;
    ((t_frac - start) / usable).clamp(0.0, 1.0)
}

struct PacketSpec {
    substance: FxSubstance,
    amount_raw: u64,
    intensity: u8,
}

fn build_packets<S: FxSceneSource + ?Sized>(
    from: Vec2,
    to: Vec2,
    specs: &[PacketSpec],
    t_frac: f32,
    extraction: bool,
    ctx: &BuildCtx<'_, S>,
    path: Option<&WrappedPath>,
) -> Result<Vec<FxPacket>, BuildSkip> {
    let count = specs.len();
    if count == 0 {
        return Ok(Vec::new());
    }
    let invalid = || BuildSkip::Unavailable(FxUnavailableReason::InvalidGeometry);
    let direction = if let Some(path) = path {
        path.direction(ctx.scene).ok_or_else(invalid)?
    } else {
        normalize_vec2(Vec2::new(to.x - from.x, to.y - from.y)).unwrap_or(Vec2::new(1.0, 0.0))
    };
    let mut packets = Vec::with_capacity(count);
    for (index, spec) in specs.iter().enumerate() {
        let (progress, eased, alpha) = if ctx.reduced_motion {
            let frac = if count == 1 {
                0.5
            } else {
                0.3 + 0.4 * index as f32 / (count as f32 - 1.0)
            };
            (frac, frac, 1.0)
        } else {
            let progress = packet_progress(t_frac, index, count);
            let eased = FxEasing::EaseOut.apply(progress);
            (progress, eased, 1.0)
        };
        let position = match path {
            Some(path) => path.position(ctx.scene, eased).ok_or_else(invalid)?,
            None => lerp_vec2(from, to, eased),
        };
        let intensity = spec.intensity.clamp(1, FX_TRANSFER_MAX_INTENSITY);
        packets.push(FxPacket {
            substance: spec.substance,
            shape: spec.substance.shape(),
            glyph: spec.substance.glyph(),
            extraction,
            from,
            to,
            position,
            direction,
            progress,
            intensity,
            amount_raw: spec.amount_raw,
            size_px: 5.0 + f32::from(intensity) * 1.3,
            alpha,
            color: ctx.config.palette.transfer_color(spec.substance),
        });
    }
    Ok(packets)
}

fn shard_directions(hash: u64, count: usize) -> Vec<Vec2> {
    if count == 0 {
        return Vec::new();
    }
    let base = ((hash % 360) as f32) * PI / 180.0;
    let step = TAU / count as f32;
    (0..count)
        .map(|index| {
            let jitter_hash = mix64(hash ^ (index as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let jitter = ((jitter_hash % 1000) as f32 / 1000.0 - 0.5) * step * 0.35;
            let angle = base + index as f32 * step + jitter;
            Vec2::new(angle.cos(), angle.sin())
        })
        .collect()
}

struct RuptureShardSpec {
    event_id: FxEventId,
    palette_version: u16,
    color: Rgb8,
    center: Vec2,
    radius_px: f32,
    progress: f32,
    alpha: f32,
    tier: FxLodTier,
    reduced_motion: bool,
}

fn build_rupture_shards(spec: RuptureShardSpec) -> Vec<FxShard> {
    if spec.tier == FxLodTier::Far {
        return Vec::new();
    }
    let hash = fx_visual_hash(
        b"vitagene-fx-rupture-shards",
        spec.palette_version,
        spec.event_id,
    );
    let span = u64::from(FX_RUPTURE_SHARDS_MAX - FX_RUPTURE_SHARDS_MIN + 1);
    let raw_count = FX_RUPTURE_SHARDS_MIN + (hash % span) as u8;
    let count = if spec.tier == FxLodTier::Mid {
        raw_count.min(3)
    } else {
        raw_count
    };
    let directions = shard_directions(hash, usize::from(count));
    let travel = spec.radius_px * 1.1 + 14.0;
    let distance = if spec.reduced_motion {
        travel * 0.45
    } else {
        travel * spec.progress.clamp(0.0, 1.0)
    };
    let alpha = if spec.reduced_motion {
        1.0
    } else {
        spec.alpha.clamp(0.0, 1.0)
    };
    directions
        .into_iter()
        .map(|direction| FxShard {
            origin: Vec2::new(
                spec.center.x + direction.x * spec.radius_px,
                spec.center.y + direction.y * spec.radius_px,
            ),
            direction,
            length_px: (spec.radius_px * 0.35).clamp(2.0, 10.0),
            width_px: (spec.radius_px * 0.08).clamp(1.0, 3.0),
            distance_px: distance,
            alpha,
            color: spec.color,
        })
        .collect()
}

fn contact_geometry<S: FxSceneSource + ?Sized>(
    ctx: &BuildCtx<'_, S>,
    source: &FxAnchor,
    target: &FxAnchor,
) -> Result<(Vec2, Vec2, f32), BuildSkip> {
    let mut source_screen = source.screen;
    let mut delta = Vec2::new(
        target.screen.x - source.screen.x,
        target.screen.y - source.screen.y,
    );
    if let Some(world_size) = ctx.world_size.filter(|size| size.is_valid()) {
        let world_delta = topology::shortest(source.world, target.world, world_size);
        let origin = ctx
            .scene
            .world_to_screen(source.world)
            .ok_or(BuildSkip::Unavailable(
                FxUnavailableReason::NonFiniteGeometry,
            ))?;
        let mapped = ctx
            .scene
            .world_to_screen(Vec2::new(
                source.world.x + world_delta.x,
                source.world.y + world_delta.y,
            ))
            .ok_or(BuildSkip::Unavailable(
                FxUnavailableReason::NonFiniteGeometry,
            ))?;
        let delta_screen = Vec2::new(mapped.x - origin.x, mapped.y - origin.y);
        if !delta_screen.is_finite() {
            return Err(BuildSkip::Unavailable(
                FxUnavailableReason::NonFiniteGeometry,
            ));
        }
        source_screen = Vec2::new(
            target.screen.x - delta_screen.x,
            target.screen.y - delta_screen.y,
        );
        delta = delta_screen;
    }
    let unit = normalize_vec2(delta)
        .ok_or(BuildSkip::Unavailable(FxUnavailableReason::InvalidGeometry))?;
    let dist = (delta.x * delta.x + delta.y * delta.y).sqrt();
    if !dist.is_finite() {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ));
    }
    Ok((source_screen, unit, dist))
}

fn build_instance<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    ctx: &BuildCtx<'_, S>,
    marker_only: bool,
) -> Result<FxInstance, BuildSkip> {
    match &active.kind {
        FxEventKind::Attack(attack) => build_attack(active, attack, ctx),
        FxEventKind::Damage(damage) => build_damage(active, damage, ctx),
        FxEventKind::Death(death) => build_death(active, death, ctx, marker_only),
        FxEventKind::Transfer(transfer) => build_transfer(active, transfer, ctx),
        FxEventKind::TransmissionImpulse(impulse) => build_impulse(active, impulse, ctx),
        FxEventKind::TransmissionFire(fire) => build_fire(active, fire, ctx),
        FxEventKind::TransmissionPlasticity(plasticity) => {
            build_plasticity(active, plasticity, ctx)
        }
        FxEventKind::SignalEmit(signal) => build_signal(active, signal, ctx),
    }
}

fn build_attack<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    attack: &FxAttackEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let source_raw = ctx
        .scene
        .cell(attack.source_cell)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::MissingSourceCell,
        ))?;
    let target_raw = ctx
        .scene
        .cell(attack.target_cell)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::MissingTargetCell,
        ))?;
    let source = anchor_from_cell(source_raw)?;
    let target = anchor_from_cell(target_raw)?;
    let tier = resolve_tier(ctx, source.tier.max(target.tier));
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let (bounds_center, bounds_half) = segment_bounds(
        source.screen,
        target.screen,
        source.radius_px.max(target.radius_px),
    );
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let (source_screen, unit, dist) = contact_geometry(ctx, &source, &target)?;
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(attack_duration_ms(attack, style));
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let is_digest = attack.kind == FxAttackKind::Digest;
    let hold_ms = if attack.ruptured {
        duration.saturating_mul(3) / 4
    } else if is_digest {
        duration.saturating_sub(60)
    } else {
        u64::from(style.attack_ring_ms).min(duration)
    };
    let alpha = if reduced {
        1.0
    } else {
        fade_tail_alpha(elapsed, hold_ms, duration)
    };
    let source_radius = source.radius_px.max(0.5);
    let target_radius = target.radius_px.max(0.5);
    let contact_from = Vec2::new(
        source_screen.x + unit.x * source_radius,
        source_screen.y + unit.y * source_radius,
    );
    let free = (dist - source_radius - target_radius).max(4.0);
    let contact_to = Vec2::new(
        contact_from.x + unit.x * free,
        contact_from.y + unit.y * free,
    );
    let perpendicular = Vec2::new(-unit.y, unit.x);
    let base_half = (target_radius * 0.22).clamp(2.5, 8.0) * if is_digest { 1.4 } else { 1.0 };
    let spike_progress = if reduced {
        1.0
    } else {
        FxEasing::EaseOut.apply(progress_fraction(elapsed, u64::from(style.attack_spike_ms)))
    };
    let wedge_tip = lerp_vec2(contact_from, contact_to, spike_progress);
    let color = if is_digest {
        palette.digest
    } else {
        palette.attack
    };
    let wedge = Some(FxWedge {
        base_a: Vec2::new(
            contact_from.x + perpendicular.x * base_half,
            contact_from.y + perpendicular.y * base_half,
        ),
        base_b: Vec2::new(
            contact_from.x - perpendicular.x * base_half,
            contact_from.y - perpendicular.y * base_half,
        ),
        tip: wedge_tip,
        double_contour: is_digest,
        progress: spike_progress,
        alpha,
        color,
    });

    let hash = fx_visual_hash(b"vitagene-fx-attack", palette.palette_version, event_id);
    let ring_duration = if attack.ruptured {
        duration.max(1)
    } else {
        u64::from(style.attack_ring_ms).max(1)
    };
    let ring_raw_t = if reduced {
        1.0
    } else {
        progress_fraction(elapsed, ring_duration)
    };
    let ring_progress = if reduced {
        1.0
    } else {
        FxEasing::EaseOut.apply(ring_raw_t)
    };
    let ring_alpha = if reduced {
        1.0
    } else {
        (1.0 - ring_raw_t).clamp(0.0, 1.0)
    };
    let ring_radius = target_radius + ring_progress * (target_radius * 0.9 + 10.0);
    let impact_ring = FxRing {
        center: target.screen,
        radius_px: ring_radius,
        stroke_px: severity_radius(severity_from_raw(attack.damage_applied_raw)).max(1.5),
        progress: ring_progress,
        alpha: ring_alpha,
        dashed: false,
        color,
    };

    let mut notches = Vec::new();
    if tier == FxLodTier::Near {
        let count = 3 + (hash % 2) as usize;
        let notch_alpha = if reduced {
            1.0
        } else {
            (1.0 - progress_fraction(elapsed, u64::from(style.attack_ring_ms).max(1)))
                .clamp(0.0, 1.0)
        };
        let away_angle = (-unit.y).atan2(-unit.x);
        let offsets = [-0.36_f32, -0.12, 0.12, 0.36];
        for offset in offsets.iter().take(count) {
            let angle = away_angle + offset;
            let (sin, cos) = angle.sin_cos();
            let inner = Vec2::new(
                target.screen.x + cos * (target_radius - 1.0),
                target.screen.y + sin * (target_radius - 1.0),
            );
            let outer_len = 5.0 + (hash % 4) as f32;
            let outer = Vec2::new(
                target.screen.x + cos * (target_radius + outer_len),
                target.screen.y + sin * (target_radius + outer_len),
            );
            notches.push(FxSegment {
                a: inner,
                b: outer,
                width_px: 1.5,
                alpha: notch_alpha,
                color,
            });
        }
    }

    let mut packets = Vec::new();
    if is_digest {
        let mut specs: Vec<PacketSpec> = Vec::new();
        if attack.biomass_raw > 0 {
            let amount = attack.biomass_raw as u64;
            specs.push(PacketSpec {
                substance: FxSubstance::B,
                amount_raw: amount,
                intensity: transfer_intensity(amount).clamp(1, FX_TRANSFER_MAX_INTENSITY),
            });
        }
        if attack.membrane_raw > 0 {
            let amount = attack.membrane_raw as u64;
            specs.push(PacketSpec {
                substance: FxSubstance::M,
                amount_raw: amount,
                intensity: transfer_intensity(amount).clamp(1, FX_TRANSFER_MAX_INTENSITY),
            });
        }
        if attack.energy_received_raw > 0 {
            let amount = attack.energy_received_raw as u64;
            specs.push(PacketSpec {
                substance: FxSubstance::F,
                amount_raw: amount,
                intensity: transfer_intensity(amount).clamp(1, FX_TRANSFER_MAX_INTENSITY),
            });
        }
        if tier == FxLodTier::Mid && specs.len() > 1 {
            specs.truncate(1);
        }
        let delay = u64::from(style.digest_packet_delay_ms);
        if reduced || elapsed >= delay {
            let t_frac = progress_fraction(
                elapsed.saturating_sub(delay),
                u64::from(style.digest_packet_ms).max(1),
            );
            // Extraction runs back along the original attack, not a bond.
            let path = WrappedPath::crossing(ctx.world_size, &target, &source, true);
            packets = build_packets(
                target.screen,
                if path.is_some() {
                    source.screen
                } else {
                    source_screen
                },
                &specs,
                t_frac,
                true,
                ctx,
                path.as_ref(),
            )?;
        }
    }

    let mitigated_severity = severity_from_raw(attack.damage_mitigated_raw);
    let mitigated_arc = if attack.damage_mitigated_raw > 0 {
        let mit_ms = u64::from(style.damage_mitigated_ms).max(1);
        let mit_t = if reduced {
            1.0
        } else {
            progress_fraction(elapsed, mit_ms)
        };
        Some(FxArc {
            center: target.screen,
            radius_px: target_radius + 3.0,
            start_angle_rad: hash_angle(hash, 8),
            sweep_rad: severity_arc_sweep(mitigated_severity).max(0.35),
            width_px: severity_stroke(mitigated_severity).max(1.5),
            progress: if reduced {
                1.0
            } else {
                FxEasing::EaseOut.apply(mit_t)
            },
            alpha: if reduced {
                1.0
            } else {
                (1.0 - mit_t).clamp(0.0, 1.0)
            },
            dashed: false,
            color: palette.mitigated,
        })
    } else {
        None
    };

    let rupture_shards = if attack.ruptured {
        build_rupture_shards(RuptureShardSpec {
            event_id,
            palette_version: palette.palette_version,
            color,
            center: target.screen,
            radius_px: target_radius,
            progress: eased,
            alpha: (1.0 - progress).clamp(0.0, 1.0),
            tier,
            reduced_motion: reduced,
        })
    } else {
        Vec::new()
    };

    let applied_severity = severity_from_raw(attack.damage_applied_raw);
    let severity = applied_severity.max(mitigated_severity);
    let glyph = if is_digest { "◈" } else { "✦" };
    let label = attack.kind.label();
    let short_description = if is_digest {
        format!(
            "DIGEST cell {} -> {}: applied {}, biomass {}, membrane {}, fuel {}",
            attack.source_cell,
            attack.target_cell,
            attack.damage_applied_raw,
            attack.biomass_raw,
            attack.membrane_raw,
            attack.energy_received_raw
        )
    } else {
        format!(
            "PUNCTURE cell {} -> {}: applied {}, mitigated {}{}",
            attack.source_cell,
            attack.target_cell,
            attack.damage_applied_raw,
            attack.damage_mitigated_raw,
            if attack.ruptured { ", ruptured" } else { "" }
        )
    };
    let aria_text = format!(
        "{} attack from cell {} to cell {}: damage applied raw {}, mitigated raw {}, energy received raw {}, biomass raw {}, membrane raw {}, ruptured {}",
        label,
        attack.source_cell,
        attack.target_cell,
        attack.damage_applied_raw,
        attack.damage_mitigated_raw,
        attack.energy_received_raw,
        attack.biomass_raw,
        attack.membrane_raw,
        attack.ruptured
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph,
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxAttackDescriptor {
        attack_kind: attack.kind,
        source,
        target,
        contact_from,
        contact_to,
        contact_direction: unit,
        wedge,
        impact_ring,
        notches,
        packets,
        mitigated_arc,
        ruptured: attack.ruptured,
        rupture_shards,
        applied_raw: attack.damage_applied_raw,
        mitigated_raw: attack.damage_mitigated_raw,
        applied_severity: severity_from_raw(attack.damage_applied_raw),
        mitigated_severity,
        energy_received_raw: attack.energy_received_raw,
        biomass_raw: attack.biomass_raw,
        membrane_raw: attack.membrane_raw,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::Attack(attack.kind),
        FxDescriptor::Attack(descriptor),
    ))
}

fn build_damage<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    damage: &FxDamageEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let target_raw = ctx
        .scene
        .cell(damage.target_cell)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::MissingTargetCell,
        ))?;
    let target = anchor_from_cell(target_raw)?;
    let tier = resolve_tier(ctx, target.tier);
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let mitigated_raw = damage.mitigated_raw();
    if damage.applied_raw <= 0 && mitigated_raw <= 0 {
        return Err(BuildSkip::Unavailable(FxUnavailableReason::NoDamageLayers));
    }
    let (bounds_center, bounds_half) = point_bounds(target.screen, target.radius_px);
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(damage_duration_ms(damage, style));
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let alpha = if reduced {
        1.0
    } else if damage.applied_raw > 0 {
        fade_tail_alpha(
            elapsed,
            u64::from(style.damage_applied_ms).min(duration),
            duration,
        )
    } else {
        (1.0 - progress).clamp(0.0, 1.0)
    };
    let mut color = palette.damage_color(damage.kind);
    let mut glyph = damage.kind.glyph();
    let mut label = damage.kind.label();
    if damage.kind == FxDamageKind::Other && damage.requested_raw == 0 && mitigated_raw == 0 {
        // Keep explicit neutral marker if a caller sends a degenerate Other.
        color = palette.damage_other;
        glyph = "?";
        label = "Other";
    }
    let hash = fx_visual_hash(b"vitagene-fx-damage", palette.palette_version, event_id);
    let target_radius = target.radius_px.max(0.5);
    let applied_severity = severity_from_raw(damage.applied_raw);
    let mitigated_severity = severity_from_raw(mitigated_raw);

    let mitigated_arc = if mitigated_raw > 0 {
        let fraction = if damage.requested_raw > 0 {
            Some((mitigated_raw as f64 / damage.requested_raw as f64).clamp(0.0, 1.0) as f32)
        } else {
            None
        };
        let sweep = match fraction {
            Some(fraction) => (fraction * TAU * 0.75).max(0.35),
            None => severity_arc_sweep(mitigated_severity).max(0.35),
        };
        let mit_ms = u64::from(style.damage_mitigated_ms).max(1);
        let mit_t = if reduced {
            1.0
        } else {
            progress_fraction(elapsed, mit_ms)
        };
        Some(FxArc {
            center: target.screen,
            radius_px: target_radius + 3.0,
            start_angle_rad: hash_angle(hash, 6),
            sweep_rad: sweep,
            width_px: severity_stroke(mitigated_severity).max(1.5),
            progress: if reduced {
                1.0
            } else {
                FxEasing::EaseOut.apply(mit_t)
            },
            alpha: if reduced {
                1.0
            } else {
                (1.0 - mit_t).clamp(0.0, 1.0)
            },
            dashed: false,
            color: palette.mitigated,
        })
    } else {
        None
    };

    let applied_arc = if damage.applied_raw > 0 {
        let app_ms = u64::from(style.damage_applied_ms).max(1);
        let fade_ms = u64::from(style.damage_fade_ms).max(app_ms);
        let app_t = if reduced {
            1.0
        } else {
            progress_fraction(elapsed, app_ms)
        };
        let app_alpha = if reduced || elapsed <= app_ms {
            1.0
        } else {
            (1.0 - (elapsed - app_ms) as f64 / fade_ms.saturating_sub(app_ms).max(1) as f64)
                .clamp(0.0, 1.0) as f32
        };
        Some(FxArc {
            center: target.screen,
            radius_px: target_radius * 0.78,
            start_angle_rad: hash_angle(hash, 14) + 0.7,
            sweep_rad: severity_arc_sweep(applied_severity).max(0.45),
            width_px: severity_stroke(applied_severity).max(1.5),
            progress: if reduced {
                1.0
            } else {
                FxEasing::EaseOut.apply(app_t)
            },
            alpha: app_alpha,
            dashed: damage.kind == FxDamageKind::Toxin,
            color,
        })
    } else {
        None
    };
    let applied_alpha = applied_arc.as_ref().map_or(0.0, |arc| arc.alpha);
    let near = tier == FxLodTier::Near;

    let mut rays = Vec::new();
    if damage.kind == FxDamageKind::Photo && damage.applied_raw > 0 && near {
        let base_angle = hash_angle(hash, 20);
        for index in 0..6 {
            let angle = base_angle + index as f32 * TAU / 6.0;
            let (sin, cos) = angle.sin_cos();
            rays.push(FxSegment {
                a: Vec2::new(
                    target.screen.x + cos * (target_radius + 1.5),
                    target.screen.y + sin * (target_radius + 1.5),
                ),
                b: Vec2::new(
                    target.screen.x + cos * (target_radius + 7.0),
                    target.screen.y + sin * (target_radius + 7.0),
                ),
                width_px: 1.5,
                alpha: applied_alpha,
                color,
            });
        }
    }

    let mut droplets = Vec::new();
    if damage.kind == FxDamageKind::Toxin && damage.applied_raw > 0 && near {
        let count = 2 + (hash % 2) as usize;
        let base_angle = hash_angle(hash, 24);
        for index in 0..count {
            let angle = base_angle + index as f32 * TAU / count as f32;
            let (sin, cos) = angle.sin_cos();
            droplets.push(FxSegment {
                a: Vec2::new(
                    target.screen.x + cos * (target_radius + 7.0),
                    target.screen.y + sin * (target_radius + 7.0),
                ),
                b: Vec2::new(
                    target.screen.x + cos * (target_radius + 2.0),
                    target.screen.y + sin * (target_radius + 2.0),
                ),
                width_px: 1.5,
                alpha: applied_alpha,
                color,
            });
        }
    }

    let wave =
        if damage.kind == FxDamageKind::Thermal && damage.applied_raw > 0 && tier != FxLodTier::Far
        {
            let app_ms = u64::from(style.damage_applied_ms).max(1);
            Some(FxArc {
                center: target.screen,
                radius_px: target_radius * 0.92,
                start_angle_rad: hash_angle(hash, 28) + 2.1,
                sweep_rad: 1.2,
                width_px: 1.8,
                progress: if reduced {
                    1.0
                } else {
                    FxEasing::EaseOut.apply(progress_fraction(elapsed, app_ms))
                },
                alpha: applied_alpha,
                dashed: false,
                color,
            })
        } else {
            None
        };

    let cross = if damage.applied_raw > 0
        && matches!(damage.kind, FxDamageKind::Contact | FxDamageKind::Other)
        && tier != FxLodTier::Far
    {
        Some(FxCross {
            center: target.screen,
            size_px: (target_radius * 0.55).max(4.0),
            rotation_rad: hash_angle(hash, 10) * 0.25,
            width_px: severity_stroke(applied_severity).max(1.5),
            alpha: applied_alpha,
            color,
        })
    } else {
        None
    };

    let severity = applied_severity.max(mitigated_severity);
    let short_description = format!(
        "{} damage to cell {}: applied {}, mitigated {}",
        label, damage.target_cell, damage.applied_raw, mitigated_raw
    );
    let aria_text = format!(
        "{} damage to cell {}: requested raw {}, mitigated raw {} (envelope {}, pigment {}, reinforcement {}), applied raw {}, severity {}",
        label,
        damage.target_cell,
        damage.requested_raw,
        mitigated_raw,
        damage.envelope_mitigated_raw,
        damage.pigment_mitigated_raw,
        damage.reinforcement_mitigated_raw,
        damage.applied_raw,
        severity.label()
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph,
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxDamageDescriptor {
        damage_kind: damage.kind,
        shape: FxDamageShape::from_kind(damage.kind),
        target,
        requested_raw: damage.requested_raw,
        applied_raw: damage.applied_raw,
        envelope_mitigated_raw: damage.envelope_mitigated_raw,
        pigment_mitigated_raw: damage.pigment_mitigated_raw,
        reinforcement_mitigated_raw: damage.reinforcement_mitigated_raw,
        mitigated_raw,
        applied_severity,
        mitigated_severity,
        mitigated_arc,
        applied_arc,
        rays,
        droplets,
        wave,
        cross,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::Damage(damage.kind),
        FxDescriptor::Damage(descriptor),
    ))
}

fn build_death<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    death: &FxDeathEvent,
    ctx: &BuildCtx<'_, S>,
    marker_only: bool,
) -> Result<FxInstance, BuildSkip> {
    if !death.pose_available
        || !death.x.is_finite()
        || !death.y.is_finite()
        || !death.radius.is_finite()
        || death.radius <= 0.0
    {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::MissingDeathPose,
        ));
    }
    let world = Vec2::new(death.x, death.y);
    let screen = ctx
        .scene
        .world_to_screen(world)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ))?;
    let zoom = ctx.scene.zoom();
    if !screen.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ));
    }
    let radius_px = (death.radius * zoom).clamp(0.5, FX_RADIUS_CLAMP);
    if !radius_px.is_finite() {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ));
    }
    let group = death.cause.group();
    let tier = ctx.options.lod_override.unwrap_or(FxLodTier::Near);
    let (bounds_center, bounds_half) = point_bounds(screen, radius_px);
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(death_duration_ms(group, style));
    let easing = group.easing();
    let selected = match ctx.options.selected_cell {
        Some(selected) => selected == death.cell_id,
        None => death.selected,
    };
    let persistent = selected && ctx.config.keep_selected_death_marker;
    let persistent_static =
        persistent && (marker_only || reduced || ctx.paused || elapsed >= duration);
    let static_mode = reduced || persistent_static;
    let raw_progress = if static_mode {
        1.0
    } else {
        progress_fraction(elapsed, duration)
    };
    let eased = if reduced || persistent_static {
        1.0
    } else {
        easing.apply(raw_progress)
    };
    let common_alpha = if reduced || persistent_static {
        1.0
    } else {
        (1.0 - raw_progress).clamp(0.0, 1.0)
    };
    let ghost_color = death.color.unwrap_or(palette.death_ghost);
    let hash = fx_visual_hash(b"vitagene-fx-death", palette.palette_version, event_id);
    let target_radius = radius_px;

    let (ghost_radius, ring_radius, mut ring_dashed, shards, cross, evaporation) = match group {
        FxDeathGroup::Rupture => {
            let ring_progress = if static_mode {
                1.0
            } else {
                FxEasing::EaseOut.apply(raw_progress)
            };
            let ring_r = target_radius + ring_progress * (target_radius * 0.8 + 10.0);
            let shard_alpha = if reduced && !persistent_static {
                1.0
            } else {
                common_alpha
            };
            let shards = if persistent_static {
                Vec::new()
            } else {
                build_rupture_shards(RuptureShardSpec {
                    event_id,
                    palette_version: palette.palette_version,
                    color: ghost_color,
                    center: screen,
                    radius_px: target_radius,
                    progress: if reduced { 0.45 } else { eased },
                    alpha: shard_alpha,
                    tier,
                    reduced_motion: reduced,
                })
            };
            (
                target_radius,
                ring_r,
                persistent_static,
                shards,
                None,
                Vec::new(),
            )
        }
        FxDeathGroup::DamageLimitToxin => {
            let shrink = if static_mode {
                0.65
            } else {
                1.0 - 0.35 * FxEasing::EaseIn.apply(raw_progress)
            };
            let ghost_r = target_radius * shrink;
            let cross_alpha = if reduced || persistent_static {
                1.0
            } else {
                common_alpha
            };
            let cross = Some(FxCross {
                center: screen,
                size_px: (ghost_r * 0.5).max(4.0),
                rotation_rad: hash_angle(hash, 12) * 0.2,
                width_px: 2.0,
                alpha: cross_alpha,
                color: palette.death,
            });
            let mut evaporation = Vec::new();
            if death.cause == FxDeathCause::ToxinDamage && tier == FxLodTier::Near {
                let count = 2 + (hash % 2) as usize;
                let base = hash_angle(hash, 16);
                for index in 0..count {
                    let angle = base + index as f32 * TAU / count as f32;
                    let (sin, cos) = angle.sin_cos();
                    evaporation.push(FxSegment {
                        a: Vec2::new(
                            screen.x + cos * (target_radius + 2.0),
                            screen.y + sin * (target_radius + 2.0),
                        ),
                        b: Vec2::new(
                            screen.x + cos * (target_radius + 8.0),
                            screen.y + sin * (target_radius + 8.0),
                        ),
                        width_px: 1.5,
                        alpha: if reduced || persistent_static {
                            1.0
                        } else {
                            common_alpha
                        },
                        color: palette.damage_toxin,
                    });
                }
            }
            (
                ghost_r,
                ghost_r,
                persistent_static,
                Vec::new(),
                cross,
                evaporation,
            )
        }
        FxDeathGroup::StarvationBiomass => {
            let shrink = if static_mode {
                0.55
            } else {
                1.0 - 0.45 * FxEasing::EaseInOut.apply(raw_progress)
            };
            let ghost_r = target_radius * shrink;
            (ghost_r, ghost_r, false, Vec::new(), None, Vec::new())
        }
        FxDeathGroup::EnvironmentalUserCommand => {
            let ring_r = if static_mode {
                target_radius + 2.0
            } else {
                target_radius + 4.0 * FxEasing::EaseOut.apply(raw_progress)
            };
            let cross = Some(FxCross {
                center: screen,
                size_px: (target_radius * 0.5).max(4.0),
                rotation_rad: hash_angle(hash, 18) * 0.2,
                width_px: 2.0,
                alpha: if reduced || persistent_static {
                    1.0
                } else {
                    common_alpha
                },
                color: palette.death,
            });
            (target_radius, ring_r, true, Vec::new(), cross, Vec::new())
        }
    };

    let marker_label = if persistent_static {
        ring_dashed = true;
        Some("DEAD / NOT IN CURRENT FRAME")
    } else {
        None
    };
    let final_radius = if persistent_static {
        target_radius
    } else {
        ghost_radius
    };
    let ring_radius = if persistent_static {
        target_radius + 3.0
    } else {
        ring_radius
    };
    let cross = if persistent_static {
        Some(FxCross {
            center: screen,
            size_px: (target_radius * 0.5).max(4.0),
            rotation_rad: PI * 0.25,
            width_px: 2.0,
            alpha: 1.0,
            color: palette.death,
        })
    } else if tier == FxLodTier::Far {
        None
    } else {
        cross
    };
    let ring_alpha = if reduced || persistent_static {
        1.0
    } else {
        (1.0 - raw_progress).clamp(0.0, 1.0)
    };
    let ring = FxRing {
        center: screen,
        radius_px: ring_radius,
        stroke_px: (final_radius * 0.08).clamp(1.5, 4.0),
        progress: if static_mode { 1.0 } else { raw_progress },
        alpha: ring_alpha,
        dashed: ring_dashed || matches!(group, FxDeathGroup::EnvironmentalUserCommand),
        color: palette.death,
    };
    let ghost_alpha = if reduced || persistent_static {
        1.0
    } else {
        common_alpha
    };
    let ghost = FxGhostPose {
        center_world: world,
        center_screen: screen,
        radius_px: final_radius,
        color: ghost_color,
        genome: death.genome,
        alpha: ghost_alpha,
    };
    let mut glyphs = Vec::new();
    if tier != FxLodTier::Far || persistent_static {
        glyphs.push(FxGlyph {
            position: screen,
            glyph: death.cause.glyph(),
            size_px: (final_radius * 0.65).clamp(10.0, 22.0),
            alpha: ring_alpha,
            color: palette.death,
        });
    }
    let progress = if static_mode { 1.0 } else { raw_progress };
    let severity = FxSeverityBucket::None;
    let short_description = if persistent_static {
        format!(
            "DEAD / NOT IN CURRENT FRAME: cell {} ({})",
            death.cell_id,
            death.cause.label()
        )
    } else {
        format!(
            "{} death: cell {} ({})",
            death.cause.label(),
            death.cell_id,
            group.label()
        )
    };
    let aria_text = if persistent_static {
        format!(
            "DEAD / NOT IN CURRENT FRAME: cell {} died from {} ({}), persistent ghost marker at last pose",
            death.cell_id,
            death.cause.label(),
            group.label()
        )
    } else {
        format!(
            "cell {} died from {} ({}), ghost pose at world {}, {}, radius {}, group {}, progress {:.2}",
            death.cell_id,
            death.cause.label(),
            group.label(),
            death.x,
            death.y,
            death.radius,
            group.label(),
            progress
        )
    };
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha: common_alpha,
        severity,
        lod: tier,
        glyph: death.cause.glyph(),
        label: death.cause.label(),
        color: palette.death,
        short_description,
        aria_text,
    };
    let descriptor = FxDeathDescriptor {
        cause: death.cause,
        group,
        ghost,
        ring,
        shards,
        cross,
        evaporation_strokes: evaporation,
        glyphs,
        persistent_marker: persistent_static,
        marker_label,
        genome: death.genome,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::Death(death.cause),
        FxDescriptor::Death(descriptor),
    ))
}

fn transfer_label(substance: FxSubstance) -> &'static str {
    match substance {
        FxSubstance::N => "TRANSFER N",
        FxSubstance::F => "TRANSFER F",
        FxSubstance::B => "TRANSFER B",
        FxSubstance::M => "TRANSFER M",
        FxSubstance::D => "TRANSFER D",
        FxSubstance::X => "TRANSFER X",
        FxSubstance::Energy => "TRANSFER E",
    }
}

/// The displayed bond determines the tie at half a period. Reverse traffic
/// must retrace that same bond, not take the other equally short route.
struct WrappedPath {
    size: FxWorldSize,
    a: Vec2,
    b: Vec2,
    delta: Vec2,
    reverse: bool,
}

impl WrappedPath {
    fn crossing(
        size: Option<FxWorldSize>,
        source: &FxAnchor,
        target: &FxAnchor,
        reverse: bool,
    ) -> Option<Self> {
        let size = size.filter(|size| size.is_valid())?;
        let (a, b) = if reverse {
            (target.world, source.world)
        } else {
            (source.world, target.world)
        };
        let delta = topology::shortest(a, b, size);
        (delta != Vec2::new(b.x - a.x, b.y - a.y)).then_some(Self {
            size,
            a,
            b,
            delta,
            reverse,
        })
    }

    fn position(&self, scene: &(impl FxSceneSource + ?Sized), progress: f32) -> Option<Vec2> {
        let t = if self.reverse {
            1.0 - progress
        } else {
            progress
        };
        let p = Vec2::new(self.a.x + t * self.delta.x, self.a.y + t * self.delta.y);
        scene.world_to_screen(topology::wrap(p, self.size))
    }

    fn direction(&self, scene: &(impl FxSceneSource + ?Sized)) -> Option<Vec2> {
        let from = scene.world_to_screen(self.a)?;
        let to =
            scene.world_to_screen(Vec2::new(self.a.x + self.delta.x, self.a.y + self.delta.y))?;
        let sign = if self.reverse { -1.0 } else { 1.0 };
        normalize_vec2(Vec2::new((to.x - from.x) * sign, (to.y - from.y) * sign))
    }
}

fn build_transfer<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    transfer: &FxTransferEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let substance = transfer.substance_kind().ok_or(BuildSkip::Unavailable(
        FxUnavailableReason::UnknownSubstance(transfer.substance),
    ))?;
    if transfer.amount_raw == 0 {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::ZeroTransferAmount,
        ));
    }
    let endpoint = |id| {
        if transfer.bond_id.is_some() {
            ctx.scene.bond_endpoint(id)
        } else {
            ctx.scene.cell(id)
        }
    };
    let source_raw = endpoint(transfer.source_cell).ok_or(BuildSkip::Unavailable(
        FxUnavailableReason::MissingSourceCell,
    ))?;
    let target_raw = endpoint(transfer.target_cell).ok_or(BuildSkip::Unavailable(
        FxUnavailableReason::MissingTargetCell,
    ))?;
    let source = anchor_from_cell(source_raw)?;
    let target = anchor_from_cell(target_raw)?;
    let bond = match transfer.bond_id {
        Some(bond_id) => {
            let bond = ctx
                .scene
                .bond(bond_id)
                .ok_or(BuildSkip::Unavailable(FxUnavailableReason::MissingBond))?;
            let matches_pair = (bond.a_cell == transfer.source_cell
                && bond.b_cell == transfer.target_cell)
                || (bond.b_cell == transfer.source_cell && bond.a_cell == transfer.target_cell);
            if !matches_pair {
                return Err(BuildSkip::Unavailable(FxUnavailableReason::MissingBond));
            }
            Some(bond)
        }
        None => None,
    };
    let tier = resolve_tier(ctx, source.tier.max(target.tier));
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let reverse = bond.is_some_and(|bond| bond.b_cell == source.cell_id);
    let path = WrappedPath::crossing(ctx.world_size, &source, &target, reverse);
    let color = ctx.config.palette.transfer_color(substance);
    let line = |a, b| FxSegment {
        a,
        b,
        width_px: 1.0,
        alpha: 0.25,
        color,
    };
    let mut continuation = Vec::new();
    let invalid = || BuildSkip::Unavailable(FxUnavailableReason::InvalidGeometry);
    let padding = source.radius_px.max(target.radius_px);
    let visible = |a, b| {
        let (center, half) = segment_bounds(a, b, padding);
        intersects_viewport(ctx.viewport, center, half)
    };
    let (baseline, direction) = if let Some(path) = &path {
        // A ViewFrame may hold several pieces with the same bond ID. Use the
        // frame's own splitter rather than animating a single lookup result.
        let mut valid = true;
        topology::bond_segments(path.a, path.b, path.size, |a, b| {
            if let (Some(a), Some(b)) = (ctx.scene.world_to_screen(a), ctx.scene.world_to_screen(b))
            {
                if visible(a, b) {
                    continuation.push(if reverse { line(b, a) } else { line(a, b) });
                }
            } else {
                valid = false;
            }
        });
        if !valid {
            return Err(invalid());
        }
        if reverse {
            continuation.reverse();
        }
        if continuation.is_empty() {
            return Err(BuildSkip::Offscreen);
        }
        (
            continuation.remove(0),
            path.direction(ctx.scene).ok_or_else(invalid)?,
        )
    } else {
        let segment = match bond {
            Some(bond) if reverse => line(bond.b, bond.a),
            Some(bond) => line(bond.a, bond.b),
            None => line(source.screen, target.screen),
        };
        if !visible(segment.a, segment.b) {
            return Err(BuildSkip::Offscreen);
        }
        let delta = Vec2::new(segment.b.x - segment.a.x, segment.b.y - segment.a.y);
        (segment, normalize_vec2(delta).ok_or_else(invalid)?)
    };
    let line_start = baseline.a;
    let line_end = baseline.b;
    let style = &ctx.config.style;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let packet_ms = u64::from(style.transfer_packet_ms).max(1);
    let arrival_ms = u64::from(style.transfer_arrival_ms).max(1);
    let duration = packet_ms.saturating_add(arrival_ms);
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let alpha = if reduced {
        1.0
    } else {
        fade_tail_alpha(elapsed, packet_ms, duration)
    };
    let intensity = transfer_intensity(transfer.amount_raw).clamp(1, FX_TRANSFER_MAX_INTENSITY);
    let packet_count = if tier == FxLodTier::Mid {
        1usize
    } else {
        usize::from(intensity)
    };
    let mut specs = Vec::with_capacity(packet_count);
    for _ in 0..packet_count {
        specs.push(PacketSpec {
            substance,
            amount_raw: transfer.amount_raw,
            intensity,
        });
    }
    let mut packets = Vec::new();
    if reduced || elapsed < packet_ms {
        let t_frac = progress_fraction(elapsed, packet_ms);
        let (start, end) = if path.is_some() {
            (source.screen, target.screen)
        } else {
            (line_start, line_end)
        };
        packets = build_packets(start, end, &specs, t_frac, false, ctx, path.as_ref())?;
    }
    let chevrons = packets.iter().map(|packet| packet.position).collect();
    let arrival_ring = if reduced {
        Some(FxRing {
            center: target.screen,
            radius_px: target.radius_px.max(0.5) + 5.0,
            stroke_px: 1.8,
            progress: 1.0,
            alpha: 1.0,
            dashed: false,
            color,
        })
    } else if elapsed >= packet_ms {
        let arrival_t = progress_fraction(elapsed - packet_ms, arrival_ms);
        Some(FxRing {
            center: target.screen,
            radius_px: target.radius_px.max(0.5)
                + 2.0
                + FxEasing::EaseOut.apply(arrival_t) * (target.radius_px.max(0.5) * 0.4 + 6.0),
            stroke_px: 1.8,
            progress: FxEasing::EaseOut.apply(arrival_t),
            alpha: (1.0 - arrival_t).clamp(0.0, 1.0),
            dashed: false,
            color,
        })
    } else {
        None
    };
    let severity = severity_from_raw(amount_u64_to_i64(transfer.amount_raw));
    let label = transfer_label(substance);
    let short_description = format!(
        "TRANSFER {} cell {} -> {}: amount_raw {} (raw units, intensity {})",
        substance.label(),
        transfer.source_cell,
        transfer.target_cell,
        transfer.amount_raw,
        intensity
    );
    let aria_text = format!(
        "TRANSFER substance {} ({}, shape {}) from cell {} to cell {} along {}, amount raw {} (raw units), intensity step {}/{}",
        substance.glyph(),
        substance.label(),
        substance.shape().label(),
        transfer.source_cell,
        transfer.target_cell,
        match transfer.bond_id {
            Some(bond_id) => format!("bond {bond_id}"),
            None => "visible cell pair (bond_id unavailable)".to_string(),
        },
        transfer.amount_raw,
        intensity,
        FX_TRANSFER_MAX_INTENSITY
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph: substance.glyph(),
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxTransferDescriptor {
        substance,
        shape: substance.shape(),
        glyph: substance.glyph(),
        source,
        target,
        bond_id: transfer.bond_id,
        line_start,
        line_end,
        direction,
        amount_raw: transfer.amount_raw,
        intensity,
        packets,
        chevrons,
        baseline,
        continuation,
        arrival_ring,
        color,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::Transfer(substance),
        FxDescriptor::Transfer(descriptor),
    ))
}

struct ImpulseGeometry {
    position: Vec2,
    direction: Vec2,
    crosses_seam: bool,
}

fn impulse_geometry<S: FxSceneSource + ?Sized>(
    ctx: &BuildCtx<'_, S>,
    source: &FxAnchor,
    target: &FxAnchor,
    bond: Option<FxBondAnchor>,
    progress: f32,
) -> Option<ImpulseGeometry> {
    let reverse = bond.is_some_and(|bond| bond.b_cell == source.cell_id);
    if let Some(path) = WrappedPath::crossing(ctx.world_size, source, target, reverse) {
        return Some(ImpulseGeometry {
            position: path.position(ctx.scene, progress)?,
            direction: path.direction(ctx.scene)?,
            crosses_seam: true,
        });
    }
    Some(ImpulseGeometry {
        position: lerp_vec2(source.screen, target.screen, progress),
        direction: normalize_vec2(Vec2::new(
            target.screen.x - source.screen.x,
            target.screen.y - source.screen.y,
        ))?,
        crosses_seam: false,
    })
}

fn build_impulse<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    impulse: &FxTransmissionImpulseEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let target_raw = ctx
        .scene
        .bond_endpoint(impulse.target_cell)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::MissingTargetCell,
        ))?;
    let target = anchor_from_cell(target_raw)?;
    let polarity = FxSignalPolarity::from_amplitude(impulse.amplitude_raw);
    let color = match polarity {
        FxSignalPolarity::Excite => ctx.config.palette.signal_excite,
        FxSignalPolarity::Inhibit => ctx.config.palette.signal_inhibit,
        FxSignalPolarity::Neutral => ctx.config.palette.death,
    };
    let reduced = ctx.reduced_motion;
    let arrival_only = active.late_delivery
        || ctx.tick >= impulse.due_tick
        || impulse.due_tick <= active.event_id.tick;
    let source_anchor = ctx
        .scene
        .bond_endpoint(impulse.source_cell)
        .and_then(|raw| anchor_from_cell(raw).ok());
    let tier = resolve_tier(
        ctx,
        target
            .tier
            .max(source_anchor.map_or(FxLodTier::Far, |source| source.tier)),
    );
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    if arrival_only {
        let (bounds_center, bounds_half) = point_bounds(target.screen, target.radius_px);
        if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
            return Err(BuildSkip::Offscreen);
        }
        let arrival_alpha = if reduced {
            1.0
        } else if let Some(arrival_ms) = active.arrival_ms {
            let arrival_elapsed = ctx.now_ms.saturating_sub(arrival_ms);
            (1.0 - progress_fraction(
                arrival_elapsed,
                u64::from(ctx.config.style.impulse_arrival_ms).max(1),
            ))
            .clamp(0.0, 1.0)
        } else {
            1.0
        };
        let direction = source_anchor
            .and_then(|source| {
                impulse_geometry(ctx, &source, &target, ctx.scene.bond(impulse.bond_id), 1.0)
            })
            .map(|geometry| geometry.direction);
        let descriptor = FxImpulseDescriptor {
            source: source_anchor,
            target,
            bond_id: impulse.bond_id,
            source_tick: active.event_id.tick,
            due_tick: impulse.due_tick,
            amplitude_raw: impulse.amplitude_raw,
            polarity,
            glyph: polarity.glyph(),
            filled: polarity.filled(),
            progress: 1.0,
            position: target.screen,
            direction,
            radius_px: 4.0,
            arrival_only: true,
            frozen: ctx.paused,
            color,
        };
        let label = "Impulse";
        let short_description = format!(
            "Transmission impulse cell {} -> {} arrived: amplitude {} ({})",
            impulse.source_cell,
            impulse.target_cell,
            impulse.amplitude_raw,
            polarity.label()
        );
        let aria_text = format!(
            "{} transmission impulse from cell {} to cell {} on bond {}, due tick {}, amplitude raw {}, arrived at target",
            polarity.label(),
            impulse.source_cell,
            impulse.target_cell,
            impulse.bond_id,
            impulse.due_tick,
            impulse.amplitude_raw
        );
        let common = CommonFx {
            progress: 1.0,
            eased_progress: 1.0,
            easing: FxEasing::Linear,
            alpha: arrival_alpha,
            severity: severity_from_raw(impulse.amplitude_raw.abs()),
            lod: tier,
            glyph: polarity.glyph(),
            label,
            color,
            short_description,
            aria_text,
        };
        return Ok(common.into_instance(
            active.event_id,
            ctx,
            FxEffectKind::TransmissionImpulse,
            FxDescriptor::TransmissionImpulse(descriptor),
        ));
    }

    let bond = ctx
        .scene
        .bond(impulse.bond_id)
        .filter(|bond| {
            (bond.a_cell == impulse.source_cell && bond.b_cell == impulse.target_cell)
                || (bond.b_cell == impulse.source_cell && bond.a_cell == impulse.target_cell)
        })
        .ok_or(BuildSkip::Unavailable(FxUnavailableReason::MissingBond))?;
    let source = source_anchor.ok_or(BuildSkip::Unavailable(
        FxUnavailableReason::MissingSourceCell,
    ))?;
    let tier = resolve_tier(ctx, source.tier.max(target.tier).max(bond.tier));
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let tick_progress = if impulse.due_tick > active.event_id.tick {
        ((ctx.tick.saturating_sub(active.event_id.tick)) as f64
            / (impulse.due_tick - active.event_id.tick) as f64)
            .clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let progress = if reduced { 0.0 } else { tick_progress };
    let geometry = impulse_geometry(ctx, &source, &target, Some(bond), progress)
        .ok_or(BuildSkip::Unavailable(FxUnavailableReason::InvalidGeometry))?;
    let radius_px = 4.0;
    let (bounds_center, bounds_half) = if geometry.crosses_seam {
        point_bounds(geometry.position, radius_px)
    } else {
        segment_bounds(
            source.screen,
            target.screen,
            source.radius_px.max(target.radius_px),
        )
    };
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let descriptor = FxImpulseDescriptor {
        source: Some(source),
        target,
        bond_id: impulse.bond_id,
        source_tick: active.event_id.tick,
        due_tick: impulse.due_tick,
        amplitude_raw: impulse.amplitude_raw,
        polarity,
        glyph: polarity.glyph(),
        filled: polarity.filled(),
        progress,
        position: geometry.position,
        direction: Some(geometry.direction),
        radius_px,
        arrival_only: false,
        frozen: ctx.paused,
        color,
    };
    let label = "Impulse";
    let short_description = format!(
        "Transmission impulse cell {} -> {}: tick {}/{} ({}), amplitude {} (raw units)",
        impulse.source_cell,
        impulse.target_cell,
        ctx.tick,
        impulse.due_tick,
        polarity.label(),
        impulse.amplitude_raw
    );
    let aria_text = format!(
        "{} transmission impulse from cell {} to cell {} on bond {}, emitted at tick {}, due tick {}, amplitude raw {}, progress {:.2}{}",
        polarity.label(),
        impulse.source_cell,
        impulse.target_cell,
        impulse.bond_id,
        active.event_id.tick,
        impulse.due_tick,
        impulse.amplitude_raw,
        progress,
        if ctx.paused { ", frozen" } else { "" }
    );
    let common = CommonFx {
        progress,
        eased_progress: progress,
        easing: FxEasing::Linear,
        alpha: 1.0,
        severity: severity_from_raw(impulse.amplitude_raw.abs()),
        lod: tier,
        glyph: polarity.glyph(),
        label,
        color,
        short_description,
        aria_text,
    };
    Ok(common.into_instance(
        active.event_id,
        ctx,
        FxEffectKind::TransmissionImpulse,
        FxDescriptor::TransmissionImpulse(descriptor),
    ))
}

fn build_fire<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    fire: &FxTransmissionFireEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let cell_raw = ctx.scene.cell(fire.cell_id).ok_or(BuildSkip::Unavailable(
        FxUnavailableReason::MissingTargetCell,
    ))?;
    let cell = anchor_from_cell(cell_raw)?;
    let tier = resolve_tier(ctx, cell.tier);
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let (bounds_center, bounds_half) = point_bounds(cell.screen, cell.radius_px);
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(style.transmission_fire_ms).max(1);
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let alpha = if reduced {
        1.0
    } else {
        (1.0 - progress).clamp(0.0, 1.0)
    };
    let polarity = if fire.potential_before_raw < 0 {
        FxSignalPolarity::Inhibit
    } else {
        FxSignalPolarity::Excite
    };
    let color = match polarity {
        FxSignalPolarity::Inhibit => palette.signal_inhibit,
        _ => palette.signal_excite,
    };
    let threshold_ratio = if fire.threshold_raw > 0 {
        Some((fire.potential_before_raw as f64 / fire.threshold_raw as f64).clamp(0.0, 4.0) as f32)
    } else {
        None
    };
    let radius = cell.radius_px.max(0.5) + eased * (cell.radius_px.max(0.5) * 0.6 + 8.0);
    let ring = FxRing {
        center: cell.screen,
        radius_px: radius,
        stroke_px: severity_stroke(severity_from_raw(fire.potential_before_raw.abs())).max(1.5),
        progress: eased,
        alpha,
        dashed: false,
        color,
    };
    let threshold_ring = threshold_ratio.map(|ratio| FxRing {
        center: cell.screen,
        radius_px: cell.radius_px.max(0.5) * (1.0 + 0.25 * ratio),
        stroke_px: 1.0,
        progress: eased,
        alpha: if reduced { 1.0 } else { alpha * 0.75 },
        dashed: true,
        color,
    });
    let severity = severity_from_raw(fire.potential_before_raw.abs());
    let glyph = polarity.glyph();
    let label = "TransmissionFire";
    let short_description = format!(
        "Transmission fire cell {} bond {}: potential {} / threshold {} -> {} (raw units, {})",
        fire.cell_id,
        fire.bond_id,
        fire.potential_before_raw,
        fire.threshold_raw,
        fire.potential_after_raw,
        polarity.label()
    );
    let aria_text = format!(
        "{} transmission threshold fire at cell {} on bond {}: potential before raw {}, threshold raw {}, potential after raw {}, sign {}",
        polarity.label(),
        fire.cell_id,
        fire.bond_id,
        fire.potential_before_raw,
        fire.threshold_raw,
        fire.potential_after_raw,
        glyph
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph,
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxFireDescriptor {
        cell,
        bond_id: fire.bond_id,
        potential_before_raw: fire.potential_before_raw,
        threshold_raw: fire.threshold_raw,
        potential_after_raw: fire.potential_after_raw,
        polarity,
        glyph,
        filled: polarity.filled(),
        threshold_ratio,
        ring,
        threshold_ring,
        color,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::TransmissionFire,
        FxDescriptor::TransmissionFire(descriptor),
    ))
}

fn build_plasticity<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    plasticity: &FxTransmissionPlasticityEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let bond = ctx
        .scene
        .bond(plasticity.bond_id)
        .ok_or(BuildSkip::Unavailable(FxUnavailableReason::MissingBond))?;
    if !bond.a.is_finite() || !bond.b.is_finite() {
        return Err(BuildSkip::Unavailable(
            FxUnavailableReason::NonFiniteGeometry,
        ));
    }
    let tier = resolve_tier(ctx, bond.tier);
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    // The marker belongs at the midpoint of the entire bond, even when
    // looking it up by ID returned one of several clipped pieces.
    let path = ctx.world_size.and_then(|size| {
        let a = anchor_from_cell(ctx.scene.bond_endpoint(bond.a_cell)?).ok()?;
        let b = anchor_from_cell(ctx.scene.bond_endpoint(bond.b_cell)?).ok()?;
        WrappedPath::crossing(Some(size), &a, &b, false)
    });
    let invalid = || BuildSkip::Unavailable(FxUnavailableReason::InvalidGeometry);
    let (midpoint, direction) = if let Some(path) = path {
        (
            path.position(ctx.scene, 0.5).ok_or_else(invalid)?,
            path.direction(ctx.scene).ok_or_else(invalid)?,
        )
    } else {
        let delta = Vec2::new(bond.b.x - bond.a.x, bond.b.y - bond.a.y);
        (bond.midpoint(), normalize_vec2(delta).ok_or_else(invalid)?)
    };
    let (bounds_center, bounds_half) = point_bounds(midpoint, 24.0);
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(style.plasticity_ms).max(1);
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let alpha = if reduced {
        1.0
    } else {
        fade_tail_alpha(elapsed, duration.saturating_mul(3) / 4, duration)
    };
    let glyph = if plasticity.strengthened {
        "↑"
    } else {
        "↓"
    };
    let color = if plasticity.strengthened {
        palette.plasticity_up
    } else {
        palette.plasticity_down
    };
    let delta_raw = plasticity
        .new_weight_raw
        .saturating_sub(plasticity.old_weight_raw);
    let severity = severity_from_raw(delta_raw.abs());
    let label = if plasticity.strengthened {
        "Plasticity ↑"
    } else {
        "Plasticity ↓"
    };
    let short_description = format!(
        "Transmission plasticity bond {}: weight {} -> {} ({}, raw units)",
        plasticity.bond_id,
        plasticity.old_weight_raw,
        plasticity.new_weight_raw,
        if plasticity.strengthened {
            "strengthened"
        } else {
            "weakened"
        }
    );
    let aria_text = format!(
        "Transmission plasticity at cell {} on bond {}: old weight raw {}, new weight raw {}, delta raw {}, {}, energy spent raw {}",
        plasticity.cell_id,
        plasticity.bond_id,
        plasticity.old_weight_raw,
        plasticity.new_weight_raw,
        delta_raw,
        if plasticity.strengthened {
            "strengthened up"
        } else {
            "weakened down"
        },
        plasticity.energy_spent_raw
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph,
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxPlasticityDescriptor {
        cell_id: plasticity.cell_id,
        bond_id: plasticity.bond_id,
        midpoint,
        direction,
        old_weight_raw: plasticity.old_weight_raw,
        new_weight_raw: plasticity.new_weight_raw,
        delta_raw,
        strengthened: plasticity.strengthened,
        energy_spent_raw: plasticity.energy_spent_raw,
        glyph,
        size_px: if tier == FxLodTier::Mid { 12.0 } else { 14.0 },
        alpha,
        color,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::TransmissionPlasticity,
        FxDescriptor::TransmissionPlasticity(descriptor),
    ))
}

fn build_signal<S: FxSceneSource + ?Sized>(
    active: &ActiveEffect,
    signal: &FxSignalEmitEvent,
    ctx: &BuildCtx<'_, S>,
) -> Result<FxInstance, BuildSkip> {
    let cell_raw = ctx
        .scene
        .cell(signal.cell_id)
        .ok_or(BuildSkip::Unavailable(
            FxUnavailableReason::MissingTargetCell,
        ))?;
    let cell = anchor_from_cell(cell_raw)?;
    let tier = resolve_tier(ctx, cell.tier);
    if tier == FxLodTier::Far {
        return Err(BuildSkip::SuppressedLod);
    }
    let (bounds_center, bounds_half) = point_bounds(cell.screen, cell.radius_px + 30.0);
    if !intersects_viewport(ctx.viewport, bounds_center, bounds_half) {
        return Err(BuildSkip::Offscreen);
    }
    let style = &ctx.config.style;
    let palette = &ctx.config.palette;
    let reduced = ctx.reduced_motion;
    let event_id = active.event_id;
    let elapsed = ctx.now_ms.saturating_sub(active.started_ms);
    let duration = u64::from(style.signal_emit_ms).max(1);
    let progress = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        progress_fraction(elapsed, duration)
    };
    let easing = FxEasing::EaseOut;
    let eased = if reduced {
        FX_REDUCED_MOTION_PROGRESS
    } else {
        easing.apply(progress)
    };
    let alpha = if reduced {
        1.0
    } else {
        (1.0 - progress).clamp(0.0, 1.0)
    };
    let color = palette.signal_emit;
    let ring_count = if tier == FxLodTier::Mid { 1 } else { 2 };
    let radius_base = cell.radius_px.max(0.5);
    let mut rings = Vec::with_capacity(ring_count);
    for index in 0..ring_count {
        let stagger = index as f32 * 0.22;
        let raw_t = if reduced {
            1.0
        } else if ring_count == 1 {
            progress
        } else {
            ((progress - stagger) / (1.0 - stagger).max(0.1)).clamp(0.0, 1.0)
        };
        let ring_progress = if reduced {
            1.0
        } else {
            FxEasing::EaseOut.apply(raw_t)
        };
        let ring_alpha = if reduced {
            1.0
        } else {
            (1.0 - raw_t).clamp(0.0, 1.0)
        };
        let radius = if reduced {
            radius_base + 4.0 + index as f32 * 8.0 + radius_base * 0.8 + 14.0
        } else {
            radius_base + 3.0 + ring_progress * (radius_base * 1.1 + 18.0)
        };
        rings.push(FxRing {
            center: cell.screen,
            radius_px: radius,
            stroke_px: 1.5,
            progress: ring_progress,
            alpha: ring_alpha,
            dashed: false,
            color,
        });
    }
    let severity = severity_from_raw(signal.strength_raw.abs());
    let glyph = "((•))";
    let label = "SignalEmit";
    let short_description = format!(
        "SignalEmit cell {} channel {}: strength_raw {} (raw units)",
        signal.cell_id, signal.channel, signal.strength_raw
    );
    let aria_text = format!(
        "Broadcast signal emitted at cell {} on channel {} with strength raw {}; field broadcast ring, not a bond flow",
        signal.cell_id, signal.channel, signal.strength_raw
    );
    let common = CommonFx {
        progress,
        eased_progress: eased,
        easing,
        alpha,
        severity,
        lod: tier,
        glyph,
        label,
        color,
        short_description,
        aria_text,
    };
    let descriptor = FxSignalDescriptor {
        emitter: cell,
        channel: signal.channel,
        strength_raw: signal.strength_raw,
        rings,
        glyph,
        color,
    };
    Ok(common.into_instance(
        event_id,
        ctx,
        FxEffectKind::SignalEmit,
        FxDescriptor::SignalEmit(descriptor),
    ))
}

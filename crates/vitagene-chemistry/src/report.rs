//! Conservation audit report types for chemistry updates.

use vitagene_signaling::MAX_SIGNAL_CHANNELS;
use vitagene_world::{FieldChannel, MATTER_CHANNEL_COUNT};

/// Maximum number of extra signal species audited beyond legacy `Signal`.
pub const MAX_EXTRA_SIGNAL_CHANNELS: usize = MAX_SIGNAL_CHANNELS - 1;

/// Per-channel conservation audit in raw Q16.16 units (sum of cell raw values).
///
/// The balance identity is `before_raw - after_raw - sink_raw == imbalance_raw`.
/// A balanced channel has `imbalance_raw == 0` and therefore
/// `before_raw - after_raw == sink_raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelAudit {
    /// Channel this audit belongs to.
    pub channel: FieldChannel,
    /// Total field mass before the update step.
    pub before_raw: i64,
    /// Total field mass after the update step.
    pub after_raw: i64,
    /// Mass removed from the field into the decay sink during the step.
    pub sink_raw: i64,
    /// `before_raw - after_raw - sink_raw`; zero for exact conservation.
    pub imbalance_raw: i64,
}

impl ChannelAudit {
    /// Returns `true` when the channel mass balance closes exactly.
    pub const fn is_balanced(&self) -> bool {
        self.imbalance_raw == 0
    }
}

/// Conservation audit for one extra chemical signal species (`>= 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SignalChannelAudit {
    /// Signal species index (`1..MAX_SIGNAL_CHANNELS`; zero for unused slots).
    pub signal_channel: u8,
    /// Total field value before the update step.
    pub before_raw: i64,
    /// Total field value after the update step.
    pub after_raw: i64,
    /// Value removed into this species' decay sink during the step.
    pub sink_raw: i64,
    /// `before_raw - after_raw - sink_raw`; zero for exact conservation.
    pub imbalance_raw: i64,
}

impl SignalChannelAudit {
    /// Returns `true` when the species mass balance closes exactly.
    pub const fn is_balanced(&self) -> bool {
        self.imbalance_raw == 0
    }
}

/// Typed report produced by one chemistry field update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepReport {
    /// Audits indexed by [`FieldChannel::index`].
    pub audits: [ChannelAudit; FieldChannel::COUNT],
    /// Audits for extra chemical signal species `1..signal_audit_count`.
    pub signal_audits: [SignalChannelAudit; MAX_EXTRA_SIGNAL_CHANNELS],
    /// Number of active extra signal species audits in `signal_audits`.
    pub signal_audit_count: u8,
    /// Whether any channel had a positive diffusion rate.
    pub diffusion_applied: bool,
    /// Whether advection was enabled (positive strength).
    pub advection_applied: bool,
    /// Whether any channel had a positive decay rate.
    pub decay_applied: bool,
}

impl StepReport {
    /// Returns the audit for one channel.
    pub fn audit(&self, channel: FieldChannel) -> &ChannelAudit {
        &self.audits[channel.index()]
    }

    /// Returns the active extra-signal audits (`species 1..`).
    pub fn signal_audits(&self) -> &[SignalChannelAudit] {
        &self.signal_audits[..self.signal_audit_count as usize]
    }

    /// Returns the audit for one extra signal species (`>= 1`), if active.
    pub fn signal_audit(&self, species: u8) -> Option<&SignalChannelAudit> {
        if species == 0 {
            return None;
        }
        self.signal_audits()
            .iter()
            .find(|audit| audit.signal_channel == species)
    }

    /// Returns `true` when every channel (base and active signal species)
    /// balances exactly.
    ///
    /// This covers all channels including non-matter fields; use
    /// [`StepReport::matter_is_conserved`] for the v1 matter audit.
    pub fn is_conserved(&self) -> bool {
        self.audits.iter().all(ChannelAudit::is_balanced)
            && self
                .signal_audits()
                .iter()
                .all(SignalChannelAudit::is_balanced)
    }

    /// Matter-channel audits in stable channel-index order
    /// ([`FieldChannel::MATTER_CHANNELS`]): `Nutrients` and `Toxins`.
    ///
    /// Non-matter channels (`Light`, `Temperature`, `Oxygen`, `CarbonDioxide`,
    /// `Signal`) are excluded from the v1 matter audit per ADR-0009 as amended
    /// by VIT-113. Use [`StepReport::audit`] when a non-matter channel is
    /// needed.
    pub fn matter_audits(&self) -> [ChannelAudit; MATTER_CHANNEL_COUNT] {
        FieldChannel::MATTER_CHANNELS.map(|channel| {
            debug_assert!(channel.is_matter());
            self.audits[channel.index()]
        })
    }

    /// Returns `true` when every matter channel balances exactly.
    ///
    /// Non-matter channel audits are ignored, so changes in `Light`,
    /// `Temperature`, `Oxygen`, `CarbonDioxide`, or `Signal` cannot report a
    /// false matter imbalance.
    pub fn matter_is_conserved(&self) -> bool {
        self.matter_audits().iter().all(ChannelAudit::is_balanced)
    }

    /// Maximum absolute imbalance across all channels in raw units.
    pub fn max_abs_imbalance_raw(&self) -> i64 {
        self.audits
            .iter()
            .map(|audit| audit.imbalance_raw.abs())
            .chain(
                self.signal_audits()
                    .iter()
                    .map(|audit| audit.imbalance_raw.abs()),
            )
            .max()
            .unwrap_or(0)
    }

    /// Maximum absolute imbalance across matter channels only, in raw units.
    pub fn max_abs_matter_imbalance_raw(&self) -> i64 {
        self.matter_audits()
            .iter()
            .map(|audit| audit.imbalance_raw.abs())
            .max()
            .unwrap_or(0)
    }
}

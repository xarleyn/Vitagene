//! Conservation audit report types for chemistry updates.

use vitagene_world::FieldChannel;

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

/// Typed report produced by one chemistry field update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepReport {
    /// Audits indexed by [`FieldChannel::index`].
    pub audits: [ChannelAudit; FieldChannel::COUNT],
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

    /// Returns `true` when every channel balances exactly.
    pub fn is_conserved(&self) -> bool {
        self.audits.iter().all(ChannelAudit::is_balanced)
    }

    /// Maximum absolute imbalance across all channels in raw units.
    pub fn max_abs_imbalance_raw(&self) -> i64 {
        self.audits
            .iter()
            .map(|audit| audit.imbalance_raw.abs())
            .max()
            .unwrap_or(0)
    }
}

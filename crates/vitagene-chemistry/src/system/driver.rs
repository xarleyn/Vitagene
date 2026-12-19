//! Stateful chemistry driver holding configuration and cumulative sinks.

use vitagene_world::{FieldChannel, World};

use crate::config::{ChemistryConfig, ChemistryError};
use crate::report::{MAX_EXTRA_SIGNAL_CHANNELS, StepReport};

use super::update::update_world;

/// Stateful chemistry driver that holds configuration and cumulative sinks.
///
/// [`Chemistry::step`] applies one update to a [`World`] and returns a
/// per-channel conservation report. [`update_fields`] is the equivalent
/// stateless entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chemistry {
    config: ChemistryConfig,
    cumulative_sinks_raw: [i64; FieldChannel::COUNT],
    /// Cumulative decay sinks for extra chemical signal species `1..`
    /// (index `species - 1`); species `0` is the legacy `Signal` sink above.
    extra_signal_sinks_raw: [i64; MAX_EXTRA_SIGNAL_CHANNELS],
}

impl Default for Chemistry {
    fn default() -> Self {
        Self::new(ChemistryConfig::default()).expect("default chemistry config is valid")
    }
}

impl Chemistry {
    /// Creates a chemistry driver from a validated configuration.
    pub fn new(config: ChemistryConfig) -> Result<Self, ChemistryError> {
        config.validate()?;
        Ok(Self {
            config,
            cumulative_sinks_raw: [0; FieldChannel::COUNT],
            extra_signal_sinks_raw: [0; MAX_EXTRA_SIGNAL_CHANNELS],
        })
    }

    /// Reconstructs a chemistry driver with exact cumulative sinks (used by
    /// checkpoint restore). Rejects negative sinks or over-long extra arrays.
    pub fn restore_sinks(
        config: ChemistryConfig,
        cumulative_sinks_raw: &[i64],
        extra_signal_sinks_raw: &[i64],
    ) -> Result<Self, ChemistryError> {
        config.validate()?;
        if cumulative_sinks_raw.len() != FieldChannel::COUNT {
            return Err(ChemistryError::InvalidSinkState(
                "base cumulative sink count must be 7",
            ));
        }
        if extra_signal_sinks_raw.len() > MAX_EXTRA_SIGNAL_CHANNELS {
            return Err(ChemistryError::InvalidSinkState(
                "extra signal sink count exceeds maximum",
            ));
        }
        if cumulative_sinks_raw.iter().any(|v| *v < 0)
            || extra_signal_sinks_raw.iter().any(|v| *v < 0)
        {
            return Err(ChemistryError::InvalidSinkState(
                "cumulative sinks must be non-negative",
            ));
        }
        let mut base = [0i64; FieldChannel::COUNT];
        base.copy_from_slice(cumulative_sinks_raw);
        let mut extra = [0i64; MAX_EXTRA_SIGNAL_CHANNELS];
        extra[..extra_signal_sinks_raw.len()].copy_from_slice(extra_signal_sinks_raw);
        Ok(Self {
            config,
            cumulative_sinks_raw: base,
            extra_signal_sinks_raw: extra,
        })
    }

    /// Current configuration.
    pub fn config(&self) -> &ChemistryConfig {
        &self.config
    }

    /// Replaces the configuration after validating it.
    pub fn set_config(&mut self, config: ChemistryConfig) -> Result<(), ChemistryError> {
        config.validate()?;
        self.config = config;
        Ok(())
    }

    /// Validates the configuration against `world`'s current flow field and
    /// signaling configuration, including the combined diffusion + advection
    /// CFL bound for base and extra signal channels.
    ///
    /// Callers should run this after setting or changing flow fields or the
    /// chemistry/signaling configuration. [`Chemistry::new`] and
    /// [`Chemistry::set_config`] only validate coefficient ranges because no
    /// world is available there.
    pub fn validate_for_world(&self, world: &World) -> Result<(), ChemistryError> {
        self.config
            .validate_with_flow_and_signaling(world.max_abs_flow_component(), world.signaling())
    }

    /// Cumulative decay sink per channel in raw Q16.16 units since the last reset.
    pub fn cumulative_sinks_raw(&self) -> &[i64; FieldChannel::COUNT] {
        &self.cumulative_sinks_raw
    }

    /// Cumulative decay sink for one channel in raw Q16.16 units.
    pub fn cumulative_sink_raw(&self, channel: FieldChannel) -> i64 {
        self.cumulative_sinks_raw[channel.index()]
    }

    /// Cumulative decay sink for one chemical signal species (`0` is legacy
    /// `Signal`, extra species `1..` are stored separately).
    pub fn cumulative_signal_sink_raw(&self, species: u8) -> i64 {
        if species == 0 {
            self.cumulative_sinks_raw[FieldChannel::Signal.index()]
        } else {
            self.extra_signal_sinks_raw
                .get(species as usize - 1)
                .copied()
                .unwrap_or(0)
        }
    }

    /// Cumulative decay sinks for extra signal species `1..` in order.
    pub fn extra_signal_sinks_raw(&self) -> &[i64; MAX_EXTRA_SIGNAL_CHANNELS] {
        &self.extra_signal_sinks_raw
    }

    /// Resets all cumulative sink counters to zero.
    pub fn reset_sinks(&mut self) {
        self.cumulative_sinks_raw = [0; FieldChannel::COUNT];
        self.extra_signal_sinks_raw = [0; MAX_EXTRA_SIGNAL_CHANNELS];
    }

    /// Applies one deterministic field update to the world.
    ///
    /// This validates coefficient ranges (already guaranteed by construction)
    /// but does not re-check the combined CFL bound against the world flow;
    /// use [`Chemistry::validate_for_world`] or [`Chemistry::step_checked`]
    /// when non-negativity under strong flow must be enforced.
    pub fn step(&mut self, world: &mut World) -> Result<StepReport, ChemistryError> {
        world.signaling().validate()?;
        let report = update_world(world, &self.config);
        for channel in FieldChannel::ALL {
            let index = channel.index();
            self.cumulative_sinks_raw[index] += report.audits[index].sink_raw;
        }
        for audit in report.signal_audits() {
            let index = audit.signal_channel as usize - 1;
            self.extra_signal_sinks_raw[index] += audit.sink_raw;
        }
        Ok(report)
    }

    /// Validates the combined CFL bound against `world`'s flow field and then
    /// applies one deterministic update.
    ///
    /// Returns an error without mutating `world` or cumulative sinks when
    /// validation fails.
    pub fn step_checked(&mut self, world: &mut World) -> Result<StepReport, ChemistryError> {
        self.validate_for_world(world)?;
        self.step(world)
    }
}

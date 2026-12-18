//! External input record types for deterministic replay.
//!
//! Only external nondeterministic inputs belong in the journal (commands,
//! environment edits, scenario changes, genome injection, etc.); cell actions
//! are never logged by default.

use std::fmt;

use vitagene_core::Tick;

/// Estimated raw footprint header per record when computing segment capacity.
///
/// Layout estimate: 8-byte sequence, 8-byte tick, 1-byte phase, 1-byte kind
/// tag, 2-byte `Other` tag, 4-byte payload length, 8 reserved bytes.
/// Payload bytes are added on top. This is an uncompressed capacity estimate;
/// protocol encoding may differ.
pub const RECORD_HEADER_BYTES: usize = 32;

/// Category of an external nondeterministic input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExternalInputKind {
    /// A user/CLI command applied to the world.
    Command,
    /// An edit to environment fields or parameters.
    EnvironmentEdit,
    /// A scenario or configuration change.
    ScenarioChange,
    /// Injected genome bytes.
    GenomeInject,
    /// Any other external input, carrying a caller-defined stable tag.
    Other(u16),
}

impl ExternalInputKind {
    /// Stable snake_case name for persistence and display.
    pub const fn as_str(self) -> &'static str {
        match self {
            ExternalInputKind::Command => "command",
            ExternalInputKind::EnvironmentEdit => "environment_edit",
            ExternalInputKind::ScenarioChange => "scenario_change",
            ExternalInputKind::GenomeInject => "genome_inject",
            ExternalInputKind::Other(_) => "other",
        }
    }

    /// Alias for [`ExternalInputKind::as_str`].
    pub const fn name(self) -> &'static str {
        self.as_str()
    }

    /// Stable numeric category code; `Other` variants are distinguished by
    /// [`ExternalInputKind::other_tag`].
    pub const fn code(self) -> u8 {
        match self {
            ExternalInputKind::Command => 0,
            ExternalInputKind::EnvironmentEdit => 1,
            ExternalInputKind::ScenarioChange => 2,
            ExternalInputKind::GenomeInject => 3,
            ExternalInputKind::Other(_) => 4,
        }
    }

    /// Returns the caller-defined tag for `Other` variants.
    pub const fn other_tag(self) -> Option<u16> {
        match self {
            ExternalInputKind::Other(tag) => Some(tag),
            _ => None,
        }
    }
}

impl fmt::Display for ExternalInputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExternalInputKind::Other(tag) => write!(f, "other({tag})"),
            _ => f.write_str(self.as_str()),
        }
    }
}

/// Simulation phase in which an external input was accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Phase(pub u8);

impl Phase {
    /// External inputs accepted at the start of a tick.
    pub const INTAKE: Phase = Phase(0);
    /// Inputs applied before subsystem updates.
    pub const PRE_TICK: Phase = Phase(1);
    /// Inputs applied during the tick update.
    pub const TICK: Phase = Phase(2);
    /// Inputs applied at the commit barrier.
    pub const COMMIT_BARRIER: Phase = Phase(3);

    /// Creates a phase from its raw code.
    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    /// Returns the raw numeric code.
    pub const fn code(self) -> u8 {
        self.0
    }
}

impl From<u8> for Phase {
    fn from(code: u8) -> Self {
        Self(code)
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "phase({})", self.0)
    }
}

/// One journaled external input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputRecord {
    /// Monotonically increasing stable sequence number (strictly increasing).
    pub seq: u64,
    /// Tick at which the input was accepted (non-decreasing across records).
    pub tick: Tick,
    /// Phase within the tick.
    pub phase: Phase,
    /// Category of the input.
    pub kind: ExternalInputKind,
    /// Opaque caller-encoded payload bytes.
    pub payload: Vec<u8>,
}

impl InputRecord {
    /// Creates a record.
    pub fn new(
        seq: u64,
        tick: Tick,
        phase: Phase,
        kind: ExternalInputKind,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            seq,
            tick,
            phase,
            kind,
            payload,
        }
    }

    /// Estimated raw capacity footprint in bytes (header + opaque payload).
    pub fn raw_size(&self) -> usize {
        RECORD_HEADER_BYTES.saturating_add(self.payload.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_codes_and_tags_are_stable() {
        assert_eq!(ExternalInputKind::Command.as_str(), "command");
        assert_eq!(ExternalInputKind::Command.name(), "command");
        assert_eq!(
            ExternalInputKind::EnvironmentEdit.to_string(),
            "environment_edit"
        );
        assert_eq!(ExternalInputKind::ScenarioChange.code(), 2);
        assert_eq!(ExternalInputKind::GenomeInject.code(), 3);
        assert_eq!(ExternalInputKind::Other(9).code(), 4);
        assert_eq!(ExternalInputKind::Other(9).other_tag(), Some(9));
        assert_eq!(ExternalInputKind::Other(9).to_string(), "other(9)");
        assert_eq!(ExternalInputKind::Command.other_tag(), None);
        assert!(ExternalInputKind::Command < ExternalInputKind::Other(0));
    }

    #[test]
    fn phase_and_record_helpers() {
        assert_eq!(Phase::default(), Phase::INTAKE);
        assert_eq!(Phase::COMMIT_BARRIER.code(), 3);
        assert_eq!(Phase::from(7).code(), 7);
        assert_eq!(Phase::new(2).to_string(), "phase(2)");
        let record = InputRecord::new(
            4,
            Tick(11),
            Phase::PRE_TICK,
            ExternalInputKind::Command,
            vec![1, 2, 3],
        );
        assert_eq!(record.seq, 4);
        assert_eq!(record.tick, Tick(11));
        assert_eq!(record.raw_size(), RECORD_HEADER_BYTES + 3);
    }
}

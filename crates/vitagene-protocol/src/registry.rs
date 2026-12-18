//! Permanent object-kind registry and schema-version registry for v1.
//!
//! IDs are reserved forever (see `docs/protocol/save-format-v1.md` §3).
//! Unknown kinds are rejected by the envelope parser; in manifests an unknown
//! *required* section kind is an error, while an unknown *optional* section
//! descriptor may be skipped by a loader.

use std::fmt;

use crate::error::ProtocolError;

/// Magic bytes of the `.vgo` object envelope.
pub const VGO_MAGIC: [u8; 4] = *b"VGO1";
/// Fixed size of the `.vgo` header in bytes.
pub const VGO_HEADER_LEN: usize = 64;
/// Envelope version supported by this build.
pub const VGO_ENVELOPE_VERSION_V1: u16 = 1;
/// Codec byte for Zstandard (one independent frame per object).
pub const VGO_CODEC_ZSTD: u8 = 1;
/// Only defined v1 flags value: no flags.
pub const VGO_FLAGS_V1: u8 = 0;
/// Schema version emitted for all v1 payloads.
pub const V1_SCHEMA_VERSION: u16 = 1;
/// Additive v2 snapshot section schema version (kind IDs stay `1..=14`;
/// `Manifest` remains v1 and `.vgo` envelopes remain `VGO1` v1).
pub const V2_SCHEMA_VERSION: u16 = 2;
/// Default maximum canonical payload size (64 MiB).
pub const DEFAULT_MAX_RAW_OBJECT_BYTES: u64 = 64 * 1024 * 1024;
/// Default maximum compressed payload size (64 MiB + 1 MiB framing slack).
pub const DEFAULT_MAX_COMPRESSED_OBJECT_BYTES: u64 = (64 * 1024 * 1024) + (1024 * 1024);
/// Default Zstd window-log cap (2^26 bytes = 64 MiB).
pub const DEFAULT_ZSTD_WINDOW_LOG_MAX: u32 = 26;

/// Object kind IDs 1..=14, reserved permanently.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKind {
    Manifest = 1,
    WorldConfig = 2,
    CellPage = 3,
    VmPage = 4,
    BondPage = 5,
    FieldTile = 6,
    Genome = 7,
    RngState = 8,
    SchedulerState = 9,
    LineageSegment = 10,
    JournalSegment = 11,
    AnalyticsSegment = 12,
    PhysicsState = 13,
    EvolutionState = 14,
}

impl ObjectKind {
    /// All v1 object kinds in registry-ID order.
    pub const ALL: [ObjectKind; 14] = [
        ObjectKind::Manifest,
        ObjectKind::WorldConfig,
        ObjectKind::CellPage,
        ObjectKind::VmPage,
        ObjectKind::BondPage,
        ObjectKind::FieldTile,
        ObjectKind::Genome,
        ObjectKind::RngState,
        ObjectKind::SchedulerState,
        ObjectKind::LineageSegment,
        ObjectKind::JournalSegment,
        ObjectKind::AnalyticsSegment,
        ObjectKind::PhysicsState,
        ObjectKind::EvolutionState,
    ];

    /// Convert a permanent numeric kind ID into [`ObjectKind`].
    pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Manifest),
            2 => Ok(Self::WorldConfig),
            3 => Ok(Self::CellPage),
            4 => Ok(Self::VmPage),
            5 => Ok(Self::BondPage),
            6 => Ok(Self::FieldTile),
            7 => Ok(Self::Genome),
            8 => Ok(Self::RngState),
            9 => Ok(Self::SchedulerState),
            10 => Ok(Self::LineageSegment),
            11 => Ok(Self::JournalSegment),
            12 => Ok(Self::AnalyticsSegment),
            13 => Ok(Self::PhysicsState),
            14 => Ok(Self::EvolutionState),
            other => Err(ProtocolError::UnknownObjectKind(other)),
        }
    }

    /// Numeric kind ID stored on disk.
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Stable lower-case registry name for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Manifest => "Manifest",
            Self::WorldConfig => "WorldConfig",
            Self::CellPage => "CellPage",
            Self::VmPage => "VmPage",
            Self::BondPage => "BondPage",
            Self::FieldTile => "FieldTile",
            Self::Genome => "Genome",
            Self::RngState => "RngState",
            Self::SchedulerState => "SchedulerState",
            Self::LineageSegment => "LineageSegment",
            Self::JournalSegment => "JournalSegment",
            Self::AnalyticsSegment => "AnalyticsSegment",
            Self::PhysicsState => "PhysicsState",
            Self::EvolutionState => "EvolutionState",
        }
    }
}

impl TryFrom<u16> for ObjectKind {
    type Error = ProtocolError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::from_u16(value)
    }
}

impl From<ObjectKind> for u16 {
    fn from(kind: ObjectKind) -> Self {
        kind.as_u16()
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Schema version supported by this build for each kind (all v1 = 1).
pub const fn supported_schema_version(kind: ObjectKind) -> u16 {
    match kind {
        ObjectKind::Manifest
        | ObjectKind::WorldConfig
        | ObjectKind::CellPage
        | ObjectKind::VmPage
        | ObjectKind::BondPage
        | ObjectKind::FieldTile
        | ObjectKind::Genome
        | ObjectKind::RngState
        | ObjectKind::SchedulerState
        | ObjectKind::LineageSegment
        | ObjectKind::JournalSegment
        | ObjectKind::AnalyticsSegment
        | ObjectKind::PhysicsState
        | ObjectKind::EvolutionState => V1_SCHEMA_VERSION,
    }
}

/// Returns `true` when `kind` has an additive v2 snapshot payload schema.
pub const fn supports_v2_schema(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::WorldConfig
            | ObjectKind::CellPage
            | ObjectKind::VmPage
            | ObjectKind::BondPage
            | ObjectKind::FieldTile
            | ObjectKind::Genome
            | ObjectKind::RngState
            | ObjectKind::SchedulerState
            | ObjectKind::LineageSegment
            | ObjectKind::JournalSegment
            | ObjectKind::PhysicsState
            | ObjectKind::EvolutionState
    )
}

/// Registry of supported `(kind, schema_version)` pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRegistry {
    allow_v2: bool,
}

impl VersionRegistry {
    /// Registry for v1 (all kinds at schema version 1 only).
    pub const V1: VersionRegistry = VersionRegistry { allow_v2: false };
    /// Registry for v2 readers/writers: v1 plus additive v2 snapshot schemas
    /// for the kinds defined by `snapshot_v2` (`Manifest` stays v1-only).
    pub const V2: VersionRegistry = VersionRegistry { allow_v2: true };

    pub const fn supported_version(&self, kind: ObjectKind) -> u16 {
        supported_schema_version(kind)
    }

    pub fn is_supported(&self, kind: ObjectKind, schema_version: u16) -> bool {
        if schema_version == self.supported_version(kind) {
            return true;
        }
        self.allow_v2 && schema_version == V2_SCHEMA_VERSION && supports_v2_schema(kind)
    }

    /// Validate `(kind, schema_version)`; zero and mismatching versions are
    /// explicit errors.
    pub fn check(&self, kind: ObjectKind, schema_version: u16) -> Result<(), ProtocolError> {
        if schema_version == 0 {
            return Err(ProtocolError::InvalidSchemaVersionZero { kind });
        }
        if !self.is_supported(kind, schema_version) {
            return Err(ProtocolError::UnsupportedSchemaVersion {
                kind,
                version: schema_version,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_ids_are_permanent() {
        for (idx, kind) in ObjectKind::ALL.iter().enumerate() {
            assert_eq!(kind.as_u16(), (idx as u16) + 1);
            assert_eq!(ObjectKind::from_u16(kind.as_u16()).unwrap(), *kind);
        }
        assert_eq!(
            ObjectKind::from_u16(0).unwrap_err(),
            ProtocolError::UnknownObjectKind(0)
        );
        assert_eq!(
            ObjectKind::from_u16(15).unwrap_err(),
            ProtocolError::UnknownObjectKind(15)
        );
        assert_eq!(ObjectKind::Manifest.name(), "Manifest");
        assert_eq!(ObjectKind::EvolutionState.as_u16(), 14);
    }

    #[test]
    fn registry_checks_versions() {
        let reg = VersionRegistry::V1;
        reg.check(ObjectKind::Manifest, 1).unwrap();
        assert_eq!(
            reg.check(ObjectKind::CellPage, 0).unwrap_err(),
            ProtocolError::InvalidSchemaVersionZero {
                kind: ObjectKind::CellPage
            }
        );
        assert_eq!(
            reg.check(ObjectKind::CellPage, 2).unwrap_err(),
            ProtocolError::UnsupportedSchemaVersion {
                kind: ObjectKind::CellPage,
                version: 2
            }
        );
    }
}

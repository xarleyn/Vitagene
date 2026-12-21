//! Typed protocol errors. All decoding failures are reported via this enum;
//! no decoder panics on malformed input.

use thiserror::Error;

use crate::ids::Digest;

/// Errors produced by canonical encoding/decoding, the object registry,
/// `.vgo` envelope validation and DTO codecs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    /// Input ended before the requested number of bytes was available.
    #[error("unexpected end of input: needed {needed} bytes, {available} available")]
    UnexpectedEof { needed: usize, available: usize },

    /// Bytes remained after decoding a complete value.
    #[error("trailing bytes after canonical value: {0}")]
    TrailingBytes(usize),

    /// `.vgo` magic did not equal `VGO1`.
    #[error("invalid magic: expected {expected:?}, found {found:?}")]
    InvalidMagic { expected: [u8; 4], found: [u8; 4] },

    /// Envelope version is not supported by this build (only v1 is).
    #[error("unsupported envelope version: {0}")]
    UnsupportedEnvelopeVersion(u16),

    /// Codec byte is not supported (only `1` = Zstd is known).
    #[error("unsupported codec: {0}")]
    UnsupportedCodec(u8),

    /// Reserved/unknown flag bits were set.
    #[error("unsupported flags: 0x{0:02x}")]
    UnsupportedFlags(u8),

    /// Reserved header field was non-zero.
    #[error("non-zero reserved field: 0x{0:08x}")]
    NonZeroReserved(u32),

    /// Kind ID is not in the permanent v1 registry (1..=14).
    #[error("unknown object kind: {0}")]
    UnknownObjectKind(u16),

    /// A manifest descriptor references an unknown kind and is marked required.
    #[error("unknown required section kind: {0}")]
    UnknownRequiredSectionKind(u16),

    /// Schema version is not the supported v1 schema for this kind.
    #[error("unsupported schema version {version} for kind {kind}")]
    UnsupportedSchemaVersion {
        kind: crate::registry::ObjectKind,
        version: u16,
    },

    /// Schema version zero is never valid.
    #[error("invalid schema version 0 for kind {kind}")]
    InvalidSchemaVersionZero { kind: crate::registry::ObjectKind },

    /// A length-prefixed value exceeded its schema limit.
    #[error("length limit exceeded for {field}: {actual} > {limit}")]
    LengthLimitExceeded {
        field: &'static str,
        actual: u64,
        limit: u64,
    },

    /// A length did not fit the on-disk width.
    #[error("length overflow for {field}")]
    LengthOverflow { field: &'static str },

    /// Boolean tag was neither 0 nor 1.
    #[error("invalid boolean tag: {0}")]
    InvalidBool(u8),

    /// Optional tag was neither 0 nor 1.
    #[error("invalid option tag: {0}")]
    InvalidOptionTag(u8),

    /// String bytes were not valid UTF-8.
    #[error("invalid UTF-8 string: {0}")]
    InvalidUtf8(String),

    /// Non-finite float was supplied or decoded.
    #[error("non-finite floating point value")]
    NonFiniteFloat,

    /// Enum discriminant had no known meaning.
    #[error("invalid enum value for {name}: {value}")]
    InvalidEnumValue { name: &'static str, value: u64 },

    /// Sequence was not in the required canonical order.
    #[error("non-canonical ordering in {0}")]
    NonCanonicalOrdering(&'static str),

    /// Sequence contained a duplicate key.
    #[error("duplicate entry in {0}")]
    DuplicateEntry(&'static str),

    /// Content digest did not match the recomputed digest.
    #[error("digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: Digest, actual: Digest },

    /// Length in the header did not match actual bytes.
    #[error("length mismatch: {0}")]
    LengthMismatch(String),

    /// Generic invalid payload (includes schema-specific invariants).
    #[error("invalid payload: {0}")]
    InvalidPayload(String),

    /// Hex string was malformed.
    #[error("invalid hex: {0}")]
    InvalidHex(String),

    /// Checked arithmetic overflowed.
    #[error("checked arithmetic overflow")]
    ArithmeticOverflow,

    /// Decoded manifest declared an unsupported snapshot schema version.
    #[error("unsupported snapshot schema version: {0}")]
    UnsupportedSnapshotSchemaVersion(u16),

    /// Required singleton/core section was missing from a decoded snapshot.
    #[error("missing required snapshot section: {0}")]
    MissingSection(&'static str),

    /// A manifest descriptor's logical key did not match its decoded section.
    #[error("section logical key mismatch for {kind}")]
    SectionKeyMismatch { kind: crate::registry::ObjectKind },

    /// A section payload referenced by a manifest descriptor was not supplied.
    #[error("missing payload for section kind {kind} (key length {key_len})")]
    MissingSectionPayload { kind: u16, key_len: usize },

    /// `.vgs` container validation error (format constants are in `vgs`).
    #[error("invalid .vgs container: {0}")]
    InvalidVgs(String),

    /// Wire protocol major/minor version is not supported by this build.
    #[error("unsupported simulation protocol version {major}.{minor}")]
    UnsupportedProtocolVersion { major: u16, minor: u16 },

    /// Envelope/message/frame/event schema version is not supported.
    #[error("unsupported {message} schema version {version}")]
    UnsupportedMessageSchemaVersion { message: &'static str, version: u16 },

    /// Top-level wire message kind is not in the permanent registry.
    #[error("unknown simulation message kind: {0}")]
    UnknownMessageKind(u16),

    /// Request/reply/query/command type ID is unknown.
    #[error("unknown simulation message type: 0x{0:04x}")]
    UnknownMessageType(u16),

    /// Permanently registered ID whose payload codec is deferred (reserved
    /// in this protocol version, e.g. `EventType::Mutation`).
    #[error("unsupported simulation message type in v1: 0x{0:04x}")]
    UnsupportedMessageType(u16),
}

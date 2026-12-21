//! `.vgo` object envelope header, content digest and validation.
//!
//! Architecture split:
//! - `vitagene-protocol` (this module) owns the 64-byte header layout,
//!   validation rules, canonical payload digest preimage and envelope framing
//!   checks (lengths, trailing bytes, limits). It has no Zstd dependency.
//! - `vitagene-persistence` owns Zstd compression/decompression and the CAS
//!   filesystem store; it builds headers via [`VgoHeader::new_v1`], compresses
//!   the canonical payload into one Zstd frame and parses envelopes via
//!   [`VgoEnvelope::parse`] before decompressing.
//!
//! Digest preimage (normative):
//! ```text
//! BLAKE3(b"VGO1" || kind_le_u16 || schema_le_u16 || canonical_payload)
//! ```

use crate::canonical::{Decoder, Encoder};
use crate::error::ProtocolError;
use crate::ids::Digest;
use crate::registry::{
    DEFAULT_MAX_COMPRESSED_OBJECT_BYTES, DEFAULT_MAX_RAW_OBJECT_BYTES, ObjectKind,
    V1_SCHEMA_VERSION, VGO_CODEC_ZSTD, VGO_ENVELOPE_VERSION_V1, VGO_FLAGS_V1, VGO_HEADER_LEN,
    VGO_MAGIC, VersionRegistry,
};

/// Compute the canonical content digest of an object payload.
///
/// The digest binds envelope magic/domain, kind, schema version and canonical
/// payload bytes. Compression level/frame bytes do not enter the digest.
pub fn compute_content_digest(
    kind: ObjectKind,
    schema_version: u16,
    canonical_payload: &[u8],
) -> Digest {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&VGO_MAGIC);
    hasher.update(&kind.as_u16().to_le_bytes());
    hasher.update(&schema_version.to_le_bytes());
    hasher.update(canonical_payload);
    Digest::from_bytes(*hasher.finalize().as_bytes())
}

/// Size limits applied when parsing `.vgo` envelopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgoLimits {
    pub max_uncompressed_bytes: u64,
    pub max_compressed_bytes: u64,
}

impl Default for VgoLimits {
    fn default() -> Self {
        Self {
            max_uncompressed_bytes: DEFAULT_MAX_RAW_OBJECT_BYTES,
            max_compressed_bytes: DEFAULT_MAX_COMPRESSED_OBJECT_BYTES,
        }
    }
}

/// Parsed 64-byte `.vgo` envelope header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgoHeader {
    pub envelope_version: u16,
    pub codec: u8,
    pub flags: u8,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub uncompressed_length: u64,
    pub compressed_length: u64,
    pub content_digest: Digest,
}

impl VgoHeader {
    /// Construct a v1 header (`envelope_version = 1`, `codec = Zstd`,
    /// `flags = 0`).
    pub fn new_v1(
        kind: ObjectKind,
        schema_version: u16,
        uncompressed_length: u64,
        compressed_length: u64,
        content_digest: Digest,
    ) -> Self {
        Self {
            envelope_version: VGO_ENVELOPE_VERSION_V1,
            codec: VGO_CODEC_ZSTD,
            flags: VGO_FLAGS_V1,
            kind,
            schema_version,
            uncompressed_length,
            compressed_length,
            content_digest,
        }
    }

    /// Validate static header fields (magic-independent: version, codec,
    /// flags, reserved, kind, schema, lengths against limits).
    pub fn validate(&self, limits: &VgoLimits) -> Result<(), ProtocolError> {
        if self.envelope_version != VGO_ENVELOPE_VERSION_V1 {
            return Err(ProtocolError::UnsupportedEnvelopeVersion(
                self.envelope_version,
            ));
        }
        if self.codec != VGO_CODEC_ZSTD {
            return Err(ProtocolError::UnsupportedCodec(self.codec));
        }
        if self.flags != VGO_FLAGS_V1 {
            return Err(ProtocolError::UnsupportedFlags(self.flags));
        }
        if self.schema_version == 0 {
            return Err(ProtocolError::InvalidSchemaVersionZero { kind: self.kind });
        }
        VersionRegistry::V2
            .check(self.kind, self.schema_version)
            .map_err(|e| match e {
                ProtocolError::InvalidSchemaVersionZero { kind } => {
                    ProtocolError::InvalidSchemaVersionZero { kind }
                }
                ProtocolError::UnsupportedSchemaVersion { kind, version } => {
                    ProtocolError::UnsupportedSchemaVersion { kind, version }
                }
                other => other,
            })?;
        let max_raw = if self.schema_version == crate::PAGED_SECTION_SCHEMA {
            limits
                .max_uncompressed_bytes
                .min(crate::snapshot_v2::MAX_PAGE_RAW_BYTES)
        } else {
            limits.max_uncompressed_bytes
        };
        if self.uncompressed_length > max_raw {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "uncompressed_length",
                actual: self.uncompressed_length,
                limit: max_raw,
            });
        }
        if self.compressed_length > limits.max_compressed_bytes {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "compressed_length",
                actual: self.compressed_length,
                limit: limits.max_compressed_bytes,
            });
        }
        Ok(())
    }

    /// Encode the header into exactly 64 bytes. Validates static fields first.
    pub fn encode(&self, limits: &VgoLimits) -> Result<[u8; VGO_HEADER_LEN], ProtocolError> {
        self.validate(limits)?;
        let mut out = [0u8; VGO_HEADER_LEN];
        let mut enc = Encoder::with_capacity(VGO_HEADER_LEN);
        enc.write_raw(&VGO_MAGIC);
        enc.write_u16(self.envelope_version);
        enc.write_u8(self.codec);
        enc.write_u8(self.flags);
        enc.write_u16(self.kind.as_u16());
        enc.write_u16(self.schema_version);
        enc.write_u32(0); // reserved
        enc.write_u64(self.uncompressed_length);
        enc.write_u64(self.compressed_length);
        enc.write_digest(&self.content_digest);
        debug_assert_eq!(enc.len(), VGO_HEADER_LEN);
        let bytes = enc.into_bytes();
        out.copy_from_slice(&bytes);
        Ok(out)
    }

    /// Decode and structurally validate a header from exactly 64 bytes.
    ///
    /// Envelope limits on lengths are checked separately (or via
    /// [`VgoEnvelope::parse`]) so the same header can be decoded for
    /// diagnostics without a limit context.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != VGO_HEADER_LEN {
            return Err(ProtocolError::LengthMismatch(format!(
                "vgo header must be {VGO_HEADER_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let mut dec = Decoder::new(bytes);
        let magic = dec.read_bytes(4)?;
        let mut found = [0u8; 4];
        found.copy_from_slice(magic);
        if found != VGO_MAGIC {
            return Err(ProtocolError::InvalidMagic {
                expected: VGO_MAGIC,
                found,
            });
        }
        let envelope_version = dec.read_u16()?;
        if envelope_version != VGO_ENVELOPE_VERSION_V1 {
            return Err(ProtocolError::UnsupportedEnvelopeVersion(envelope_version));
        }
        let codec = dec.read_u8()?;
        if codec != VGO_CODEC_ZSTD {
            return Err(ProtocolError::UnsupportedCodec(codec));
        }
        let flags = dec.read_u8()?;
        if flags != VGO_FLAGS_V1 {
            return Err(ProtocolError::UnsupportedFlags(flags));
        }
        let kind_raw = dec.read_u16()?;
        let kind = ObjectKind::from_u16(kind_raw)?;
        let schema_version = dec.read_u16()?;
        if schema_version == 0 {
            return Err(ProtocolError::InvalidSchemaVersionZero { kind });
        }
        let reserved = dec.read_u32()?;
        if reserved != 0 {
            return Err(ProtocolError::NonZeroReserved(reserved));
        }
        let uncompressed_length = dec.read_u64()?;
        let compressed_length = dec.read_u64()?;
        let content_digest = dec.read_digest()?;
        dec.finish()?;
        Ok(Self {
            envelope_version,
            codec,
            flags,
            kind,
            schema_version,
            uncompressed_length,
            compressed_length,
            content_digest,
        })
    }

    /// Header sensitivity: schema version supported by this build?
    pub fn check_schema_version(&self) -> Result<(), ProtocolError> {
        VersionRegistry::V2.check(self.kind, self.schema_version)
    }
}

/// Parsed `.vgo` envelope borrowing the still-compressed payload bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgoEnvelope<'a> {
    header: VgoHeader,
    compressed_payload: &'a [u8],
}

impl<'a> VgoEnvelope<'a> {
    /// Parse and validate a complete `.vgo` object: header, limits, exact
    /// compressed-length framing and absence of trailing bytes.
    ///
    /// Decompression is intentionally not done here (protocol crate has no
    /// Zstd dependency); the caller must decompress to
    /// `header.uncompressed_length` bytes and verify the content digest.
    pub fn parse(bytes: &'a [u8], limits: &VgoLimits) -> Result<Self, ProtocolError> {
        if bytes.len() < VGO_HEADER_LEN {
            return Err(ProtocolError::UnexpectedEof {
                needed: VGO_HEADER_LEN,
                available: bytes.len(),
            });
        }
        let header = VgoHeader::decode(&bytes[..VGO_HEADER_LEN])?;
        header.validate(limits)?;
        let compressed_payload = &bytes[VGO_HEADER_LEN..];
        let actual_compressed = compressed_payload.len() as u64;
        if actual_compressed != header.compressed_length {
            return Err(ProtocolError::LengthMismatch(format!(
                "compressed_length header says {}, file has {} bytes after header",
                header.compressed_length, actual_compressed
            )));
        }
        Ok(Self {
            header,
            compressed_payload,
        })
    }

    pub const fn header(&self) -> &VgoHeader {
        &self.header
    }

    pub const fn compressed_payload(&self) -> &'a [u8] {
        self.compressed_payload
    }

    /// Total encoded file size (`64 + compressed_length`).
    pub fn encoded_len(&self) -> u64 {
        VGO_HEADER_LEN as u64 + self.compressed_payload.len() as u64
    }
}

/// Build a complete `.vgo` byte buffer from a canonical payload's header and
/// already-compressed Zstd frame. Validates header limits and that
/// `compressed_length` matches the frame length.
pub fn encode_vgo_object(
    header: &VgoHeader,
    compressed_frame: &[u8],
    limits: &VgoLimits,
) -> Result<Vec<u8>, ProtocolError> {
    header.validate(limits)?;
    let frame_len = compressed_frame.len() as u64;
    if frame_len != header.compressed_length {
        return Err(ProtocolError::LengthMismatch(format!(
            "header compressed_length {} != frame length {}",
            header.compressed_length, frame_len
        )));
    }
    let header_bytes = header.encode(limits)?;
    let capacity = usize::try_from(header.compressed_length)
        .ok()
        .and_then(|n| n.checked_add(VGO_HEADER_LEN))
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    let mut out = Vec::with_capacity(capacity);
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(compressed_frame);
    Ok(out)
}

/// Convenience header constructor for a v1 payload digest and lengths.
pub fn make_v1_header(
    kind: ObjectKind,
    schema_version: u16,
    uncompressed_length: u64,
    compressed_length: u64,
    canonical_payload: &[u8],
) -> VgoHeader {
    let digest = compute_content_digest(kind, schema_version, canonical_payload);
    VgoHeader::new_v1(
        kind,
        schema_version,
        uncompressed_length,
        compressed_length,
        digest,
    )
}

/// Default v1 schema version constant re-exported for callers.
pub const DEFAULT_V1_SCHEMA: u16 = V1_SCHEMA_VERSION;

#[cfg(test)]
#[path = "../tests/unit/vgo.rs"]
mod tests;

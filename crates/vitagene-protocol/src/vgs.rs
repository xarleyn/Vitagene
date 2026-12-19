//! Portable `.vgs` container constants and wire types (format v1).
//!
//! The container layout is normative in `docs/protocol/save-format-v1.md` §5:
//! a 32-byte file header, `.vgo` object records, a `VGIX` index, and a
//! 64-byte `VGSEND01` footer. This module owns the wire structs/encoders used
//! by `vitagene-persistence`'s export/import layer.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest};
use crate::registry::{DEFAULT_MAX_COMPRESSED_OBJECT_BYTES, DEFAULT_MAX_RAW_OBJECT_BYTES};
use crate::vgo::VgoLimits;

pub const VGS_HEADER_MAGIC: [u8; 8] = *b"VITASAVE";
pub const VGS_HEADER_LEN: usize = 32;
pub const VGS_MAJOR_V1: u16 = 1;
pub const VGS_MAJOR_V2: u16 = 2;
pub const VGS_MINOR_V1: u16 = 0;
pub const VGS_FLAGS_V1: u32 = 0;
/// No optional flag bits are defined for `.vgs` major 1 or 2. Any non-zero
/// flag is treated as an unknown required feature and rejected.
pub const VGS_KNOWN_FLAGS_MASK_V1: u32 = 0;
pub const VGS_KNOWN_FLAGS_MASK_V2: u32 = 0;
pub const MAX_VGS_BRANCH_NAME_BYTES: usize = 128;
pub const VGIX_MAGIC: [u8; 4] = *b"VGIX";
pub const VGIX_VERSION_V1: u16 = 1;
pub const VGIX_VERSION_V2: u16 = 2;
pub const VGIX_FIXED_HEADER_LEN: usize = 16;
pub const VGS_INDEX_ENTRY_LEN: usize = 48;
pub const VGS_FOOTER_MAGIC: [u8; 8] = *b"VGSEND01";
pub const VGS_FOOTER_LEN: usize = 64;

/// Default limits for `.vgs` container parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgsLimits {
    pub max_roots: u32,
    pub max_entries: u32,
    pub max_branches: u32,
    pub max_total_decompressed_bytes: u64,
    pub max_container_bytes: u64,
    pub object: VgoLimits,
}

impl Default for VgsLimits {
    fn default() -> Self {
        Self {
            max_roots: 1024,
            max_entries: 1_000_000,
            max_branches: 1024,
            max_total_decompressed_bytes: 8 * 1024 * 1024 * 1024,
            max_container_bytes: 8 * 1024 * 1024 * 1024,
            object: VgoLimits {
                max_uncompressed_bytes: DEFAULT_MAX_RAW_OBJECT_BYTES,
                max_compressed_bytes: DEFAULT_MAX_COMPRESSED_OBJECT_BYTES,
            },
        }
    }
}

/// 32-byte `.vgs` file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgsHeader {
    pub major: u16,
    pub minor: u16,
    pub flags: u32,
}

impl VgsHeader {
    pub const fn v1() -> Self {
        Self {
            major: VGS_MAJOR_V1,
            minor: VGS_MINOR_V1,
            flags: VGS_FLAGS_V1,
        }
    }

    /// v2 portable container header (major 2, minor 0, flags 0).
    pub const fn v2() -> Self {
        Self {
            major: VGS_MAJOR_V2,
            minor: VGS_MINOR_V1,
            flags: VGS_FLAGS_V1,
        }
    }

    /// Explicit major/minor/required-flags policy.
    ///
    /// Supported majors are 1 and 2. Unknown majors are rejected. No optional
    /// flag bits exist in either major yet, so every non-zero flag bit is an
    /// unknown required feature and is rejected. An unknown additive minor is
    /// accepted only when `flags == 0` and every schema/kind used by the
    /// container is understood by the caller (the reader validates that
    /// separately; no payload is interpreted heuristically).
    pub fn validate_version_policy(&self) -> Result<(), ProtocolError> {
        match self.major {
            VGS_MAJOR_V1 | VGS_MAJOR_V2 => {}
            other => {
                return Err(ProtocolError::InvalidVgs(format!(
                    "unsupported .vgs major version {other}"
                )));
            }
        }
        let known_flags = match self.major {
            VGS_MAJOR_V1 => VGS_KNOWN_FLAGS_MASK_V1,
            VGS_MAJOR_V2 => VGS_KNOWN_FLAGS_MASK_V2,
            _ => unreachable!(),
        };
        if self.flags & !known_flags != 0 {
            return Err(ProtocolError::InvalidVgs(format!(
                "unsupported .vgs flags 0x{:08x}",
                self.flags
            )));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; VGS_HEADER_LEN], ProtocolError> {
        self.validate_version_policy()?;
        let mut out = [0u8; VGS_HEADER_LEN];
        let mut enc = Encoder::with_capacity(VGS_HEADER_LEN);
        enc.write_raw(&VGS_HEADER_MAGIC);
        enc.write_u16(self.major);
        enc.write_u16(self.minor);
        enc.write_u32(self.flags);
        enc.write_raw(&[0u8; 16]);
        let bytes = enc.into_bytes();
        out.copy_from_slice(&bytes);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != VGS_HEADER_LEN {
            return Err(ProtocolError::InvalidVgs(format!(
                ".vgs header must be {VGS_HEADER_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let mut dec = Decoder::new(bytes);
        let magic = dec.read_bytes(8)?;
        if magic != VGS_HEADER_MAGIC {
            return Err(ProtocolError::InvalidVgs("bad .vgs magic".to_owned()));
        }
        let major = dec.read_u16()?;
        let minor = dec.read_u16()?;
        let flags = dec.read_u32()?;
        let header = Self {
            major,
            minor,
            flags,
        };
        header.validate_version_policy()?;
        let reserved = dec.read_bytes(16)?;
        if reserved.iter().any(|&b| b != 0) {
            return Err(ProtocolError::InvalidVgs(
                "non-zero .vgs header reserved bytes".to_owned(),
            ));
        }
        dec.finish()?;
        Ok(header)
    }
}

/// One `VGIX` index entry sorted by digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VgsIndexEntry {
    pub digest: Digest,
    pub offset: u64,
    pub record_length: u64,
}

impl VgsIndexEntry {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.digest.as_bytes());
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&self.record_length.to_le_bytes());
    }

    pub fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            digest: dec.read_digest()?,
            offset: dec.read_u64()?,
            record_length: dec.read_u64()?,
        })
    }
}

/// `VGIX` index: sorted root digests and sorted object records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsIndex {
    pub version: u16,
    pub roots: Vec<Digest>,
    pub entries: Vec<VgsIndexEntry>,
}

impl VgsIndex {
    /// Canonical encoding (sorts roots and entries, rejects duplicate digests).
    pub fn encode(&self, limits: &VgsLimits) -> Result<Vec<u8>, ProtocolError> {
        if self.version != VGIX_VERSION_V1 {
            return Err(ProtocolError::InvalidVgs(format!(
                "unsupported VGIX version {}",
                self.version
            )));
        }
        let mut roots = self.roots.clone();
        roots.sort();
        roots.dedup();
        if roots.len() > limits.max_roots as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.root_count",
                actual: roots.len() as u64,
                limit: limits.max_roots as u64,
            });
        }
        let mut entries = self.entries.clone();
        entries.sort_by_key(|e| e.digest);
        for pair in entries.windows(2) {
            if pair[0].digest == pair[1].digest {
                return Err(ProtocolError::DuplicateEntry("vgs index entries"));
            }
        }
        if entries.len() > limits.max_entries as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.entry_count",
                actual: entries.len() as u64,
                limit: limits.max_entries as u64,
            });
        }
        let root_count = u32::try_from(roots.len()).map_err(|_| ProtocolError::LengthOverflow {
            field: "root_count",
        })?;
        let entry_count =
            u32::try_from(entries.len()).map_err(|_| ProtocolError::LengthOverflow {
                field: "entry_count",
            })?;
        let capacity = VGIX_FIXED_HEADER_LEN
            .checked_add(roots.len().saturating_mul(32))
            .and_then(|n| n.checked_add(entries.len().saturating_mul(VGS_INDEX_ENTRY_LEN)))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        let mut out = Vec::with_capacity(capacity);
        out.extend_from_slice(&VGIX_MAGIC);
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&root_count.to_le_bytes());
        out.extend_from_slice(&entry_count.to_le_bytes());
        for root in &roots {
            out.extend_from_slice(root.as_bytes());
        }
        for entry in &entries {
            entry.encode_into(&mut out);
        }
        Ok(out)
    }

    /// Decode index bytes (exact index slice) and validate counts/order.
    pub fn decode(bytes: &[u8], limits: &VgsLimits) -> Result<Self, ProtocolError> {
        if bytes.len() < VGIX_FIXED_HEADER_LEN {
            return Err(ProtocolError::InvalidVgs(
                "truncated VGIX header".to_owned(),
            ));
        }
        let mut dec = Decoder::new(bytes);
        let magic = dec.read_bytes(4)?;
        if magic != VGIX_MAGIC {
            return Err(ProtocolError::InvalidVgs("bad VGIX magic".to_owned()));
        }
        let version = dec.read_u16()?;
        if version != VGIX_VERSION_V1 {
            return Err(ProtocolError::InvalidVgs(format!(
                "unsupported VGIX version {version}"
            )));
        }
        let reserved = dec.read_u16()?;
        if reserved != 0 {
            return Err(ProtocolError::InvalidVgs(format!(
                "non-zero VGIX reserved field {reserved}"
            )));
        }
        let root_count = dec.read_u32()?;
        let entry_count = dec.read_u32()?;
        if root_count > limits.max_roots {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.root_count",
                actual: root_count as u64,
                limit: limits.max_roots as u64,
            });
        }
        if entry_count > limits.max_entries {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.entry_count",
                actual: entry_count as u64,
                limit: limits.max_entries as u64,
            });
        }
        let root_count_usize =
            usize::try_from(root_count).map_err(|_| ProtocolError::LengthOverflow {
                field: "root_count",
            })?;
        let entry_count_usize =
            usize::try_from(entry_count).map_err(|_| ProtocolError::LengthOverflow {
                field: "entry_count",
            })?;
        let expected = root_count_usize
            .checked_mul(32)
            .and_then(|r| {
                entry_count_usize
                    .checked_mul(VGS_INDEX_ENTRY_LEN)
                    .and_then(|e| r.checked_add(e))
            })
            .and_then(|total| total.checked_add(VGIX_FIXED_HEADER_LEN))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if expected != bytes.len() {
            return Err(ProtocolError::InvalidVgs(format!(
                "VGIX length mismatch: expected {expected} bytes, got {}",
                bytes.len()
            )));
        }
        let mut roots = Vec::with_capacity(root_count_usize);
        for _ in 0..root_count_usize {
            roots.push(dec.read_digest()?);
        }
        let mut entries = Vec::with_capacity(entry_count_usize);
        for _ in 0..entry_count_usize {
            entries.push(VgsIndexEntry::decode_from(&mut dec)?);
        }
        validate_strictly_sorted_by(&roots, |d| *d, "vgs roots")?;
        validate_strictly_sorted_by(&entries, |e| e.digest, "vgs index entries")?;
        dec.finish()?;
        Ok(Self {
            version,
            roots,
            entries,
        })
    }
}

/// Branch metadata carried by a `.vgs` v2 container index.
///
/// It is container metadata (never part of a manifest or `state_hash`). The
/// reader requires checkpoint references to be present in the container roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsBranchMetadata {
    pub branch_id: BranchId,
    pub name: String,
    pub head_checkpoint: Option<CheckpointId>,
    pub fork_checkpoint: Option<CheckpointId>,
    pub created_at: i64,
}

impl VgsBranchMetadata {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.name.is_empty() || self.name.len() > MAX_VGS_BRANCH_NAME_BYTES {
            return Err(ProtocolError::InvalidVgs(format!(
                "branch metadata name length {} out of 1..={MAX_VGS_BRANCH_NAME_BYTES}",
                self.name.len()
            )));
        }
        if self.name.chars().any(char::is_control) {
            return Err(ProtocolError::InvalidVgs(
                "branch metadata name contains control characters".to_owned(),
            ));
        }
        if self.created_at < 0 {
            return Err(ProtocolError::InvalidVgs(
                "branch metadata created_at must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }
}

/// `VGIX` index v2: v1 index fields plus sorted branch metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsIndexV2 {
    pub roots: Vec<Digest>,
    pub entries: Vec<VgsIndexEntry>,
    pub branches: Vec<VgsBranchMetadata>,
}

impl VgsIndexV2 {
    pub fn encode(&self, limits: &VgsLimits) -> Result<Vec<u8>, ProtocolError> {
        let mut roots = self.roots.clone();
        roots.sort();
        roots.dedup();
        if roots.len() > limits.max_roots as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.root_count",
                actual: roots.len() as u64,
                limit: limits.max_roots as u64,
            });
        }
        let mut entries = self.entries.clone();
        entries.sort_by_key(|e| e.digest);
        for pair in entries.windows(2) {
            if pair[0].digest == pair[1].digest {
                return Err(ProtocolError::DuplicateEntry("vgs index entries"));
            }
        }
        if entries.len() > limits.max_entries as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.entry_count",
                actual: entries.len() as u64,
                limit: limits.max_entries as u64,
            });
        }
        let mut branches = self.branches.clone();
        branches.sort_by_key(|b| b.branch_id);
        for pair in branches.windows(2) {
            if pair[0].branch_id == pair[1].branch_id {
                return Err(ProtocolError::DuplicateEntry("vgs branch metadata"));
            }
        }
        if branches.len() > limits.max_branches as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.branch_count",
                actual: branches.len() as u64,
                limit: limits.max_branches as u64,
            });
        }
        for branch in &branches {
            branch.validate()?;
        }
        let root_count = u32::try_from(roots.len()).map_err(|_| ProtocolError::LengthOverflow {
            field: "root_count",
        })?;
        let entry_count =
            u32::try_from(entries.len()).map_err(|_| ProtocolError::LengthOverflow {
                field: "entry_count",
            })?;
        let branch_count =
            u32::try_from(branches.len()).map_err(|_| ProtocolError::LengthOverflow {
                field: "branch_count",
            })?;
        let mut capacity = VGIX_FIXED_HEADER_LEN
            .checked_add(8)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        capacity = capacity
            .checked_add(roots.len().saturating_mul(32))
            .and_then(|n| n.checked_add(entries.len().saturating_mul(VGS_INDEX_ENTRY_LEN)))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        for branch in &branches {
            let mut branch_len = 16 + 1 + 1 + 2 + 8 + branch.name.len();
            if branch.head_checkpoint.is_some() {
                branch_len += 32;
            }
            if branch.fork_checkpoint.is_some() {
                branch_len += 32;
            }
            capacity = capacity
                .checked_add(branch_len)
                .ok_or(ProtocolError::ArithmeticOverflow)?;
        }
        let mut out = Vec::with_capacity(capacity);
        out.extend_from_slice(&VGIX_MAGIC);
        out.extend_from_slice(&VGIX_VERSION_V2.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&root_count.to_le_bytes());
        out.extend_from_slice(&entry_count.to_le_bytes());
        out.extend_from_slice(&branch_count.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for root in &roots {
            out.extend_from_slice(root.as_bytes());
        }
        for entry in &entries {
            entry.encode_into(&mut out);
        }
        for branch in &branches {
            out.extend_from_slice(branch.branch_id.as_bytes());
            let mut flags = 0u8;
            if branch.head_checkpoint.is_some() {
                flags |= 1;
            }
            if branch.fork_checkpoint.is_some() {
                flags |= 2;
            }
            out.push(flags);
            out.push(0); // reserved
            let name_len =
                u16::try_from(branch.name.len()).map_err(|_| ProtocolError::LengthOverflow {
                    field: "branch.name",
                })?;
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&branch.created_at.to_le_bytes());
            if let Some(head) = branch.head_checkpoint {
                out.extend_from_slice(head.as_bytes());
            }
            if let Some(fork) = branch.fork_checkpoint {
                out.extend_from_slice(fork.as_bytes());
            }
            out.extend_from_slice(branch.name.as_bytes());
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8], limits: &VgsLimits) -> Result<Self, ProtocolError> {
        if bytes.len() < VGIX_FIXED_HEADER_LEN + 8 {
            return Err(ProtocolError::InvalidVgs(
                "truncated VGIX v2 header".to_owned(),
            ));
        }
        let mut dec = Decoder::new(bytes);
        let magic = dec.read_bytes(4)?;
        if magic != VGIX_MAGIC {
            return Err(ProtocolError::InvalidVgs("bad VGIX magic".to_owned()));
        }
        let version = dec.read_u16()?;
        if version != VGIX_VERSION_V2 {
            return Err(ProtocolError::InvalidVgs(format!(
                "unsupported VGIX version {version}"
            )));
        }
        let reserved = dec.read_u16()?;
        if reserved != 0 {
            return Err(ProtocolError::InvalidVgs(format!(
                "non-zero VGIX reserved field {reserved}"
            )));
        }
        let root_count = dec.read_u32()?;
        let entry_count = dec.read_u32()?;
        let branch_count = dec.read_u32()?;
        let reserved2 = dec.read_u32()?;
        if reserved2 != 0 {
            return Err(ProtocolError::InvalidVgs(format!(
                "non-zero VGIX v2 reserved field {reserved2}"
            )));
        }
        if root_count > limits.max_roots {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.root_count",
                actual: root_count as u64,
                limit: limits.max_roots as u64,
            });
        }
        if entry_count > limits.max_entries {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.entry_count",
                actual: entry_count as u64,
                limit: limits.max_entries as u64,
            });
        }
        if branch_count > limits.max_branches {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vgs.branch_count",
                actual: branch_count as u64,
                limit: limits.max_branches as u64,
            });
        }
        let root_count_usize =
            usize::try_from(root_count).map_err(|_| ProtocolError::LengthOverflow {
                field: "root_count",
            })?;
        let entry_count_usize =
            usize::try_from(entry_count).map_err(|_| ProtocolError::LengthOverflow {
                field: "entry_count",
            })?;
        let branch_count_usize =
            usize::try_from(branch_count).map_err(|_| ProtocolError::LengthOverflow {
                field: "branch_count",
            })?;
        let min_len = (VGIX_FIXED_HEADER_LEN + 8)
            .checked_add(
                root_count_usize
                    .checked_mul(32)
                    .ok_or(ProtocolError::ArithmeticOverflow)?,
            )
            .and_then(|v| {
                entry_count_usize
                    .checked_mul(VGS_INDEX_ENTRY_LEN)
                    .and_then(|e| v.checked_add(e))
            })
            .and_then(|v| {
                branch_count_usize
                    .checked_mul(16 + 1 + 1 + 2 + 8)
                    .and_then(|b| v.checked_add(b))
            })
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if bytes.len() < min_len {
            return Err(ProtocolError::InvalidVgs(format!(
                "VGIX v2 length mismatch: minimum {min_len} bytes, got {}",
                bytes.len()
            )));
        }
        let mut roots = Vec::with_capacity(root_count_usize);
        for _ in 0..root_count_usize {
            roots.push(dec.read_digest()?);
        }
        let mut entries = Vec::with_capacity(entry_count_usize);
        for _ in 0..entry_count_usize {
            entries.push(VgsIndexEntry::decode_from(&mut dec)?);
        }
        validate_strictly_sorted_by(&roots, |d| *d, "vgs roots")?;
        validate_strictly_sorted_by(&entries, |e| e.digest, "vgs index entries")?;
        let mut branches = Vec::with_capacity(branch_count_usize);
        for _ in 0..branch_count_usize {
            let branch_bytes = dec.read_bytes(16)?;
            let branch_id =
                BranchId::from_bytes(branch_bytes.try_into().map_err(|_| {
                    ProtocolError::InvalidVgs("branch_id must be 16 bytes".to_owned())
                })?);
            let flags = dec.read_u8()?;
            if flags & !0b11 != 0 {
                return Err(ProtocolError::InvalidVgs(format!(
                    "unknown branch metadata flags 0x{flags:02x}"
                )));
            }
            let branch_reserved = dec.read_u8()?;
            if branch_reserved != 0 {
                return Err(ProtocolError::InvalidVgs(format!(
                    "non-zero branch metadata reserved byte {branch_reserved}"
                )));
            }
            let name_len = dec.read_u16()? as usize;
            if name_len == 0 || name_len > MAX_VGS_BRANCH_NAME_BYTES {
                return Err(ProtocolError::InvalidVgs(format!(
                    "branch metadata name length {name_len} out of range"
                )));
            }
            let created_at = dec.read_i64()?;
            let head_checkpoint = if flags & 1 != 0 {
                let bytes = dec.read_bytes(32)?;
                Some(CheckpointId::from_bytes(bytes.try_into().map_err(
                    |_| ProtocolError::InvalidVgs("head checkpoint must be 32 bytes".to_owned()),
                )?))
            } else {
                None
            };
            let fork_checkpoint = if flags & 2 != 0 {
                let bytes = dec.read_bytes(32)?;
                Some(CheckpointId::from_bytes(bytes.try_into().map_err(
                    |_| ProtocolError::InvalidVgs("fork checkpoint must be 32 bytes".to_owned()),
                )?))
            } else {
                None
            };
            let name_bytes = dec.read_bytes(name_len)?;
            let name = std::str::from_utf8(name_bytes)
                .map_err(|e| ProtocolError::InvalidVgs(format!("branch name utf8: {e}")))?
                .to_owned();
            let branch = VgsBranchMetadata {
                branch_id,
                name,
                head_checkpoint,
                fork_checkpoint,
                created_at,
            };
            branch.validate()?;
            branches.push(branch);
        }
        validate_strictly_sorted_by(&branches, |b| b.branch_id, "vgs branch metadata")?;
        dec.finish()?;
        Ok(Self {
            roots,
            entries,
            branches,
        })
    }
}

/// 64-byte `VGSEND01` footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgsFooter {
    pub index_offset: u64,
    pub index_length: u64,
    pub total_file_length: u64,
    pub index_digest: Digest,
}

impl VgsFooter {
    pub fn encode(&self) -> [u8; VGS_FOOTER_LEN] {
        let mut out = [0u8; VGS_FOOTER_LEN];
        let mut enc = Encoder::with_capacity(VGS_FOOTER_LEN);
        enc.write_raw(&VGS_FOOTER_MAGIC);
        enc.write_u64(self.index_offset);
        enc.write_u64(self.index_length);
        enc.write_u64(self.total_file_length);
        enc.write_digest(&self.index_digest);
        let bytes = enc.into_bytes();
        out.copy_from_slice(&bytes);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != VGS_FOOTER_LEN {
            return Err(ProtocolError::InvalidVgs(format!(
                ".vgs footer must be {VGS_FOOTER_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let mut dec = Decoder::new(bytes);
        let magic = dec.read_bytes(8)?;
        if magic != VGS_FOOTER_MAGIC {
            return Err(ProtocolError::InvalidVgs(
                "bad .vgs footer magic".to_owned(),
            ));
        }
        let index_offset = dec.read_u64()?;
        let index_length = dec.read_u64()?;
        let total_file_length = dec.read_u64()?;
        let index_digest = dec.read_digest()?;
        dec.finish()?;
        // Checked layout equation: index_offset + index_length + footer == total.
        let end = index_offset
            .checked_add(index_length)
            .and_then(|v| v.checked_add(VGS_FOOTER_LEN as u64))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if end != total_file_length {
            return Err(ProtocolError::InvalidVgs(format!(
                "footer layout mismatch: index_offset+index_length+64 = {end}, total_file_length = {total_file_length}"
            )));
        }
        Ok(Self {
            index_offset,
            index_length,
            total_file_length,
            index_digest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_footer_and_index_roundtrip() {
        let header = VgsHeader::v1();
        let bytes = header.encode().unwrap();
        assert_eq!(bytes.len(), 32);
        assert_eq!(&bytes[0..8], b"VITASAVE");
        assert_eq!(VgsHeader::decode(&bytes).unwrap(), header);
        let mut bad = bytes;
        bad[0] = b'X';
        assert!(VgsHeader::decode(&bad).is_err());
        let mut bad_major = bytes;
        bad_major[8] = 3;
        assert!(VgsHeader::decode(&bad_major).is_err());

        let v2 = VgsHeader::v2();
        assert_eq!(VgsHeader::decode(&v2.encode().unwrap()).unwrap(), v2);

        let index = VgsIndex {
            version: 1,
            roots: vec![Digest([2; 32]), Digest([1; 32])],
            entries: vec![
                VgsIndexEntry {
                    digest: Digest([2; 32]),
                    offset: 32,
                    record_length: 100,
                },
                VgsIndexEntry {
                    digest: Digest([1; 32]),
                    offset: 132,
                    record_length: 90,
                },
            ],
        };
        let limits = VgsLimits::default();
        let index_bytes = index.encode(&limits).unwrap();
        let decoded = VgsIndex::decode(&index_bytes, &limits).unwrap();
        assert_eq!(decoded.roots, vec![Digest([1; 32]), Digest([2; 32])]);
        assert_eq!(decoded.entries[0].digest, Digest([1; 32]));
        assert_eq!(decoded.entries[1].digest, Digest([2; 32]));

        let footer = VgsFooter {
            index_offset: 222,
            index_length: index_bytes.len() as u64,
            total_file_length: 222 + index_bytes.len() as u64 + 64,
            index_digest: Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes()),
        };
        let footer_bytes = footer.encode();
        assert_eq!(footer_bytes.len(), 64);
        assert_eq!(&footer_bytes[0..8], b"VGSEND01");
        assert_eq!(VgsFooter::decode(&footer_bytes).unwrap(), footer);

        let mut bad_footer = footer_bytes;
        bad_footer[63] ^= 1;
        assert!(VgsFooter::decode(&bad_footer).is_ok()); // digest is checked by reader
        let mut bad_layout = footer_bytes;
        bad_layout[24] ^= 1;
        assert!(VgsFooter::decode(&bad_layout).is_err());
    }
}

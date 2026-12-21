//! Pure, deterministic differentiation observation metadata (ADR-0019).
//!
//! Differentiation is represented analytically by the active-gene mask, not
//! by hardcoded tissue/species classes and not by continuous expression
//! levels. The marker is an opaque fingerprint useful for grouping and
//! comparing epigenome states in analytics.

/// Domain separator for the deterministic epigenome mask digest.
const MASK_DIGEST_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const MASK_DIGEST_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Opaque analytical fingerprint of one cell's active-gene mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DifferentiationMarker {
    /// Number of gene loci in the observed mask.
    pub gene_count: u32,
    /// Number of active loci in the observed mask.
    pub active_genes: u32,
    /// Deterministic 64-bit digest of the ordered active/silenced bits.
    pub mask_digest: u64,
}

impl DifferentiationMarker {
    /// Lowest 16 bits of the mask digest, suitable for the opaque
    /// `CellObservation::kind` tag.
    pub const fn kind_tag(self) -> u16 {
        (self.mask_digest & 0xFFFF) as u16
    }
}

/// Computes a deterministic fingerprint over an active-gene mask.
///
/// The digest is FNV-1a 64 over the domain tag, the bit count and one byte
/// per bit (`0`/`1`). It uses only integer arithmetic and is stable across
/// platforms and process runs.
pub fn differentiation_marker(mask: &[bool]) -> DifferentiationMarker {
    let gene_count = u32::try_from(mask.len()).unwrap_or(u32::MAX);
    let mut active_genes = 0u32;
    let mut digest = MASK_DIGEST_OFFSET;
    for byte in b"vitagene-differentiation-marker-v1"
        .iter()
        .copied()
        .chain((mask.len() as u64).to_le_bytes())
    {
        digest ^= u64::from(byte);
        digest = digest.wrapping_mul(MASK_DIGEST_PRIME);
    }
    for active in mask {
        if *active {
            active_genes = active_genes.saturating_add(1);
        }
        digest ^= u64::from(u8::from(*active));
        digest = digest.wrapping_mul(MASK_DIGEST_PRIME);
    }
    DifferentiationMarker {
        gene_count,
        active_genes,
        mask_digest: digest,
    }
}

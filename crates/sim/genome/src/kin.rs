//! Heritable neutral kin identity derived from the `KIN1` non-coding cassette.
//!
//! The cassette lives in [`Genome::noncoding`] and is never executed by
//! GeneVM. Its fixed 22-byte layout is (all multi-byte integers
//! little-endian):
//!
//! ```text
//! offset  size  field
//! 0       4     magic = b"KIN1"
//! 4       1     version = 1
//! 5       1     flags = 0 (reserved)
//! 6       16    alleles: 8 x u16 locus codes
//! ```
//!
//! ## Placement and `PHN1` coexistence
//!
//! The sibling `PHN1` phenotype cassette is decoded strictly from the first
//! 23 bytes of `noncoding` (see [`crate::phenotype::PhenotypeV1`]). To keep
//! both cassettes decodable without changing `PHN1`:
//!
//! * `KIN1` alone starts at offset `0` (`noncoding[0..4] == b"KIN1"`);
//! * when `noncoding` begins with a leading `PHN1` cassette, `KIN1` starts
//!   immediately after its fixed 23-byte prefix (offset `23`), giving the
//!   canonical combined layout `PHN1 (23 bytes) || KIN1 (22 bytes) || tail`.
//!
//! Decoding never scans arbitrary payload bytes for the magic string. A
//! cassette is only recognized at offset `0` or immediately after a leading
//! `PHN1` prefix. Bytes outside the recognized 22-byte cassette are ignored.
//! The first valid placement wins by construction (offset `0` takes priority
//! because a leading `KIN1` prefix is not simultaneously a `PHN1` prefix).
//!
//! An absent, truncated, unknown-version, non-zero-flags or oversized
//! non-coding region does not invalidate the genome: [`Kin1Cassette::decode`]
//! simply returns `None`, allowing callers (for example the scheduler) to
//! fall back to the legacy surface-marker Jaccard similarity.
//!
//! ## Digest
//!
//! `identity_hash` is:
//!
//! ```text
//! blake3(b"vitagene-kin1-identity-v1" || canonical_22_byte_cassette)
//! ```
//!
//! ## Mutation and inheritance policy
//!
//! Standard unary genome mutations preserve `noncoding` (and therefore any
//! `KIN1` cassette) unchanged and never create a cassette from scratch.
//! Explicit [`crate::genome::Genome::mutate_kin1_locus`] changes exactly one
//! allele, crossover recombines alleles of two `KIN1` parents at a single
//! split point, and fragment exchange / HGT transfers a contiguous donor
//! allele block (or the whole donor cassette when the recipient has none).
//! Legacy genomes without `KIN1` keep byte-identical mutation RNG streams and
//! digests.

use crate::genome::Genome;
use crate::isa::{MAX_NONCODING_BYTES, Q16_ONE};
use crate::phenotype::{PHN1_CASSETTE_LEN, PHN1_MAGIC};

/// Magic prefix of the kin-identity cassette (`"KIN1"`).
pub const KIN1_MAGIC: [u8; 4] = *b"KIN1";

/// Cassette format version supported by this decoder.
pub const KIN1_VERSION: u8 = 1;

/// Reserved flags byte value in version 1.
pub const KIN1_FLAGS_V1: u8 = 0;

/// Number of neutral kin-identity loci (alleles) in a cassette.
pub const KIN1_LOCI: usize = 8;

/// Offset of the allele payload inside a `KIN1` cassette.
const KIN1_ALLELES_OFFSET: usize = 6;

/// Fixed length of a `KIN1` cassette in bytes.
pub const KIN1_CASSETTE_LEN: usize = KIN1_ALLELES_OFFSET + KIN1_LOCI * 2;

/// Neutral default alleles: eight zero loci.
pub const KIN1_DEFAULT_LOCI: [u16; KIN1_LOCI] = [0; KIN1_LOCI];

/// Domain-separation prefix of the `KIN1` identity digest.
pub const KIN1_IDENTITY_HASH_DOMAIN: &[u8] = b"vitagene-kin1-identity-v1";

/// Scale for kin-identity mutation probabilities in parts per million.
pub const KIN1_MUTATION_PPM_SCALE: u32 = 1_000_000;

/// Decoded neutral kin-identity cassette (`KIN1`, version 1).
///
/// Loci are fixed 16-bit allele codes; comparison is the floored Q16.16
/// fraction of matching loci. The neutral default (`[0; 8]`) represents an
/// explicit all-zero cassette; genomes without a valid cassette decode to
/// [`Option::None`] and stay on the legacy surface-marker fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kin1Cassette {
    loci: [u16; KIN1_LOCI],
}

impl Default for Kin1Cassette {
    fn default() -> Self {
        Self {
            loci: KIN1_DEFAULT_LOCI,
        }
    }
}

impl Kin1Cassette {
    /// Construct a cassette from eight explicit allele codes.
    pub const fn from_loci(loci: [u16; KIN1_LOCI]) -> Self {
        Self { loci }
    }

    /// Return the eight allele codes in locus order.
    pub const fn loci(&self) -> [u16; KIN1_LOCI] {
        self.loci
    }

    /// True when every locus equals the neutral default (`0`).
    pub const fn is_default(&self) -> bool {
        let mut i = 0;
        while i < KIN1_LOCI {
            if self.loci[i] != 0 {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Decode this genome's `KIN1` cassette, if present and valid.
    ///
    /// Checks the placement documented at module level: offset `0`, or
    /// immediately after a leading 23-byte `PHN1` cassette. Returns `None`
    /// for absent, truncated, unknown-version, non-zero-flags or oversized
    /// non-coding regions; never panics.
    pub fn decode(genome: &Genome) -> Option<Self> {
        Self::decode_from_noncoding(&genome.noncoding)
    }

    /// Decode a `KIN1` cassette from a raw non-coding byte slice.
    ///
    /// This is identical to [`Kin1Cassette::decode`] for a genome's
    /// `noncoding` field.
    pub fn decode_from_noncoding(noncoding: &[u8]) -> Option<Self> {
        if noncoding.len() > MAX_NONCODING_BYTES {
            return None;
        }
        let offset = cassette_offset(noncoding)?;
        let end = offset.checked_add(KIN1_CASSETTE_LEN)?;
        if noncoding.len() < end {
            return None;
        }
        let cassette = &noncoding[offset..end];
        if cassette[0..4] != KIN1_MAGIC
            || cassette[4] != KIN1_VERSION
            || cassette[5] != KIN1_FLAGS_V1
        {
            return None;
        }
        let mut loci = [0u16; KIN1_LOCI];
        for (index, locus) in loci.iter_mut().enumerate() {
            let at = KIN1_ALLELES_OFFSET + index * 2;
            *locus = u16::from_le_bytes([cassette[at], cassette[at + 1]]);
        }
        Some(Self { loci })
    }

    /// Encode this cassette as its canonical 22-byte `KIN1` representation.
    pub fn encode(&self) -> [u8; KIN1_CASSETTE_LEN] {
        let mut out = [0u8; KIN1_CASSETTE_LEN];
        out[0..4].copy_from_slice(&KIN1_MAGIC);
        out[4] = KIN1_VERSION;
        out[5] = KIN1_FLAGS_V1;
        for (index, locus) in self.loci.iter().enumerate() {
            let at = KIN1_ALLELES_OFFSET + index * 2;
            out[at..at + 2].copy_from_slice(&locus.to_le_bytes());
        }
        out
    }

    /// Alias of [`Kin1Cassette::encode`].
    pub fn to_bytes(&self) -> [u8; KIN1_CASSETTE_LEN] {
        self.encode()
    }

    /// Hereditary similarity in Q16.16: `matched_loci * 65536 / 8`, floored.
    ///
    /// Identical cassettes return `65536` (`1.0`), completely different
    /// cassettes return `0`, four matching loci return `32768`.
    pub fn similarity_q16(&self, other: &Self) -> i32 {
        let mut matched = 0usize;
        for index in 0..KIN1_LOCI {
            if self.loci[index] == other.loci[index] {
                matched += 1;
            }
        }
        ((matched as i32) * Q16_ONE) / KIN1_LOCI as i32
    }

    /// Canonical 32-byte BLAKE3 identity digest of the 22 cassette bytes.
    pub fn identity_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(KIN1_IDENTITY_HASH_DOMAIN);
        hasher.update(&self.encode());
        *hasher.finalize().as_bytes()
    }

    /// Alias of [`Kin1Cassette::identity_hash`].
    pub fn digest(&self) -> [u8; 32] {
        self.identity_hash()
    }

    /// Uppercase canonical cassette hex, matching the assembler's `NONCODING`
    /// raw byte formatting.
    pub fn format_hex(&self) -> String {
        use std::fmt::Write as _;
        let bytes = self.encode();
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(out, "{byte:02X}");
        }
        out
    }

    /// Return non-coding bytes with this cassette installed without clobbering
    /// a leading `PHN1` cassette.
    ///
    /// * Leading `PHN1` (at least 23 bytes): `PHN1 || KIN1 || tail`, replacing
    ///   a previous `KIN1` at offset 23 if present.
    /// * Leading `KIN1`: replaces the leading cassette in place.
    /// * Other payload: prepends `KIN1` before the payload.
    ///
    /// Trailing payload is truncated only as needed to stay within
    /// [`MAX_NONCODING_BYTES`].
    pub fn prepend_to_noncoding(&self, existing: &[u8]) -> Vec<u8> {
        with_kin1_cassette(existing, self)
    }
}

/// Decode a `KIN1` cassette from raw non-coding bytes.
///
/// Convenience wrapper around [`Kin1Cassette::decode_from_noncoding`].
pub fn decode_from_noncoding(noncoding: &[u8]) -> Option<Kin1Cassette> {
    Kin1Cassette::decode_from_noncoding(noncoding)
}

/// Return non-coding bytes with `cassette` installed per the canonical
/// placement rules documented on [`Kin1Cassette::prepend_to_noncoding`].
///
/// Never overwrites a leading `PHN1` cassette at offset `0`; any existing
/// `KIN1` cassette in the canonical slot is replaced. The result never
/// exceeds [`MAX_NONCODING_BYTES`].
pub fn with_kin1_cassette(existing: &[u8], cassette: &Kin1Cassette) -> Vec<u8> {
    let encoded = cassette.encode();
    let has_leading_phn1 = existing.len() >= PHN1_CASSETTE_LEN && existing.starts_with(&PHN1_MAGIC);
    let tail: &[u8] = if has_leading_phn1 {
        let after_phn1 = &existing[PHN1_CASSETTE_LEN..];
        if after_phn1.starts_with(&KIN1_MAGIC) {
            &after_phn1[after_phn1.len().min(KIN1_CASSETTE_LEN)..]
        } else {
            after_phn1
        }
    } else if existing.starts_with(&KIN1_MAGIC) {
        &existing[existing.len().min(KIN1_CASSETTE_LEN)..]
    } else {
        existing
    };
    let prefix_len = if has_leading_phn1 {
        PHN1_CASSETTE_LEN
    } else {
        0
    };
    let max_tail = MAX_NONCODING_BYTES.saturating_sub(prefix_len + KIN1_CASSETTE_LEN);
    let keep = tail.len().min(max_tail);
    let mut out = Vec::with_capacity(prefix_len + KIN1_CASSETTE_LEN + keep);
    if has_leading_phn1 {
        out.extend_from_slice(&existing[..PHN1_CASSETTE_LEN]);
    }
    out.extend_from_slice(&encoded);
    out.extend_from_slice(&tail[..keep]);
    out
}

/// Locate the canonical `KIN1` slot: offset `0`, or right after a leading
/// `PHN1` cassette.
fn cassette_offset(noncoding: &[u8]) -> Option<usize> {
    if noncoding.starts_with(&KIN1_MAGIC) {
        return Some(0);
    }
    if noncoding.len() >= PHN1_CASSETTE_LEN
        && noncoding.starts_with(&PHN1_MAGIC)
        && noncoding[PHN1_CASSETTE_LEN..].starts_with(&KIN1_MAGIC)
    {
        return Some(PHN1_CASSETTE_LEN);
    }
    None
}

impl Genome {
    /// Decode this genome's `KIN1` cassette, if present and valid.
    pub fn kin1(&self) -> Option<Kin1Cassette> {
        Kin1Cassette::decode(self)
    }

    /// Return this genome with `cassette` installed in `noncoding`, preserving
    /// any leading `PHN1` cassette.
    pub fn with_kin1_cassette(mut self, cassette: &Kin1Cassette) -> Self {
        self.noncoding = with_kin1_cassette(&self.noncoding, cassette);
        self
    }
}

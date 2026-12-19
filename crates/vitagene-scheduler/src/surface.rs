//! Deterministic surface identity derived from active marker genes.
//!
//! A cell's surface identity is the set of fingerprint IDs of the genes whose
//! epigenome mask bit is active (missing mask bits default to active, matching
//! [`vitagene_genevm::Epigenome::prepare_for`]). There is no species table or
//! hidden flag: expression changes (`EXPRESS`/`SILENCE`) and genome changes
//! (mutation/HGT) change the marker set directly.
use vitagene_genevm::Epigenome;
use vitagene_genome::{Genome, Kin1Cassette};

/// Domain separator for per-gene marker fingerprints.
const MARKER_FINGERPRINT_DOMAIN: &[u8] = b"vitagene-surface-marker-v1";
/// Domain separator for canonical surface-identity digests.
const IDENTITY_HASH_DOMAIN: &[u8] = b"vitagene-surface-identity-v1";
/// Q16.16 representation of `1.0`.
pub const SURFACE_SIMILARITY_ONE_RAW: i32 = 65_536;

/// Action categories guarded by marker compatibility rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CompatibilityAction {
    /// Mutual cell attachment.
    Attach = 0,
    /// Horizontal gene exchange.
    Exchange = 1,
    /// Membrane puncture.
    Puncture = 2,
    /// Contact digestion.
    Digest = 3,
}

impl CompatibilityAction {
    /// Stable numeric action tag.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Human-readable action name.
    pub const fn name(self) -> &'static str {
        match self {
            CompatibilityAction::Attach => "Attach",
            CompatibilityAction::Exchange => "Exchange",
            CompatibilityAction::Puncture => "Puncture",
            CompatibilityAction::Digest => "Digest",
        }
    }
}

/// Deterministic fingerprint of one marker gene name.
pub fn marker_fingerprint(name: &str) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(MARKER_FINGERPRINT_DOMAIN);
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest.as_bytes()[..8]);
    u64::from_le_bytes(bytes)
}

/// Sorted, deduplicated set of active marker fingerprints.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceMarkers {
    markers: Vec<u64>,
}

impl SurfaceMarkers {
    /// Builds the marker set from a genome and its effective active mask.
    ///
    /// Missing mask entries (before the first VM tick prepares the epigenome)
    /// default to active, matching GeneVM's new-gene semantics.
    pub fn from_genome(genome: &Genome, epigenome: &Epigenome) -> Self {
        let mask = epigenome.mask();
        let mut markers = Vec::with_capacity(genome.genes.len());
        for (index, gene) in genome.genes.iter().enumerate() {
            let active = mask.get(index).copied().unwrap_or(true);
            if active {
                markers.push(marker_fingerprint(&gene.name));
            }
        }
        markers.sort_unstable();
        markers.dedup();
        Self { markers }
    }

    /// Builds a marker set from explicit marker fingerprints.
    pub fn from_marker_ids(mut markers: Vec<u64>) -> Self {
        markers.sort_unstable();
        markers.dedup();
        Self { markers }
    }

    /// Borrow the sorted unique marker fingerprints.
    pub fn ids(&self) -> &[u64] {
        &self.markers
    }

    /// Number of active marker fingerprints.
    pub fn len(&self) -> usize {
        self.markers.len()
    }

    /// True when no gene is active.
    pub fn is_empty(&self) -> bool {
        self.markers.is_empty()
    }

    /// Jaccard similarity `|A ∩ B| / |A ∪ B|` in Q16.16.
    ///
    /// Two empty sets are identical and return `1.0`; otherwise identical
    /// sets return `1.0`, disjoint sets return `0`, and partial overlaps are
    /// floored to Q16.16 deterministic fixed point.
    pub fn similarity_q16(&self, other: &Self) -> i32 {
        let (mut a, mut b) = (0usize, 0usize);
        let mut intersection = 0usize;
        while a < self.markers.len() && b < other.markers.len() {
            match self.markers[a].cmp(&other.markers[b]) {
                std::cmp::Ordering::Less => a += 1,
                std::cmp::Ordering::Greater => b += 1,
                std::cmp::Ordering::Equal => {
                    intersection += 1;
                    a += 1;
                    b += 1;
                }
            }
        }
        let union = self.markers.len() + other.markers.len() - intersection;
        if union == 0 {
            return SURFACE_SIMILARITY_ONE_RAW;
        }
        let scaled =
            (intersection as i128 * i128::from(SURFACE_SIMILARITY_ONE_RAW)) / union as i128;
        scaled.clamp(0, i128::from(SURFACE_SIMILARITY_ONE_RAW)) as i32
    }

    /// Canonical 32-byte digest of the sorted marker set.
    pub fn identity_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(IDENTITY_HASH_DOMAIN);
        hasher.update(&(self.markers.len() as u64).to_le_bytes());
        for marker in &self.markers {
            hasher.update(&marker.to_le_bytes());
        }
        *hasher.finalize().as_bytes()
    }
}

/// Derived per-cell identity used for kin relatedness.
///
/// Combines the legacy active-gene surface markers with the heritable neutral
/// `KIN1` cassette, both decoded from the cell's genome and epigenome at the
/// start of a tick. It is a derived cache (not authoritative state and never
/// hashed directly): the genome bytes already cover `KIN1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KinProfile {
    /// Legacy active-gene surface marker set.
    pub surface: SurfaceMarkers,
    /// Decoded heritable `KIN1` cassette, if present and valid.
    pub kin1: Option<Kin1Cassette>,
}

impl KinProfile {
    /// Build a profile from a genome and its effective epigenome mask.
    pub fn from_genome(genome: &Genome, epigenome: &Epigenome) -> Self {
        Self {
            surface: SurfaceMarkers::from_genome(genome, epigenome),
            kin1: Kin1Cassette::decode(genome),
        }
    }

    /// Legacy active-gene surface marker set.
    pub fn surface(&self) -> &SurfaceMarkers {
        &self.surface
    }

    /// Alias of [`KinProfile::surface`].
    pub fn surface_markers(&self) -> &SurfaceMarkers {
        &self.surface
    }

    /// Decoded `KIN1` cassette, or `None` when absent/invalid.
    pub const fn kin1(&self) -> Option<Kin1Cassette> {
        self.kin1
    }

    /// True when this genome carries a valid `KIN1` cassette.
    pub const fn has_kin1(&self) -> bool {
        self.kin1.is_some()
    }

    /// Relatedness in Q16.16 (ADR-0026):
    /// * both profiles carry `KIN1` -> `KIN1` locus-match similarity;
    /// * otherwise (at least one lacks `KIN1`) -> legacy surface Jaccard.
    pub fn relatedness_q16(&self, other: &Self) -> i32 {
        match (self.kin1, other.kin1) {
            (Some(a), Some(b)) => a.similarity_q16(&b),
            _ => self.surface.similarity_q16(&other.surface),
        }
    }

    /// Alias of [`KinProfile::relatedness_q16`].
    pub fn similarity_q16(&self, other: &Self) -> i32 {
        self.relatedness_q16(other)
    }

    /// Derived surface-marker identity hash preserved for snapshot validation
    /// and legacy `SurfaceMarkerV2` semantics.
    pub fn identity_hash(&self) -> [u8; 32] {
        self.surface.identity_hash()
    }
}

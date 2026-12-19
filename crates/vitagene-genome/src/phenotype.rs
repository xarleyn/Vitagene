//! Deterministic visual phenotype derived from the `PHN1` non-coding cassette.
//!
//! The cassette lives at the start of [`crate::genome::Genome::noncoding`] and
//! is never executed by GeneVM. Its fixed 23-byte layout is (all multi-byte
//! integers little-endian):
//!
//! ```text
//! offset  size  field
//! 0       4     magic = b"PHN1"
//! 4       1     version = 1
//! 5       1     flags = 0 (reserved)
//! 6       2     pigment_warm    u16 Q0.16 (0..=65535 ~ 0.0..=1.0)
//! 8       2     pigment_cool    u16 Q0.16
//! 10      2     pigment_dark    u16 Q0.16
//! 12      2     pigment_sat     u16 Q0.16
//! 14      2     wall_thickness  u16 Q0.16
//! 16      2     wall_waviness   u16 Q0.16
//! 18      1     shape_class     u8 (0..=4, clamped to 4 when decoded)
//! 19      2     shape_param     u16 (shape-class-specific raw/Q0.16 value)
//! 21      2     reserved        u16 = 0 in v1
//! ```
//!
//! Decoding never panics. An absent, truncated, malformed or oversized
//! non-coding region falls back to [`PhenotypeV1::default`] (all-zero neutral
//! loci, `shape_class = 0` Round). Bytes after the first 23-byte cassette are
//! outside the cassette and ignored by phenotype decoding. Out-of-range locus
//! values are clamped (`shape_class <= 4`); all `u16` loci are inherently in
//! range.
//!
//! `phenotype_digest` is:
//!
//! ```text
//! blake3(b"VPHN1" || palette_version_(u16 le) || decoded_fields_le)
//! ```
//!
//! where `decoded_fields_le` is the 15-byte canonical field encoding (the
//! clamped fields in declaration order, without the cassette header or
//! reserved bytes):
//!
//! ```text
//! pigment_warm_(u16 le) || pigment_cool_(u16 le) ||
//! pigment_dark_(u16 le) || pigment_sat_(u16 le) ||
//! wall_thickness_(u16 le) || wall_waviness_(u16 le) ||
//! shape_class_(u8) || shape_param_(u16 le)
//! ```
//!
//! The digest is derived/visual and is not part of `state_hash` or VGEN
//! genome bytes.

use crate::genome::Genome;
use crate::isa::{MAX_NONCODING_BYTES, Q16_ONE};

/// Magic prefix of the phenotype cassette (`"PHN1"`).
pub const PHN1_MAGIC: [u8; 4] = *b"PHN1";

/// Cassette format version supported by this decoder.
pub const PHN1_VERSION: u8 = 1;

/// Reserved flags byte value in version 1.
pub const PHN1_FLAGS_V1: u8 = 0;

/// Reserved trailing `u16` value in version 1.
pub const PHN1_RESERVED_V1: u16 = 0;

/// Fixed length of a `PHN1` cassette in bytes.
pub const PHN1_CASSETTE_LEN: usize = 23;

/// Length of the canonical decoded field bytes used in the phenotype digest.
pub const PHENOTYPE_DECODED_FIELDS_LEN: usize = 15;

/// Version of the visual phenotype palette used by `PhenotypeV1` digests.
///
/// Changing the palette renders the same genome differently without changing
/// its genetic identity; the palette version participates in the phenotype
/// digest so caches and comparisons invalidate coherently.
pub const PHENOTYPE_PALETTE_VERSION: u16 = 1;

/// Domain-separation prefix of the `phenotype_digest` hash input.
pub const PHENOTYPE_DIGEST_DOMAIN: [u8; 5] = *b"VPHN1";

/// Maximum valid `shape_class` value (indexes Round..=Polygon).
pub const SHAPE_CLASS_MAX: u8 = 4;

/// Canonical names of `shape_class` values `0..=4`.
pub const SHAPE_CLASS_NAMES: [&str; 5] = ["Round", "Wavy", "Lobed", "Rod", "Polygon"];

/// Scale for phenotype mutation probabilities in parts per million.
pub const PHENOTYPE_MUTATION_PPM_SCALE: u32 = 1_000_000;

/// One cassette mutation mode for the `PHN1` phenotype cassette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PhenotypeMutationKind {
    /// Flip one bit in a random cassette payload locus (or switch shape_class).
    Point = 0,
    /// Reverse a random byte segment of the cassette payload.
    Inversion = 1,
    /// Replace one random payload locus with a new value (or switch shape_class).
    Locus = 2,
}

impl PhenotypeMutationKind {
    /// All cassette mutation modes in deterministic order.
    pub const ALL: [PhenotypeMutationKind; 3] = [
        PhenotypeMutationKind::Point,
        PhenotypeMutationKind::Inversion,
        PhenotypeMutationKind::Locus,
    ];

    /// Index of this mode in [`PhenotypeMutationKind::ALL`].
    pub const fn index(self) -> usize {
        match self {
            PhenotypeMutationKind::Point => 0,
            PhenotypeMutationKind::Inversion => 1,
            PhenotypeMutationKind::Locus => 2,
        }
    }

    /// Decode a mode by its [`PhenotypeMutationKind::ALL`] index.
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(PhenotypeMutationKind::Point),
            1 => Some(PhenotypeMutationKind::Inversion),
            2 => Some(PhenotypeMutationKind::Locus),
            _ => None,
        }
    }

    /// Stable lowercase mode name.
    pub const fn name(self) -> &'static str {
        match self {
            PhenotypeMutationKind::Point => "point",
            PhenotypeMutationKind::Inversion => "inversion",
            PhenotypeMutationKind::Locus => "locus",
        }
    }
}

/// Configuration for probabilistic `PHN1` cassette targeting.
///
/// This is intentionally separate from [`crate::mutator::MutatorLocus`]:
/// VGEN v2 `MUT1` has a fixed nine-kind weight array and canonical byte
/// layout, so phenotype targeting is an opt-in caller policy that leaves
/// legacy mutation kinds, RNG streams and VGEN bytes unchanged when
/// `probability_ppm == 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PhenotypeMutationConfig {
    /// Probability in parts per million (`0..=1_000_000`) that a mutation
    /// event targets the `PHN1` cassette instead of its standard target.
    pub probability_ppm: u32,
    /// Cassette mutation mode applied when the event targets `PHN1`.
    pub kind: PhenotypeMutationKind,
}

impl Default for PhenotypeMutationConfig {
    fn default() -> Self {
        Self::disabled()
    }
}

impl PhenotypeMutationConfig {
    /// Disabled configuration: no cassette retargeting, standard mutations
    /// behave exactly as before.
    pub const fn disabled() -> Self {
        Self {
            probability_ppm: 0,
            kind: PhenotypeMutationKind::Point,
        }
    }

    /// Create a configuration with an explicit mode and probability (clamped
    /// into `0..=1_000_000` ppm).
    pub const fn new(kind: PhenotypeMutationKind, probability_ppm: u32) -> Self {
        Self {
            probability_ppm: clamp_ppm(probability_ppm),
            kind,
        }
    }

    /// Return a configuration with the probability clamped to the ppm scale.
    pub const fn sanitized(self) -> Self {
        Self {
            probability_ppm: clamp_ppm(self.probability_ppm),
            kind: self.kind,
        }
    }

    /// True when cassette targeting is disabled.
    pub const fn is_disabled(&self) -> bool {
        self.probability_ppm == 0
    }
}

const fn clamp_ppm(value: u32) -> u32 {
    if value > PHENOTYPE_MUTATION_PPM_SCALE {
        PHENOTYPE_MUTATION_PPM_SCALE
    } else {
        value
    }
}

/// Decoded visual phenotype derived deterministically from a genome.
///
/// All loci are fixed integers/Q0.16 matching the `PHN1` cassette layout.
/// `shape_class` is clamped to `0..=4` by decoders and encoders. The neutral
/// default has all loci zero (Round shape, zero wall/pigment targets), which
/// keeps mechanics of genomes without a cassette at identity per ADR-0013.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PhenotypeV1 {
    /// Warm pigment target (carotenoid), Q0.16 raw `0..=65535`.
    pub pigment_warm: u16,
    /// Cool pigment target (flavin/cyan), Q0.16 raw `0..=65535`.
    pub pigment_cool: u16,
    /// Dark pigment target (melanin), Q0.16 raw `0..=65535`.
    pub pigment_dark: u16,
    /// Saturation locus, Q0.16 raw `0..=65535`.
    pub pigment_sat: u16,
    /// Wall thickness target, Q0.16 raw `0..=65535`.
    pub wall_thickness: u16,
    /// Wall waviness/cut amplitude, Q0.16 raw `0..=65535`.
    pub wall_waviness: u16,
    /// Discrete shape class: `0` Round, `1` Wavy, `2` Lobed, `3` Rod,
    /// `4` Polygon (values above 4 clamp to 4).
    pub shape_class: u8,
    /// Shape-class-specific extra parameter (raw `u16`/Q0.16).
    pub shape_param: u16,
}

impl PhenotypeV1 {
    /// Return a copy with out-of-range loci clamped into the canonical domain.
    pub const fn clamped(self) -> Self {
        let shape_class = if self.shape_class > SHAPE_CLASS_MAX {
            SHAPE_CLASS_MAX
        } else {
            self.shape_class
        };
        Self {
            shape_class,
            ..self
        }
    }

    /// Decode the first 23 bytes of a non-coding prefix as a `PHN1` cassette.
    ///
    /// Returns `None` for absent/truncated data, unknown magic/version/flags,
    /// non-zero reserved fields, or a region larger than
    /// [`MAX_NONCODING_BYTES`]. Trailing bytes after the 23-byte cassette are
    /// ignored. Decoded values are clamped (`shape_class <= 4`).
    pub fn decode_cassette(noncoding: &[u8]) -> Option<Self> {
        if noncoding.len() > MAX_NONCODING_BYTES || noncoding.len() < PHN1_CASSETTE_LEN {
            return None;
        }
        if noncoding[0..4] != PHN1_MAGIC || noncoding[4] != PHN1_VERSION {
            return None;
        }
        if noncoding[5] != PHN1_FLAGS_V1 {
            return None;
        }
        let reserved = u16::from_le_bytes([noncoding[21], noncoding[22]]);
        if reserved != PHN1_RESERVED_V1 {
            return None;
        }
        Some(
            Self {
                pigment_warm: read_u16_le(noncoding, 6),
                pigment_cool: read_u16_le(noncoding, 8),
                pigment_dark: read_u16_le(noncoding, 10),
                pigment_sat: read_u16_le(noncoding, 12),
                wall_thickness: read_u16_le(noncoding, 14),
                wall_waviness: read_u16_le(noncoding, 16),
                shape_class: noncoding[18].min(SHAPE_CLASS_MAX),
                shape_param: read_u16_le(noncoding, 19),
            }
            .clamped(),
        )
    }

    /// Decode a cassette from a non-coding region, falling back to the neutral
    /// [`PhenotypeV1::default`] when absent, truncated, invalid or oversized.
    pub fn from_noncoding(noncoding: &[u8]) -> Self {
        Self::decode_cassette(noncoding).unwrap_or_default()
    }

    /// Encode the phenotype as a canonical 23-byte `PHN1` cassette.
    ///
    /// The header is canonical, reserved fields are zero, and `shape_class` is
    /// clamped into `0..=4` before encoding.
    pub fn encode_cassette(&self) -> [u8; PHN1_CASSETTE_LEN] {
        let clamped = self.clamped();
        let mut out = [0u8; PHN1_CASSETTE_LEN];
        out[0..4].copy_from_slice(&PHN1_MAGIC);
        out[4] = PHN1_VERSION;
        out[5] = PHN1_FLAGS_V1;
        out[6..8].copy_from_slice(&clamped.pigment_warm.to_le_bytes());
        out[8..10].copy_from_slice(&clamped.pigment_cool.to_le_bytes());
        out[10..12].copy_from_slice(&clamped.pigment_dark.to_le_bytes());
        out[12..14].copy_from_slice(&clamped.pigment_sat.to_le_bytes());
        out[14..16].copy_from_slice(&clamped.wall_thickness.to_le_bytes());
        out[16..18].copy_from_slice(&clamped.wall_waviness.to_le_bytes());
        out[18] = clamped.shape_class;
        out[19..21].copy_from_slice(&clamped.shape_param.to_le_bytes());
        out[21..23].copy_from_slice(&PHN1_RESERVED_V1.to_le_bytes());
        out
    }

    /// Encode the 15 canonical decoded field bytes used by `phenotype_digest`.
    pub fn to_fields_le(&self) -> [u8; PHENOTYPE_DECODED_FIELDS_LEN] {
        let clamped = self.clamped();
        let mut out = [0u8; PHENOTYPE_DECODED_FIELDS_LEN];
        out[0..2].copy_from_slice(&clamped.pigment_warm.to_le_bytes());
        out[2..4].copy_from_slice(&clamped.pigment_cool.to_le_bytes());
        out[4..6].copy_from_slice(&clamped.pigment_dark.to_le_bytes());
        out[6..8].copy_from_slice(&clamped.pigment_sat.to_le_bytes());
        out[8..10].copy_from_slice(&clamped.wall_thickness.to_le_bytes());
        out[10..12].copy_from_slice(&clamped.wall_waviness.to_le_bytes());
        out[12] = clamped.shape_class;
        out[13..15].copy_from_slice(&clamped.shape_param.to_le_bytes());
        out
    }

    /// Compute `phenotype_digest` with the default
    /// [`PHENOTYPE_PALETTE_VERSION`].
    pub fn phenotype_digest(&self) -> [u8; 32] {
        self.phenotype_digest_with_palette(PHENOTYPE_PALETTE_VERSION)
    }

    /// Compute `phenotype_digest` with an explicit palette version.
    pub fn phenotype_digest_with_palette(&self, palette_version: u16) -> [u8; 32] {
        phenotype_digest(self, palette_version)
    }
}

/// Compute `blake3("VPHN1" || palette_version_le || decoded_fields_le)`.
///
/// Values are clamped before hashing so semantically identical phenotypes
/// (including `shape_class > 4` normalized to `4`) have the same digest.
pub fn phenotype_digest(phenotype: &PhenotypeV1, palette_version: u16) -> [u8; 32] {
    let fields = phenotype.to_fields_le();
    let mut input = [0u8; 5 + 2 + PHENOTYPE_DECODED_FIELDS_LEN];
    input[0..5].copy_from_slice(&PHENOTYPE_DIGEST_DOMAIN);
    input[5..7].copy_from_slice(&palette_version.to_le_bytes());
    input[7..].copy_from_slice(&fields);
    *blake3::hash(&input).as_bytes()
}

impl Genome {
    /// Decode this genome's `PHN1` cassette into a [`PhenotypeV1`].
    ///
    /// Genomes without a valid cassette fall back to the neutral default.
    /// This is a pure derived view: it does not affect `state_hash` or VGEN
    /// encoding.
    pub fn phenotype(&self) -> PhenotypeV1 {
        PhenotypeV1::from_noncoding(&self.noncoding)
    }

    /// Compute this genome's `phenotype_digest` using
    /// [`PHENOTYPE_PALETTE_VERSION`].
    pub fn phenotype_digest(&self) -> [u8; 32] {
        self.phenotype().phenotype_digest()
    }

    /// Compute this genome's `phenotype_digest` with an explicit palette
    /// version.
    pub fn phenotype_digest_with_palette(&self, palette_version: u16) -> [u8; 32] {
        self.phenotype()
            .phenotype_digest_with_palette(palette_version)
    }
}

/// Convert a `PHN1` Q0.16 locus (`u16`) into Q16.16 per ADR-0013:
/// `floor(locus * 65_536 / 65_535)`.
///
/// Maps `0 -> 0`, `65_535 -> 65_536`, monotonically.
pub const fn q0_16_to_q16(locus: u16) -> i32 {
    ((locus as u64 * Q16_ONE as u64) / u16::MAX as u64) as i32
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

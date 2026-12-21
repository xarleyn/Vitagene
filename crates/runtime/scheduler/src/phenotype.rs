//! Derived visual phenotype cache and deterministic palette conversion.
//!
//! The authoritative genome bytes are the only input: `PHN1` lives in the
//! non-coding region and produces [`vitagene_genome::PhenotypeV1`]. This module
//! maps that decoded phenotype to the protocol [`VisualPhenotypeV1`] (integer
//! fixed-point only, no floats, no RNG) and keeps an ephemeral
//! `GenomeId -> phenotype` cache on [`Simulation`].
//!
//! Cache properties:
//! - never persisted, never part of `state_hash`, never consumes RNG;
//! - keyed by `GenomeId` and validated against the genome store digest on every
//!   hit, so restoring a snapshot into a fresh [`Simulation`] (empty cache) or
//!   replacing a store entry deterministically recomputes;
//! - immutable content-addressed genomes make hits O(1) and misses O(unique
//!   genomes): division/replication reuse the parent `GenomeId`, while
//!   mutation/HGT/crossover intern a new `GenomeId` and therefore miss once.

use std::collections::BTreeMap;
use std::sync::MutexGuard;

use vitagene_core::GenomeId;
use vitagene_genome::{Genome, GenomeStore, PHENOTYPE_PALETTE_VERSION, PhenotypeV1, q0_16_to_q16};
use vitagene_protocol::sim_v2_queries::{
    VISUAL_PHENOTYPE_SCHEMA_VERSION, VisualPhenotypeV1, visual_phenotype_color_index,
};

use crate::sim::Simulation;

/// Palette v1 base colours documented in `docs/research/genome-visual-phenotype.md`
/// §4.1. All arithmetic below is integer fixed-point so the mapping is stable
/// across platforms and Rust versions.
const NEUTRAL_RGB: [i64; 3] = [0x80, 0x80, 0x80];
const WARM_DARK_RGB: [i64; 3] = [0x7A, 0x2E, 0x1F];
const WARM_LIGHT_RGB: [i64; 3] = [0xFF, 0xB1, 0x3B];
const COOL_DARK_RGB: [i64; 3] = [0x12, 0x3A, 0x5A];
const COOL_LIGHT_RGB: [i64; 3] = [0x35, 0xD6, 0xFF];
/// Dark pigment dimming factor (`0.75 * 65536`).
const DARK_DIM_Q16: i64 = 49_152;
/// Minimum saturation (`floor(0.35 * 65536)`).
const SAT_MIN_Q16: i64 = 22_937;
const Q0_16_MAX: i64 = 65_535;
const Q16_ONE: i64 = 65_536;

fn mix_weighted(lo: [i64; 3], hi: [i64; 3], locus: u16, channel: usize) -> i64 {
    let t = i64::from(locus);
    let mixed = lo[channel] + ((hi[channel] - lo[channel]) * t) / Q0_16_MAX;
    (mixed * t) / Q0_16_MAX
}

/// Derive the deterministic palette-v1 RGB triple from a decoded `PHN1`
/// phenotype.
///
/// Formula (all integer, matching docs/research/genome-visual-phenotype.md
/// §4.1 with documented v1 constants):
/// ```text
/// warm = mix(#7A2E1F .. #FFB13B) * pigment_warm
/// cool = mix(#123A5A .. #35D6FF) * pigment_cool
/// base = (warm + cool + neutral) * (1 - pigment_dark * 0.75)
/// sat  = lerp(0.35, 1.0, pigment_sat)
/// rgb  = saturate(base * sat + neutral * (1 - sat))
/// ```
pub fn phenotype_rgb8(phenotype: &PhenotypeV1) -> [u8; 3] {
    let phenotype = phenotype.clamped();
    let dark_factor = Q16_ONE - (i64::from(phenotype.pigment_dark) * DARK_DIM_Q16) / Q0_16_MAX;
    let sat_q16 =
        SAT_MIN_Q16 + ((Q16_ONE - SAT_MIN_Q16) * i64::from(phenotype.pigment_sat)) / Q0_16_MAX;
    let mut rgb = [0u8; 3];
    for (channel, slot) in rgb.iter_mut().enumerate() {
        let warm = mix_weighted(
            WARM_DARK_RGB,
            WARM_LIGHT_RGB,
            phenotype.pigment_warm,
            channel,
        );
        let cool = mix_weighted(
            COOL_DARK_RGB,
            COOL_LIGHT_RGB,
            phenotype.pigment_cool,
            channel,
        );
        let base = ((warm + cool + NEUTRAL_RGB[channel]) * dark_factor) / Q16_ONE;
        let final_channel = (base * sat_q16 + NEUTRAL_RGB[channel] * (Q16_ONE - sat_q16)) / Q16_ONE;
        *slot = final_channel.clamp(0, 255) as u8;
    }
    rgb
}

/// Convert a decoded [`PhenotypeV1`] into the wire [`VisualPhenotypeV1`].
pub fn visual_phenotype(phenotype: &PhenotypeV1) -> VisualPhenotypeV1 {
    let phenotype = phenotype.clamped();
    let palette_version = PHENOTYPE_PALETTE_VERSION;
    let digest = phenotype.phenotype_digest_with_palette(palette_version);
    VisualPhenotypeV1 {
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version,
        rgb8: phenotype_rgb8(&phenotype),
        wall_thickness_q16: q0_16_to_q16(phenotype.wall_thickness),
        wall_waviness_q16: q0_16_to_q16(phenotype.wall_waviness),
        shape_class: phenotype.shape_class,
        shape_param_q16: q0_16_to_q16(phenotype.shape_param),
        phenotype_digest: digest,
    }
}

/// Visual phenotype plus honest cassette availability for one genome.
pub fn visual_phenotype_for_genome(genome: &Genome) -> (VisualPhenotypeV1, bool) {
    let phenotype = genome.phenotype();
    let cassette_present = PhenotypeV1::decode_cassette(&genome.noncoding).is_some();
    (visual_phenotype(&phenotype), cassette_present)
}

/// Ephemeral derived phenotype entry cached for one interned genome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedPhenotype {
    pub phenotype: PhenotypeV1,
    pub visual: VisualPhenotypeV1,
    pub cassette_present: bool,
    pub color_index: u16,
    pub genome_digest: [u8; 32],
}

#[derive(Debug, Clone, Copy)]
struct CacheSlot {
    genome_digest: [u8; 32],
    entry: CachedPhenotype,
}

/// Snapshot of cache counters for diagnostics/tests (never persisted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhenotypeCacheStats {
    pub entries: usize,
    pub hits: u64,
    pub misses: u64,
}

/// Deterministic `GenomeId -> CachedPhenotype` cache.
#[derive(Debug, Default)]
pub struct PhenotypeCache {
    entries: BTreeMap<u64, CacheSlot>,
    hits: u64,
    misses: u64,
}

impl PhenotypeCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn stats(&self) -> PhenotypeCacheStats {
        PhenotypeCacheStats {
            entries: self.entries.len(),
            hits: self.hits,
            misses: self.misses,
        }
    }

    /// Remove all entries and reset hit/miss counters.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.hits = 0;
        self.misses = 0;
    }

    /// Drop one genome entry so the next lookup recomputes it.
    pub fn invalidate(&mut self, genome_id: GenomeId) -> bool {
        self.entries.remove(&genome_id.raw()).is_some()
    }

    /// Deterministically rebuild the cache from all currently interned genomes
    /// in ascending `GenomeId` order.
    pub fn rebuild(&mut self, genomes: &GenomeStore) {
        self.clear();
        for (id, _) in genomes.iter() {
            let _ = self.resolve(genomes, id);
        }
    }

    /// Resolve one genome from the cache or compute and store it once.
    ///
    /// A cached entry is only reused when its stored genome digest still
    /// matches the immutable [`GenomeStore`] entry, guarding against stale
    /// handles across re-created stores/restores.
    pub fn resolve(
        &mut self,
        genomes: &GenomeStore,
        genome_id: GenomeId,
    ) -> Option<CachedPhenotype> {
        let digest = genomes.get_digest(genome_id)?;
        if let Some(slot) = self.entries.get(&genome_id.raw())
            && slot.genome_digest == digest
        {
            self.hits = self.hits.saturating_add(1);
            return Some(slot.entry);
        }
        self.misses = self.misses.saturating_add(1);
        let genome = genomes.get(genome_id)?;
        let phenotype = genome.phenotype();
        let cassette_present = PhenotypeV1::decode_cassette(&genome.noncoding).is_some();
        let visual = visual_phenotype(&phenotype);
        let color_index = visual_phenotype_color_index(visual.rgb8);
        let entry = CachedPhenotype {
            phenotype,
            visual,
            cassette_present,
            color_index,
            genome_digest: digest,
        };
        self.entries.insert(
            genome_id.raw(),
            CacheSlot {
                genome_digest: digest,
                entry,
            },
        );
        Some(entry)
    }
}

impl Simulation {
    /// Lock the ephemeral phenotype cache. The mutex only protects this
    /// derived map and is never persisted or hashed.
    pub(crate) fn lock_phenotype_cache(&self) -> MutexGuard<'_, PhenotypeCache> {
        self.phenotype_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Resolve the derived phenotype of an interned genome, computing once and
    /// reusing the cache afterwards.
    pub(crate) fn cached_phenotype(&self, genome_id: GenomeId) -> Option<CachedPhenotype> {
        let mut cache = self.lock_phenotype_cache();
        cache.resolve(&self.genomes, genome_id)
    }

    /// Cache counters (diagnostics/tests; ephemeral, not authoritative state).
    pub fn phenotype_cache_stats(&self) -> PhenotypeCacheStats {
        self.lock_phenotype_cache().stats()
    }

    /// Clear the ephemeral phenotype cache and counters.
    pub fn clear_phenotype_cache(&self) {
        self.lock_phenotype_cache().clear();
    }

    /// Drop one cached genome phenotype so it is recomputed deterministically.
    pub fn invalidate_phenotype_cache(&self, genome_id: GenomeId) -> bool {
        self.lock_phenotype_cache().invalidate(genome_id)
    }

    /// Deterministically rebuild the cache from all interned genomes.
    pub fn rebuild_phenotype_cache(&self) {
        let genomes = &self.genomes;
        let mut cache = self.lock_phenotype_cache();
        cache.rebuild(genomes);
    }
}

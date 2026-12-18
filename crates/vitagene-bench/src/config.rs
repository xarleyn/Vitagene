//! Frozen benchmark profiles and deterministic world-sizing helpers.
//!
//! Profiles mirror the configuration rules in
//! `docs/research/benchmark-plan-10k-100k-1m.md`: passive (`Idle; HALT`) runs
//! reuse the `--bench` auto-world rule from `apps/headless`, while `E10K` is
//! an explicit frozen evolving configuration.

use vitagene_core::Fx;
use vitagene_scheduler::SimConfig;
use vitagene_world::WorldConfig;

/// Built-in passive genome: one instruction (`HALT`).
pub const PASSIVE_GENOME_ASM: &str = "GENE Idle\n    HALT\nEND\n";
/// Built-in passive genome label used in the JSON report.
pub const PASSIVE_GENOME_PATH: &str = "builtin:Idle;HALT";

/// G0 phototroph reference genome source.
pub const G0_GENOME_ASM: &str = include_str!("../../../genomes/reference/g0_phototroph.asm");
/// G0 phototroph reference genome path label used in the JSON report.
pub const G0_GENOME_PATH: &str = "genomes/reference/g0_phototroph.asm";

/// Founder spacing (~2.2 world units) matching the headless `--bench` rule.
pub const BENCH_SPACING_RAW: i32 = 144_179;
/// Initial cell energy for passive runs (`4096u`, maximum cell capacity).
pub const PASSIVE_INITIAL_ENERGY_U: i32 = 4_096;
/// Default chunk size (field cells) for all baseline profiles.
pub const DEFAULT_CHUNK_SIZE: u32 = 16;
/// Minimum auto-world extent (`16` world units, matching headless `--bench`).
const AUTO_WORLD_MIN_EXTENT_RAW: i64 = 16 * 65_536;

/// Default measured ticks for passive profiles (plan: >=300 for 10k).
pub const DEFAULT_PASSIVE_TICKS: u64 = 300;
/// Default warmup ticks for passive profiles (plan: >=60).
pub const DEFAULT_PASSIVE_WARMUP_TICKS: u64 = 60;
/// Default measured ticks for the evolving G0 profile (short throughput slice
/// covering the first division around tick ~100; not a biological run).
pub const DEFAULT_EVOLVING_TICKS: u64 = 60;
/// Default warmup ticks for the evolving G0 profile.
pub const DEFAULT_EVOLVING_WARMUP_TICKS: u64 = 60;
/// Default seed for reproducible baseline runs.
pub const DEFAULT_SEED: u64 = 42;
/// Default number of independent process repeats per point.
pub const DEFAULT_REPEATS: u32 = 5;

/// Frozen `E10K` starting cell count.
pub const E10K_CELLS: u32 = 10_000;
/// Frozen `E10K` cell cap (`2*N + 16`, matching the passive profiles).
pub const E10K_MAX_CELLS: u32 = 20_016;
/// Frozen `E10K` world width/height in field cells (448, sized so 10 000
/// founders at 4.0 wu spacing leave room for daughter placement).
pub const E10K_WORLD_CELLS: u32 = 448;
/// Frozen `E10K` founder spacing (`4.0` world units, same as Genesis default;
/// 2.2 wu from passive runs leaves no non-overlapping daughter slot).
pub const E10K_SPACING_RAW: i32 = 4 * 65_536;
/// Frozen `E10K` mutation probability per division (`0.25`).
pub const E10K_MUTATION_RATE_PPM: u32 = 250_000;
/// Uniform full light for `E10K` (`1.0` Q16.16).
pub const E10K_LIGHT_RAW: i32 = 65_536;
/// Uniform initial nutrients for `E10K` (`24q` per field cell).
pub const E10K_NUTRIENTS_RAW: i32 = 24 * 65_536;

/// Built-in benchmark profile identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BenchmarkKind {
    /// `P1K`: 1 000 passive cells, auto world (80x80).
    P1k,
    /// `P10K`: 10 000 passive cells, auto world (224x224).
    P10k,
    /// `E10K`: 10 000 evolving G0 phototrophs with mutations enabled.
    E10k,
}

impl BenchmarkKind {
    /// Stable benchmark ID string used in JSON artifacts.
    pub const fn id(self) -> &'static str {
        match self {
            Self::P1k => "P1K",
            Self::P10k => "P10K",
            Self::E10k => "E10K",
        }
    }

    /// Parse a benchmark ID (`P1K`, `P10K`, `E10K`).
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "P1K" => Some(Self::P1k),
            "P10K" => Some(Self::P10k),
            "E10K" => Some(Self::E10k),
            _ => None,
        }
    }

    /// All built-in profiles in baseline order.
    pub const ALL: [Self; 3] = [Self::P1k, Self::P10k, Self::E10k];

    /// Profile name (`passive` or `evolving`).
    pub const fn profile(self) -> &'static str {
        match self {
            Self::P1k | Self::P10k => "passive",
            Self::E10k => "evolving",
        }
    }

    /// Scenario label written to the report.
    pub const fn scenario(self) -> &'static str {
        match self {
            Self::P1k | Self::P10k => "bench-halt",
            Self::E10k => "evolving-g0-phototroph",
        }
    }

    /// Default measured tick window.
    pub const fn default_ticks(self) -> u64 {
        match self {
            Self::P1k | Self::P10k => DEFAULT_PASSIVE_TICKS,
            Self::E10k => DEFAULT_EVOLVING_TICKS,
        }
    }

    /// Default warmup tick window.
    pub const fn default_warmup_ticks(self) -> u64 {
        match self {
            Self::P1k | Self::P10k => DEFAULT_PASSIVE_WARMUP_TICKS,
            Self::E10k => DEFAULT_EVOLVING_WARMUP_TICKS,
        }
    }

    /// Founder cell count.
    pub const fn cells(self) -> u32 {
        match self {
            Self::P1k => 1_000,
            Self::P10k => 10_000,
            Self::E10k => E10K_CELLS,
        }
    }

    /// Hard live-cell cap.
    pub const fn max_cells(self) -> u32 {
        match self {
            Self::P1k => 2_016,
            Self::P10k => 20_016,
            Self::E10k => E10K_MAX_CELLS,
        }
    }

    /// Field mode label (`sparse` for Light/Nutrients-only or all-zero fields).
    pub const fn field_mode(self) -> &'static str {
        match self {
            Self::P1k | Self::P10k | Self::E10k => "sparse",
        }
    }

    /// Founder genome assembly source.
    pub const fn genome_asm(self) -> &'static str {
        match self {
            Self::P1k | Self::P10k => PASSIVE_GENOME_ASM,
            Self::E10k => G0_GENOME_ASM,
        }
    }

    /// Founder genome path label.
    pub const fn genome_path(self) -> &'static str {
        match self {
            Self::P1k | Self::P10k => PASSIVE_GENOME_PATH,
            Self::E10k => G0_GENOME_PATH,
        }
    }

    /// Whether mutation is enabled.
    pub const fn mutation_enabled(self) -> bool {
        matches!(self, Self::E10k)
    }

    /// Mutation probability in parts per million.
    pub const fn mutation_rate_ppm(self) -> u32 {
        match self {
            Self::P1k | Self::P10k => 0,
            Self::E10k => E10K_MUTATION_RATE_PPM,
        }
    }
}

/// Computes the auto-sized square world edge exactly like `--bench` in
/// `apps/headless`: ceil(sqrt(cells)) columns, spacing 2.2 wu, minimum
/// 16 wu, rounded up to a multiple of 16 field cells.
pub fn auto_world_cells(cells: u32) -> u32 {
    let mut cols = 1i64;
    while cols * cols < i64::from(cells) {
        cols += 1;
    }
    let rows = (i64::from(cells) + cols - 1) / cols;
    let spacing = i64::from(BENCH_SPACING_RAW);
    let extent_needed =
        ((cols.max(rows) - 1) * spacing + spacing * 2).max(AUTO_WORLD_MIN_EXTENT_RAW);
    let auto = ((extent_needed + 65_535) / 65_536) as u32;
    auto.next_multiple_of(16).max(32)
}

/// Builds the effective `SimConfig` for a built-in profile.
pub fn build_sim_config(
    kind: BenchmarkKind,
    seed: u64,
    ticks: u64,
    chunk_size: u32,
) -> Result<SimConfig, String> {
    if chunk_size == 0 {
        return Err("chunk size must be positive".to_owned());
    }
    let config = match kind {
        BenchmarkKind::P1k | BenchmarkKind::P10k => {
            let cells = kind.cells();
            let side = kind_world_side(kind);
            let mut config = SimConfig {
                seed,
                initial_cells: cells,
                max_cells: kind.max_cells(),
                ..SimConfig::default()
            };
            config.world = WorldConfig::new(side, side, Fx::ONE).with_chunk_size(chunk_size);
            config.initial_spacing = Fx::from_raw(BENCH_SPACING_RAW);
            config.cell.initial_energy_raw = PASSIVE_INITIAL_ENERGY_U * vitagene_genevm::U_RAW;
            config.light_uniform_raw = 0;
            config.nutrients_uniform_raw = 0;
            config.temperature_uniform_raw = 0;
            config
        }
        BenchmarkKind::E10k => {
            let mut config = SimConfig {
                seed,
                initial_cells: E10K_CELLS,
                max_cells: E10K_MAX_CELLS,
                ..SimConfig::default()
            };
            config.world = WorldConfig::new(E10K_WORLD_CELLS, E10K_WORLD_CELLS, Fx::ONE)
                .with_chunk_size(chunk_size);
            config.initial_spacing = Fx::from_raw(E10K_SPACING_RAW);
            config.light_uniform_raw = E10K_LIGHT_RAW;
            config.nutrients_uniform_raw = E10K_NUTRIENTS_RAW;
            config.temperature_uniform_raw = 0;
            config.offspring.mutation_enabled = true;
            config.offspring.mutation_rate_ppm = E10K_MUTATION_RATE_PPM;
            config
        }
    };
    if ticks == 0 {
        return Err("measured ticks must be positive".to_owned());
    }
    config.validate().map_err(|error| error.to_string())?;
    Ok(config)
}

const fn kind_world_side(kind: BenchmarkKind) -> u32 {
    match kind {
        BenchmarkKind::P1k => 80,
        BenchmarkKind::P10k => 224,
        BenchmarkKind::E10k => E10K_WORLD_CELLS,
    }
}

/// Raw Q16.16 energy for a whole number of `u` (`1u = 256 raw`).
pub fn energy_u_to_raw(u: i32) -> i32 {
    u.saturating_mul(vitagene_genevm::U_RAW)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_world_matches_headless_rule() {
        assert_eq!(auto_world_cells(1_000), 80);
        assert_eq!(auto_world_cells(10_000), 224);
        assert_eq!(auto_world_cells(1), 32);
    }

    #[test]
    fn builtin_profiles_validate_and_match_schema_defaults() {
        for kind in BenchmarkKind::ALL {
            let config = build_sim_config(kind, DEFAULT_SEED, kind.default_ticks(), 16)
                .unwrap_or_else(|error| panic!("{}: {error}", kind.id()));
            assert_eq!(config.initial_cells, kind.cells());
            assert_eq!(config.max_cells, kind.max_cells());
            assert_eq!(config.world.chunk_size, 16);
            assert!(config.world.width_cells > 0);
            assert_eq!(config.world.width_cells, config.world.height_cells);
        }
        let p1k = build_sim_config(BenchmarkKind::P1k, 42, 10, 16).unwrap();
        assert_eq!(p1k.world.width_cells, 80);
        assert_eq!(p1k.cell.initial_energy_raw, energy_u_to_raw(4_096));
        let p10k = build_sim_config(BenchmarkKind::P10k, 42, 10, 16).unwrap();
        assert_eq!(p10k.world.width_cells, 224);
        assert_eq!(p10k.world.height_cells, 224);
        let e10k = build_sim_config(BenchmarkKind::E10k, 42, 10, 16).unwrap();
        assert_eq!(e10k.world.width_cells, E10K_WORLD_CELLS);
        assert_eq!(e10k.initial_spacing.raw(), E10K_SPACING_RAW);
        assert!(e10k.offspring.mutation_enabled);
        assert_eq!(e10k.offspring.mutation_rate_ppm, E10K_MUTATION_RATE_PPM);
        assert_eq!(e10k.light_uniform_raw, E10K_LIGHT_RAW);
        assert_eq!(e10k.nutrients_uniform_raw, E10K_NUTRIENTS_RAW);
    }

    #[test]
    fn invalid_profiles_are_rejected() {
        assert!(BenchmarkKind::parse("P100K").is_none());
        assert!(BenchmarkKind::parse("P1K").is_some());
        assert!(build_sim_config(BenchmarkKind::P1k, 42, 0, 16).is_err());
        assert!(build_sim_config(BenchmarkKind::P1k, 42, 10, 0).is_err());
    }
}

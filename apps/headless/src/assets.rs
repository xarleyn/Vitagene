//! Unified asset resolver shared by the headless CLI and desktop app.
//!
//! Resolution precedence:
//! 1. explicit `--assets-dir <dir>` (CLI)
//! 2. `VITAGENE_ASSETS_DIR` (or `VITAGENE_ASSETS`) environment variable
//! 3. directories next to the executable / install root:
//!    `<exe-dir>`, `<exe-dir>/assets`, `<exe-dir>/..`,
//!    `<exe-dir>/../share/vitagene` (iterating those roots and each
//!    `<root>/assets` and `<root>` candidates)
//! 4. embedded reference genomes (`G0`/`G1`/`G2` and the full reference set)
//!    and embedded base scenarios.
//!
//! Explicit CLI paths (for `--genome` / `--scenario`) are still resolved
//! relative to the current working directory first; relative paths inside a
//! scenario file (including its `genome` / `founder_roster` entries) are
//! resolved from the scenario file's directory.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// Primary environment variable for an explicit assets root.
pub const ASSETS_DIR_ENV: &str = "VITAGENE_ASSETS_DIR";
/// Short alias accepted for the assets root environment variable.
pub const ASSETS_DIR_ENV_ALIAS: &str = "VITAGENE_ASSETS";
/// Repository-relative default founder genome.
pub const DEFAULT_GENOME_REL: &str = "genomes/reference/g0_phototroph.asm";
/// Repository-relative reference genome directory.
pub const GENOME_DIR_REL: &str = "genomes/reference";
/// Repository-relative scenarios directory.
pub const SCENARIO_DIR_REL: &str = "scenarios";

/// One embedded text asset and its canonical repository-relative path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedAsset {
    pub relative_path: &'static str,
    pub source: &'static str,
}

/// Reference genomes embedded into the binary (all reference assemblies,
/// including the mandatory G0/G1/G2 trio).
pub const EMBEDDED_GENOMES: &[EmbeddedAsset] = &[
    EmbeddedAsset {
        relative_path: "genomes/traits/night_keeper.asm",
        source: include_str!("../../../assets/genomes/traits/night_keeper.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/traits/night_blind.asm",
        source: include_str!("../../../assets/genomes/traits/night_blind.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/traits/resting_fin.asm",
        source: include_str!("../../../assets/genomes/traits/resting_fin.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/traits/restless_fin.asm",
        source: include_str!("../../../assets/genomes/traits/restless_fin.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/traits/patcher.asm",
        source: include_str!("../../../assets/genomes/traits/patcher.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/traits/brittle.asm",
        source: include_str!("../../../assets/genomes/traits/brittle.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/navigation/pathfinder.asm",
        source: include_str!("../../../assets/genomes/navigation/pathfinder.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/navigation/reef_scout.asm",
        source: include_str!("../../../assets/genomes/navigation/reef_scout.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/navigation/wake_follower.asm",
        source: include_str!("../../../assets/genomes/navigation/wake_follower.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g0_phototroph.asm",
        source: include_str!("../../../assets/genomes/reference/g0_phototroph.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g1_dark_response.asm",
        source: include_str!("../../../assets/genomes/reference/g1_dark_response.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g2_detritivore.asm",
        source: include_str!("../../../assets/genomes/reference/g2_detritivore.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g3_sunseed.asm",
        source: include_str!("../../../assets/genomes/reference/g3_sunseed.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g4_drifter.asm",
        source: include_str!("../../../assets/genomes/reference/g4_drifter.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g5_skittish.asm",
        source: include_str!("../../../assets/genomes/reference/g5_skittish.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g6_filament.asm",
        source: include_str!("../../../assets/genomes/reference/g6_filament.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g7_rosette.asm",
        source: include_str!("../../../assets/genomes/reference/g7_rosette.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g8_recycler.asm",
        source: include_str!("../../../assets/genomes/reference/g8_recycler.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g9_reservoir.asm",
        source: include_str!("../../../assets/genomes/reference/g9_reservoir.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g10_stalker.asm",
        source: include_str!("../../../assets/genomes/reference/g10_stalker.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g11_ambush.asm",
        source: include_str!("../../../assets/genomes/reference/g11_ambush.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g12_lancer.asm",
        source: include_str!("../../../assets/genomes/reference/g12_lancer.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g13_reef.asm",
        source: include_str!("../../../assets/genomes/reference/g13_reef.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g14_tide.asm",
        source: include_str!("../../../assets/genomes/reference/g14_tide.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g15_siphon.asm",
        source: include_str!("../../../assets/genomes/reference/g15_siphon.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g16_family_hunter.asm",
        source: include_str!("../../../assets/genomes/reference/g16_family_hunter.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g17_swarm.asm",
        source: include_str!("../../../assets/genomes/reference/g17_swarm.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g18_mimic.asm",
        source: include_str!("../../../assets/genomes/reference/g18_mimic.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g19_needle.asm",
        source: include_str!("../../../assets/genomes/reference/g19_needle.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g20_ember.asm",
        source: include_str!("../../../assets/genomes/reference/g20_ember.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g21_sail.asm",
        source: include_str!("../../../assets/genomes/reference/g21_sail.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g22_skimmer.asm",
        source: include_str!("../../../assets/genomes/reference/g22_skimmer.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g23_meadow.asm",
        source: include_str!("../../../assets/genomes/reference/g23_meadow.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g24_bough.asm",
        source: include_str!("../../../assets/genomes/reference/g24_bough.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g25_grazer.asm",
        source: include_str!("../../../assets/genomes/reference/g25_grazer.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/sail_guard.asm",
        source: include_str!("../../../assets/genomes/defense/sail_guard.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/skimmer_guard.asm",
        source: include_str!("../../../assets/genomes/defense/skimmer_guard.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/ink_sail.asm",
        source: include_str!("../../../assets/genomes/defense/ink_sail.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/mantle.asm",
        source: include_str!("../../../assets/genomes/defense/mantle.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/filter.asm",
        source: include_str!("../../../assets/genomes/defense/filter.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/alert_sail.asm",
        source: include_str!("../../../assets/genomes/defense/alert_sail.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/armored_filter.asm",
        source: include_str!("../../../assets/genomes/defense/armored_filter.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/toxin_bloom.asm",
        source: include_str!("../../../assets/genomes/defense/toxin_bloom.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/dawn_spore.asm",
        source: include_str!("../../../assets/genomes/defense/dawn_spore.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/defense/reclaim_sail.asm",
        source: include_str!("../../../assets/genomes/defense/reclaim_sail.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g26_corona.asm",
        source: include_str!("../../../assets/genomes/reference/g26_corona.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g27_mantle.asm",
        source: include_str!("../../../assets/genomes/reference/g27_mantle.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g28_suture.asm",
        source: include_str!("../../../assets/genomes/reference/g28_suture.asm"),
    },
    EmbeddedAsset {
        relative_path: "genomes/reference/g29_pulse.asm",
        source: include_str!("../../../assets/genomes/reference/g29_pulse.asm"),
    },
];

/// Base scenarios embedded into the binary (all shipped scenario fixtures).
pub const EMBEDDED_SCENARIOS: &[EmbeddedAsset] = &[
    EmbeddedAsset {
        relative_path: "scenarios/living_straits.json",
        source: include_str!("../../../assets/scenarios/living_straits.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/reef_contact.json",
        source: include_str!("../../../assets/scenarios/reef_contact.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/toxin_bloom.json",
        source: include_str!("../../../assets/scenarios/toxin_bloom.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/dark_starvation.json",
        source: include_str!("../../../assets/scenarios/dark_starvation.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/desktop_living.json",
        source: include_str!("../../../assets/scenarios/desktop_living.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/open_lagoon.json",
        source: include_str!("../../../assets/scenarios/open_lagoon.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/guarded_lagoon.json",
        source: include_str!("../../../assets/scenarios/guarded_lagoon.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/filter_bay.json",
        source: include_str!("../../../assets/scenarios/filter_bay.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/filter_garden.json",
        source: include_str!("../../../assets/scenarios/filter_garden.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/sunlit_refuge.json",
        source: include_str!("../../../assets/scenarios/sunlit_refuge.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/tidal_archipelago.json",
        source: include_str!("../../../assets/scenarios/tidal_archipelago.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/breathing_lagoon.json",
        source: include_str!("../../../assets/scenarios/breathing_lagoon.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/solar_corona.json",
        source: include_str!("../../../assets/scenarios/solar_corona.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/living_corona.json",
        source: include_str!("../../../assets/scenarios/living_corona.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/mending_corona.json",
        source: include_str!("../../../assets/scenarios/mending_corona.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/pulse_corona.json",
        source: include_str!("../../../assets/scenarios/pulse_corona.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/genesis_phototroph.json",
        source: include_str!("../../../assets/scenarios/genesis_phototroph.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s1_light_gradient.json",
        source: include_str!("../../../assets/scenarios/s1_light_gradient.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s1_light_gradient_g1.json",
        source: include_str!("../../../assets/scenarios/s1_light_gradient_g1.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s2_patchy_nutrients.json",
        source: include_str!("../../../assets/scenarios/s2_patchy_nutrients.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s2_uniform_control.json",
        source: include_str!("../../../assets/scenarios/s2_uniform_control.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s3_periodic_stress.json",
        source: include_str!("../../../assets/scenarios/s3_periodic_stress.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s4_predation_detritus.json",
        source: include_str!("../../../assets/scenarios/s4_predation_detritus.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s5_parasitism_transfer.json",
        source: include_str!("../../../assets/scenarios/s5_parasitism_transfer.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s6_mutualism_crossfeeding.json",
        source: include_str!("../../../assets/scenarios/s6_mutualism_crossfeeding.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s7_toxin_inhibition.json",
        source: include_str!("../../../assets/scenarios/s7_toxin_inhibition.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s8_seasonal_closed_cycle.json",
        source: include_str!("../../../assets/scenarios/s8_seasonal_closed_cycle.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s9_family_predation.json",
        source: include_str!("../../../assets/scenarios/s9_family_predation.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s10_swarm_cohesion.json",
        source: include_str!("../../../assets/scenarios/s10_swarm_cohesion.json"),
    },
    EmbeddedAsset {
        relative_path: "scenarios/s11_green_beard.json",
        source: include_str!("../../../assets/scenarios/s11_green_beard.json"),
    },
];

/// Where a resolved asset came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetOrigin {
    File(PathBuf),
    Embedded(&'static str),
}

/// A resolved genome source ready for the assembler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedAsset {
    /// Stable label written to output/manifests.
    pub label: String,
    /// Genome assembly text.
    pub source: String,
    /// Whether the bytes came from disk or the embedded table.
    pub origin: AssetOrigin,
}

/// A resolved scenario source plus its filesystem directory (if any).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedScenario {
    pub label: String,
    pub source: String,
    pub dir: Option<PathBuf>,
    pub origin: AssetOrigin,
}

/// Structured asset lookup error listing every searched path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetError {
    pub kind: &'static str,
    pub requested: String,
    pub searched: Vec<PathBuf>,
    pub embedded: Vec<&'static str>,
}

impl fmt::Display for AssetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "{} `{}` not found; searched paths:",
            self.kind, self.requested
        )?;
        if self.searched.is_empty() {
            writeln!(formatter, "  - (no filesystem candidates)")?;
        } else {
            for path in &self.searched {
                writeln!(formatter, "  - {}", path.display())?;
            }
        }
        if !self.embedded.is_empty() {
            write!(
                formatter,
                "embedded {}: {}",
                self.kind,
                self.embedded.join(", ")
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for AssetError {}

/// Asset resolver with explicit filesystem roots and embedded fallback.
#[derive(Debug, Clone)]
pub struct AssetResolver {
    roots: Vec<PathBuf>,
    cwd: PathBuf,
}

fn path_from_non_empty(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

impl AssetResolver {
    /// Builds a resolver from CLI/env/exe context at runtime.
    pub fn from_env(cli_assets_dir: Option<&str>) -> Self {
        let cli = cli_assets_dir
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from);
        let env = path_from_non_empty(std::env::var_os(ASSETS_DIR_ENV))
            .or_else(|| path_from_non_empty(std::env::var_os(ASSETS_DIR_ENV_ALIAS)));
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::new(cli, env, exe_dir, cwd)
    }

    /// Explicit paths and installed data take precedence over a source checkout.
    pub fn new(
        explicit: Option<PathBuf>,
        env: Option<PathBuf>,
        exe_dir: Option<PathBuf>,
        cwd: PathBuf,
    ) -> Self {
        let mut roots = Vec::new();
        if let Some(dir) = explicit {
            push_root(&mut roots, dir.join("assets"));
            push_root(&mut roots, dir);
        }
        if let Some(dir) = env {
            push_root(&mut roots, dir.join("assets"));
            push_root(&mut roots, dir);
        }
        if let Some(exe) = exe_dir {
            let mut install_roots = Vec::new();
            install_roots.push(exe.clone());
            push_root(&mut install_roots, exe.join("assets"));
            if let Some(parent) = exe.parent() {
                install_roots.push(parent.to_path_buf());
                push_root(&mut install_roots, parent.join("assets"));
                push_root(&mut install_roots, parent.join("share").join("vitagene"));
            }
            for root in install_roots {
                push_root(&mut roots, root.clone());
                push_root(&mut roots, root.join("assets"));
            }
            // Cargo places binaries under <workspace>/target/<profile>.
            if let Some(target) = exe.parent()
                && target.ends_with("target")
                && let Some(workspace) = target.parent()
            {
                push_workspace_assets(&mut roots, workspace);
            }
        }
        push_workspace_assets(&mut roots, &cwd);
        Self { roots, cwd }
    }

    /// Filesystem roots in search order (for diagnostics/tests).
    #[allow(dead_code)]
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Resolves a genome requested from the CLI (`--genome`). `None` uses the
    /// default G0 reference genome.
    pub fn resolve_cli_genome(&self, requested: Option<&str>) -> Result<LoadedAsset, AssetError> {
        let (target, explicit) = match requested {
            Some(value) => (value, true),
            None => (DEFAULT_GENOME_REL, false),
        };
        self.resolve_genome(target, None, explicit)
    }

    /// Default G0 genome through the resolver chain.
    pub fn default_genome(&self) -> Result<LoadedAsset, AssetError> {
        self.resolve_genome(DEFAULT_GENOME_REL, None, false)
    }

    /// Resolves a scenario-declared genome relative to the scenario directory
    /// first, then through the asset roots and embedded genomes.
    pub fn resolve_scenario_genome(
        &self,
        requested: &str,
        scenario_dir: Option<&Path>,
    ) -> Result<LoadedAsset, AssetError> {
        self.resolve_genome(requested, scenario_dir, false)
    }

    fn resolve_genome(
        &self,
        requested: &str,
        scenario_dir: Option<&Path>,
        cwd_relative: bool,
    ) -> Result<LoadedAsset, AssetError> {
        let requested_path = Path::new(requested);
        let mut searched = Vec::new();
        if requested_path.is_absolute() {
            searched.push(requested_path.to_path_buf());
            if let Some(loaded) = try_load_genome_file(requested_path, requested) {
                return Ok(loaded);
            }
            return Err(AssetError {
                kind: "genome",
                requested: requested.to_owned(),
                searched,
                embedded: embedded_names(EMBEDDED_GENOMES),
            });
        }
        if let Some(dir) = scenario_dir {
            // Relative scenario labels are part of cross-platform run manifests.
            let logical = dir.join(requested_path);
            let mut label = logical.display().to_string();
            if cfg!(windows) && logical.is_relative() {
                label = label.replace('\\', "/");
            }
            let candidate = self.cwd.join(logical);
            searched.push(candidate.clone());
            if let Some(loaded) = try_load_genome_file(&candidate, &label) {
                return Ok(loaded);
            }
        }
        if cwd_relative {
            let candidate = self.cwd.join(requested_path);
            searched.push(candidate.clone());
            if let Some(loaded) = try_load_genome_file(&candidate, requested) {
                return Ok(loaded);
            }
        }
        let file_name = requested_path.file_name();
        for root in &self.roots {
            let direct = root.join(requested_path);
            searched.push(direct.clone());
            if let Some(loaded) = try_load_genome_file(&direct, &direct.display().to_string()) {
                return Ok(loaded);
            }
            if let Some(name) = file_name {
                let in_genome_dir = root.join(GENOME_DIR_REL).join(name);
                if in_genome_dir != direct {
                    searched.push(in_genome_dir.clone());
                    if let Some(loaded) =
                        try_load_genome_file(&in_genome_dir, &in_genome_dir.display().to_string())
                    {
                        return Ok(loaded);
                    }
                }
            }
        }
        if let Some(asset) = find_embedded(EMBEDDED_GENOMES, requested) {
            return Ok(LoadedAsset {
                label: asset.relative_path.to_owned(),
                source: asset.source.to_owned(),
                origin: AssetOrigin::Embedded(asset.relative_path),
            });
        }
        Err(AssetError {
            kind: "genome",
            requested: requested.to_owned(),
            searched,
            embedded: embedded_names(EMBEDDED_GENOMES),
        })
    }

    /// Resolves and reads a scenario file (explicit path, asset root or
    /// embedded fixture). Relative paths inside the scenario are relative to
    /// the returned `dir` when the scenario came from disk.
    pub fn load_scenario(&self, requested: &str) -> Result<LoadedScenario, AssetError> {
        let requested_path = Path::new(requested);
        let mut searched = Vec::new();
        if requested_path.is_absolute() {
            searched.push(requested_path.to_path_buf());
            if requested_path.is_file() {
                return read_scenario_file(requested_path, requested_path, requested);
            }
            return Err(AssetError {
                kind: "scenario",
                requested: requested.to_owned(),
                searched,
                embedded: embedded_names(EMBEDDED_SCENARIOS),
            });
        }
        let variants = scenario_variants(requested);
        let cwd_candidate = self.cwd.join(requested_path);
        searched.push(cwd_candidate.clone());
        if cwd_candidate.is_file() {
            // Keep the caller's relative path for labels/directories so
            // manifests remain portable across machines and platforms.
            return read_scenario_file(&cwd_candidate, requested_path, requested);
        }
        for variant in &variants {
            let candidate = self.cwd.join(variant);
            if candidate != cwd_candidate {
                searched.push(candidate.clone());
                if candidate.is_file() {
                    return read_scenario_file(&candidate, Path::new(variant), requested);
                }
            }
        }
        for root in &self.roots {
            for variant in &variants {
                for candidate in [
                    root.join(variant),
                    root.join(SCENARIO_DIR_REL).join(variant),
                ] {
                    if !searched.contains(&candidate) {
                        searched.push(candidate.clone());
                    }
                    if candidate.is_file() {
                        return read_scenario_file(&candidate, &candidate, requested);
                    }
                }
            }
        }
        if let Some(asset) = find_embedded(EMBEDDED_SCENARIOS, requested) {
            return Ok(LoadedScenario {
                label: asset.relative_path.to_owned(),
                source: asset.source.to_owned(),
                dir: None,
                origin: AssetOrigin::Embedded(asset.relative_path),
            });
        }
        Err(AssetError {
            kind: "scenario",
            requested: requested.to_owned(),
            searched,
            embedded: embedded_names(EMBEDDED_SCENARIOS),
        })
    }
}

fn try_load_genome_file(path: &Path, label: &str) -> Option<LoadedAsset> {
    std::fs::read_to_string(path)
        .ok()
        .map(|source| LoadedAsset {
            label: label.to_owned(),
            source,
            origin: AssetOrigin::File(path.to_path_buf()),
        })
}

fn push_workspace_assets(roots: &mut Vec<PathBuf>, workspace: &Path) {
    if workspace.join("Cargo.toml").is_file() && workspace.join("rust-toolchain.toml").is_file() {
        push_root(roots, workspace.join("assets"));
    }
}

fn push_root(roots: &mut Vec<PathBuf>, root: PathBuf) {
    if root.as_os_str().is_empty() || roots.contains(&root) {
        return;
    }
    roots.push(root);
}

fn read_scenario_file(
    file_path: &Path,
    logical_path: &Path,
    requested: &str,
) -> Result<LoadedScenario, AssetError> {
    match std::fs::read_to_string(file_path) {
        Ok(source) => Ok(LoadedScenario {
            label: logical_path.display().to_string(),
            source,
            dir: logical_path.parent().map(Path::to_path_buf),
            origin: AssetOrigin::File(file_path.to_path_buf()),
        }),
        Err(_) => Err(AssetError {
            kind: "scenario",
            requested: requested.to_owned(),
            searched: vec![file_path.to_path_buf()],
            embedded: embedded_names(EMBEDDED_SCENARIOS),
        }),
    }
}

fn scenario_variants(requested: &str) -> Vec<String> {
    let mut variants = vec![requested.to_owned()];
    if Path::new(requested).extension().is_none() {
        variants.push(format!("{requested}.json"));
    }
    variants
}

fn normalize_requested(requested: &str) -> String {
    let normalized = requested.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    trimmed.to_owned()
}

fn find_embedded<'a>(assets: &'a [EmbeddedAsset], requested: &str) -> Option<&'a EmbeddedAsset> {
    let normalized = normalize_requested(requested);
    let with_extension = if Path::new(&normalized).extension().is_none() {
        Some(format!("{normalized}.json"))
    } else {
        None
    };
    let variants: Vec<&str> = with_extension
        .as_deref()
        .into_iter()
        .chain(std::iter::once(normalized.as_str()))
        .collect();
    assets.iter().find(|asset| {
        let asset_name = Path::new(asset.relative_path)
            .file_name()
            .and_then(|name| name.to_str());
        variants.iter().any(|variant| {
            let variant_name = Path::new(variant)
                .file_name()
                .and_then(|name| name.to_str());
            asset.relative_path == *variant
                || (asset_name.is_some() && variant_name.is_some() && asset_name == variant_name)
        })
    })
}

fn embedded_names(assets: &[EmbeddedAsset]) -> Vec<&'static str> {
    assets
        .iter()
        .filter_map(|asset| {
            Path::new(asset.relative_path)
                .file_name()
                .and_then(|name| name.to_str())
        })
        .collect()
}

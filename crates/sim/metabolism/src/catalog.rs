//! Data-driven reaction catalog, validation, and lookups.
//!
//! Catalog v1 contains the nine reactions (IDs 0–8) from ADR-0009 /
//! `big_research` §02.4. Reactions are pure data; the engine in
//! [`crate::engine`] interprets them.
//!
//! # v1 site resolution (resolves big_research storage ambiguity)
//!
//! * Photosynthesis (0) consumes `N` from the cell pool first, then from the
//!   local nutrient field, and produces `F` in the cell.
//! * Digestion (2) consumes `D` from the cell pool first, then from local
//!   detritus, and deposits `N` into the local nutrient field.
//! * Respiration (1), detoxification (6), and biomass catabolism (8) produce
//!   `N` into the cell `N` pool (capacity 16q).
//! * Decomposition (7) is environment-only (`cell_executable == false`) and is
//!   never executed by cell metabolism; requests are rejected with
//!   `UnsupportedReaction(7)`.
//! * Cell `D` storage exists for uniformity (capacity 16q default) so
//!   `ABSORB` + `CONVERT` can also digest previously absorbed detritus.

use std::sync::{Arc, LazyLock};

use vitagene_cell::units::{Q_RAW, U_RAW};

use crate::config::MetabolismConfig;
use crate::error::MetabolicError;
use crate::resource::ResourceKind;

/// Stable v1 reaction ids.
pub const REACTION_PHOTOSYNTHESIS: u8 = 0;
/// Stable v1 reaction id for respiration.
pub const REACTION_RESPIRATION: u8 = 1;
/// Stable v1 reaction id for digestion.
pub const REACTION_DIGESTION: u8 = 2;
/// Stable v1 reaction id for biomass synthesis.
pub const REACTION_BIOMASS_SYNTHESIS: u8 = 3;
/// Stable v1 reaction id for membrane synthesis.
pub const REACTION_MEMBRANE_SYNTHESIS: u8 = 4;
/// Stable v1 reaction id for toxin synthesis.
pub const REACTION_TOXIN_SYNTHESIS: u8 = 5;
/// Stable v1 reaction id for detoxification.
pub const REACTION_DETOXIFICATION: u8 = 6;
/// Stable v1 reaction id for environmental decomposition.
pub const REACTION_DECOMPOSITION: u8 = 7;
/// Stable v1 reaction id for biomass catabolism.
pub const REACTION_BIOMASS_CATABOLISM: u8 = 8;

/// Canonical v1 execution order within one metabolic tick (reaction 7 is an
/// environment process and is not cell-executable).
pub const DEFAULT_V1_EXECUTION_ORDER: [u8; 8] = [0, 2, 1, 3, 4, 5, 6, 8];

/// Where a stoichiometric term lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowSite {
    /// Cell-internal resource pool.
    Cell,
    /// Local environment pool (field nutrients, detritus, toxins, ...).
    Local,
    /// Input-only site: consume cell pool first, remainder from local
    /// environment. Deterministic and data-driven.
    CellOrLocal,
}

impl FlowSite {
    /// Returns `true` when this site is valid for outputs.
    pub const fn is_valid_output(self) -> bool {
        matches!(self, FlowSite::Cell | FlowSite::Local)
    }
}

/// One stoichiometric term of a reaction for a single quantum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoichTerm {
    /// Resource kind.
    pub resource: ResourceKind,
    /// Raw matter consumed/produced per quantum (v1: `1q = Q_RAW`).
    pub raw_per_quantum: i64,
    /// Cell or local environment site.
    pub site: FlowSite,
}

impl StoichTerm {
    /// Creates a term with an explicit raw amount.
    pub const fn new(resource: ResourceKind, raw_per_quantum: i64, site: FlowSite) -> Self {
        Self {
            resource,
            raw_per_quantum,
            site,
        }
    }

    /// Creates a one-quantum (`1q`) term.
    pub const fn quantum(resource: ResourceKind, site: FlowSite) -> Self {
        Self::new(resource, Q_RAW, site)
    }
}

/// Data-driven definition of one reaction.
///
/// Energy fields are raw Q16.16 energy (`1u = 256 raw`). `energy_delta_raw` is
/// the signed change of the cell's free energy (`E`); `external_energy_raw`
/// is external energy input (light, must be `>= 0`); `heat_raw` is
/// irreversibly dissipated energy (must be `>= 0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionDef {
    /// Stable numeric reaction id.
    pub id: u8,
    /// Human-readable identifier.
    pub name: String,
    /// Inputs per quantum.
    pub inputs: Vec<StoichTerm>,
    /// Outputs per quantum.
    pub outputs: Vec<StoichTerm>,
    /// Signed free-energy change of the cell per quantum (raw Q16.16).
    pub energy_delta_raw: i64,
    /// External energy input per quantum (raw Q16.16, must be >= 0).
    pub external_energy_raw: i64,
    /// Heat produced per quantum (raw Q16.16, must be >= 0).
    pub heat_raw: i64,
    /// `true` if cells may execute this reaction; reaction 7 is environment-only.
    pub cell_executable: bool,
}

impl ReactionDef {
    /// Builds a definition from `u`-denominated energy values.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u8,
        name: impl Into<String>,
        inputs: Vec<StoichTerm>,
        outputs: Vec<StoichTerm>,
        energy_delta_u: i64,
        external_energy_u: i64,
        heat_u: i64,
        cell_executable: bool,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            inputs,
            outputs,
            energy_delta_raw: energy_delta_u.saturating_mul(U_RAW),
            external_energy_raw: external_energy_u.saturating_mul(U_RAW),
            heat_raw: heat_u.saturating_mul(U_RAW),
            cell_executable,
        }
    }

    /// Sum of input matter raw amounts per quantum.
    pub fn input_matter_raw(&self) -> i64 {
        self.inputs.iter().map(|term| term.raw_per_quantum).sum()
    }

    /// Sum of output matter raw amounts per quantum.
    pub fn output_matter_raw(&self) -> i64 {
        self.outputs.iter().map(|term| term.raw_per_quantum).sum()
    }

    /// Chemical potential of inputs in raw energy.
    pub fn input_potential_raw(&self) -> i64 {
        self.inputs
            .iter()
            .map(|term| term.resource.potential_raw(term.raw_per_quantum))
            .sum()
    }

    /// Chemical potential of outputs in raw energy.
    pub fn output_potential_raw(&self) -> i64 {
        self.outputs
            .iter()
            .map(|term| term.resource.potential_raw(term.raw_per_quantum))
            .sum()
    }

    /// Left side of the energy balance: `sum(P_in) + E_ext`.
    pub fn energy_lhs_raw(&self) -> i64 {
        self.input_potential_raw() + self.external_energy_raw
    }

    /// Right side of the energy balance: `sum(P_out) + delta E + H`.
    pub fn energy_rhs_raw(&self) -> i64 {
        self.output_potential_raw() + self.energy_delta_raw + self.heat_raw
    }

    /// Validates matter balance, potential balance, non-negativity, quantum
    /// size, output sites, and output/energy capacities.
    pub fn validate(&self, config: &MetabolismConfig) -> Result<(), ReactionValidationError> {
        if self.inputs.is_empty() {
            return Err(ReactionValidationError::NoInputs);
        }
        if self.outputs.is_empty() {
            return Err(ReactionValidationError::NoOutputs);
        }
        for (index, term) in self.inputs.iter().enumerate() {
            if term.raw_per_quantum <= 0 {
                return Err(ReactionValidationError::NonPositiveTerm {
                    resource: term.resource,
                    raw_per_quantum: term.raw_per_quantum,
                });
            }
            if self.inputs[..index]
                .iter()
                .any(|prior| prior.resource == term.resource)
            {
                return Err(ReactionValidationError::DuplicateInput {
                    resource: term.resource,
                });
            }
        }
        for (index, term) in self.outputs.iter().enumerate() {
            if term.raw_per_quantum <= 0 {
                return Err(ReactionValidationError::NonPositiveTerm {
                    resource: term.resource,
                    raw_per_quantum: term.raw_per_quantum,
                });
            }
            if !term.site.is_valid_output() {
                return Err(ReactionValidationError::InvalidOutputSite {
                    resource: term.resource,
                });
            }
            if self.outputs[..index]
                .iter()
                .any(|prior| prior.resource == term.resource)
            {
                return Err(ReactionValidationError::DuplicateOutput {
                    resource: term.resource,
                });
            }
        }

        let input_matter = self.input_matter_raw();
        let output_matter = self.output_matter_raw();
        if input_matter != output_matter {
            return Err(ReactionValidationError::MatterImbalanced {
                input_raw: input_matter,
                output_raw: output_matter,
            });
        }
        if input_matter != Q_RAW {
            return Err(ReactionValidationError::MatterNotOneQuantum {
                input_raw: input_matter,
                output_raw: output_matter,
            });
        }

        if self.external_energy_raw < 0 {
            return Err(ReactionValidationError::NegativeExternalEnergy {
                external_energy_raw: self.external_energy_raw,
            });
        }
        if self.heat_raw < 0 {
            return Err(ReactionValidationError::NegativeHeat {
                heat_raw: self.heat_raw,
            });
        }
        let lhs = self.energy_lhs_raw();
        let rhs = self.energy_rhs_raw();
        if lhs != rhs {
            return Err(ReactionValidationError::EnergyImbalanced {
                lhs_raw: lhs,
                rhs_raw: rhs,
            });
        }

        if config.max_energy_raw <= 0 {
            return Err(ReactionValidationError::NonPositiveEnergyCapacity {
                capacity_raw: config.max_energy_raw,
            });
        }
        if self.energy_delta_raw > config.max_energy_raw {
            return Err(ReactionValidationError::EnergyDeltaExceedsCapacity {
                energy_delta_raw: self.energy_delta_raw,
                capacity_raw: config.max_energy_raw,
            });
        }
        if self.energy_delta_raw < 0 && -self.energy_delta_raw > config.max_energy_raw {
            return Err(ReactionValidationError::EnergyCostExceedsCapacity {
                energy_cost_raw: -self.energy_delta_raw,
                capacity_raw: config.max_energy_raw,
            });
        }
        for term in &self.outputs {
            if term.site == FlowSite::Cell {
                let capacity = config.capacity_raw(term.resource);
                if capacity <= 0 {
                    return Err(ReactionValidationError::NonPositiveCapacity {
                        resource: term.resource,
                        capacity_raw: capacity,
                    });
                }
                if capacity < term.raw_per_quantum {
                    return Err(ReactionValidationError::CapacityTooSmall {
                        resource: term.resource,
                        capacity_raw: capacity,
                        required_raw: term.raw_per_quantum,
                    });
                }
            }
        }
        Ok(())
    }
}

/// Reason a reaction definition failed validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReactionValidationError {
    /// Reaction has no inputs.
    #[error("reaction has no inputs")]
    NoInputs,
    /// Reaction has no outputs.
    #[error("reaction has no outputs")]
    NoOutputs,
    /// A stoichiometric term amount is not positive.
    #[error("non-positive term for {resource}: {raw_per_quantum} raw")]
    NonPositiveTerm {
        /// Resource of the bad term.
        resource: ResourceKind,
        /// Invalid amount.
        raw_per_quantum: i64,
    },
    /// The same resource appears twice on the input side.
    #[error("duplicate input resource {resource}")]
    DuplicateInput {
        /// Duplicated resource.
        resource: ResourceKind,
    },
    /// The same resource appears twice on the output side.
    #[error("duplicate output resource {resource}")]
    DuplicateOutput {
        /// Duplicated resource.
        resource: ResourceKind,
    },
    /// Output sites cannot be `CellOrLocal`.
    #[error("invalid output site for {resource}")]
    InvalidOutputSite {
        /// Resource with the invalid site.
        resource: ResourceKind,
    },
    /// Input and output matter do not balance.
    #[error("matter imbalanced: input {input_raw} raw, output {output_raw} raw")]
    MatterImbalanced {
        /// Input matter raw.
        input_raw: i64,
        /// Output matter raw.
        output_raw: i64,
    },
    /// v1 reactions must be exactly `1q -> 1q`.
    #[error("matter must be 1q -> 1q, got input {input_raw} raw, output {output_raw} raw")]
    MatterNotOneQuantum {
        /// Input matter raw.
        input_raw: i64,
        /// Output matter raw.
        output_raw: i64,
    },
    /// External energy input was negative.
    #[error("external energy must be non-negative, got {external_energy_raw} raw")]
    NegativeExternalEnergy {
        /// Invalid external energy value.
        external_energy_raw: i64,
    },
    /// Heat was negative.
    #[error("heat must be non-negative, got {heat_raw} raw")]
    NegativeHeat {
        /// Invalid heat value.
        heat_raw: i64,
    },
    /// Potential balance does not close.
    #[error("energy imbalanced: lhs {lhs_raw} raw, rhs {rhs_raw} raw")]
    EnergyImbalanced {
        /// `sum(P_in) + E_ext`.
        lhs_raw: i64,
        /// `sum(P_out) + delta E + H`.
        rhs_raw: i64,
    },
    /// Output resource has no positive capacity in the config.
    #[error("capacity for output {resource} is non-positive: {capacity_raw} raw")]
    NonPositiveCapacity {
        /// Output resource.
        resource: ResourceKind,
        /// Configured capacity.
        capacity_raw: i64,
    },
    /// Output capacity is smaller than one quantum of the reaction.
    #[error(
        "capacity for output {resource} too small: capacity {capacity_raw} raw, need {required_raw} raw"
    )]
    CapacityTooSmall {
        /// Output resource.
        resource: ResourceKind,
        /// Configured capacity.
        capacity_raw: i64,
        /// Amount produced per quantum.
        required_raw: i64,
    },
    /// Energy capacity is non-positive.
    #[error("energy capacity is non-positive: {capacity_raw} raw")]
    NonPositiveEnergyCapacity {
        /// Configured energy capacity.
        capacity_raw: i64,
    },
    /// Positive energy delta exceeds energy capacity.
    #[error("energy gain {energy_delta_raw} raw exceeds energy capacity {capacity_raw} raw")]
    EnergyDeltaExceedsCapacity {
        /// Energy gain per quantum.
        energy_delta_raw: i64,
        /// Configured energy capacity.
        capacity_raw: i64,
    },
    /// Energy cost exceeds energy capacity (reaction can never run).
    #[error("energy cost {energy_cost_raw} raw exceeds energy capacity {capacity_raw} raw")]
    EnergyCostExceedsCapacity {
        /// Required energy.
        energy_cost_raw: i64,
        /// Configured energy capacity.
        capacity_raw: i64,
    },
}

/// Catalog loading/validation error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    /// Two reactions share an id.
    #[error("duplicate reaction id {0}")]
    DuplicateReactionId(u8),
    /// A reaction definition failed validation.
    #[error("reaction {id}: {error}")]
    InvalidReaction {
        /// Reaction id.
        id: u8,
        /// Detailed validation error.
        error: ReactionValidationError,
    },
    /// Execution order references an unknown reaction.
    #[error("execution order references unknown reaction {0}")]
    UnknownOrderReaction(u8),
    /// Execution order contains a duplicate id.
    #[error("execution order contains duplicate reaction {0}")]
    DuplicateOrderReaction(u8),
    /// Execution order contains a non-cell-executable reaction.
    #[error("execution order contains non-cell reaction {0}")]
    NonCellReactionInOrder(u8),
    /// A cell-executable reaction is missing from execution order.
    #[error("execution order is missing cell reaction {0}")]
    MissingFromOrder(u8),
}

// Every u8 is a legal reaction ID. Keep absence and ambiguity distinct
// without reserving sentinel IDs or storing a full error in each slot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReactionMatch {
    Missing,
    Unique(u8),
    Ambiguous,
}

impl ReactionMatch {
    fn add(&mut self, id: u8) {
        *self = match *self {
            Self::Missing => Self::Unique(id),
            Self::Unique(_) | Self::Ambiguous => Self::Ambiguous,
        };
    }
}

#[derive(PartialEq, Eq)]
struct CatalogData {
    /// Sorted by ascending reaction id.
    reactions: Vec<ReactionDef>,
    execution_order: Vec<u8>,
    synthesis: [ReactionMatch; ResourceKind::COUNT],
    conversions: [[ReactionMatch; ResourceKind::COUNT]; ResourceKind::COUNT],
}

/// Validated, immutable reaction catalog. Worlds using the same default
/// catalog share its definitions and derived lookup tables.
#[derive(Clone, PartialEq, Eq)]
pub struct ReactionCatalog {
    data: Arc<CatalogData>,
}

impl std::fmt::Debug for ReactionCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReactionCatalog")
            .field("reactions", &self.data.reactions)
            .field("execution_order", &self.data.execution_order)
            .finish()
    }
}

impl ReactionCatalog {
    /// ADR-0064: conserve the potential of one X quantum as ATP-equivalent
    /// free energy and heat, using the existing oxygen-coupled reaction.
    pub fn toxin_respiration() -> Self {
        const HEAT_U: i64 = 8;
        static CATALOG: LazyLock<ReactionCatalog> = LazyLock::new(|| {
            let mut defs = default_v1_defs();
            let reaction = defs
                .iter_mut()
                .find(|r| r.id == REACTION_DETOXIFICATION)
                .unwrap();
            reaction.heat_raw = HEAT_U * U_RAW;
            reaction.energy_delta_raw = reaction.input_potential_raw()
                - reaction.output_potential_raw()
                - reaction.heat_raw;
            ReactionCatalog::from_defs(
                defs,
                DEFAULT_V1_EXECUTION_ORDER.to_vec(),
                &MetabolismConfig::default(),
            )
            .expect("toxin respiration must conserve energy")
        });
        CATALOG.clone()
    }

    /// Builds and validates a catalog from definitions and execution order.
    pub fn from_defs(
        mut reactions: Vec<ReactionDef>,
        execution_order: Vec<u8>,
        config: &MetabolismConfig,
    ) -> Result<Self, CatalogError> {
        reactions.sort_by_key(|reaction| reaction.id);
        validate_parts(&reactions, &execution_order, config)?;
        // Validation guarantees distinct resources on each side. Register
        // each product once per reaction, even for multi-input reactions.
        let mut synthesis = [ReactionMatch::Missing; ResourceKind::COUNT];
        let mut conversions = [[ReactionMatch::Missing; ResourceKind::COUNT]; ResourceKind::COUNT];
        for reaction in reactions.iter().filter(|r| r.cell_executable) {
            for output in &reaction.outputs {
                let to = output.resource.index();
                synthesis[to].add(reaction.id);
                for input in &reaction.inputs {
                    conversions[input.resource.index()][to].add(reaction.id);
                }
            }
        }
        Ok(Self {
            data: Arc::new(CatalogData {
                reactions,
                execution_order,
                synthesis,
                conversions,
            }),
        })
    }

    /// Returns the canonical v1 catalog (IDs 0–8, order `0,2,1,3,4,5,6,8`).
    ///
    /// The v1 data is statically known valid; the internal constructor is
    /// checked by tests.
    pub fn default_v1() -> Self {
        static DEFAULT: LazyLock<ReactionCatalog> = LazyLock::new(|| {
            ReactionCatalog::from_defs(
                default_v1_defs(),
                DEFAULT_V1_EXECUTION_ORDER.to_vec(),
                &MetabolismConfig::default(),
            )
            .expect("default v1 reaction catalog must be valid")
        });
        DEFAULT.clone()
    }

    /// Re-validates the catalog against configuration capacities.
    pub fn validate(&self, config: &MetabolismConfig) -> Result<(), CatalogError> {
        validate_parts(self.reactions(), self.execution_order(), config)
    }

    /// Reactions sorted by ascending id.
    pub fn reactions(&self) -> &[ReactionDef] {
        &self.data.reactions
    }

    /// Canonical execution order within a metabolic tick.
    pub fn execution_order(&self) -> &[u8] {
        &self.data.execution_order
    }

    /// Looks up a reaction by id.
    pub fn get(&self, id: u8) -> Option<&ReactionDef> {
        self.reactions()
            .binary_search_by_key(&id, |reaction| reaction.id)
            .ok()
            .map(|index| &self.data.reactions[index])
    }

    /// Iterates reactions in ascending id order.
    pub fn iter(&self) -> impl Iterator<Item = &ReactionDef> {
        self.reactions().iter()
    }

    /// Finds the unique cell-executable reaction converting `from` into `to`.
    #[inline]
    pub fn find_conversion(
        &self,
        from: ResourceKind,
        to: ResourceKind,
    ) -> Result<u8, MetabolicError> {
        match self.data.conversions[from.index()][to.index()] {
            ReactionMatch::Unique(id) => Ok(id),
            ReactionMatch::Missing => Err(MetabolicError::UnknownConversion { from, to }),
            ReactionMatch::Ambiguous => Err(MetabolicError::AmbiguousReaction {
                from: Some(from),
                to: Some(to),
                product: None,
            }),
        }
    }

    /// Finds the unique cell-executable reaction producing `product`.
    ///
    /// In v1 this maps `F -> 0` (photosynthesis, light-driven), `B -> 3`,
    /// `M -> 4`, `X -> 5`. `N` matches several catabolic reactions and is
    /// rejected as ambiguous; `D` is not produced and is rejected.
    #[inline]
    pub fn find_synthesis(&self, product: ResourceKind) -> Result<u8, MetabolicError> {
        match self.data.synthesis[product.index()] {
            ReactionMatch::Unique(id) => Ok(id),
            ReactionMatch::Missing => Err(MetabolicError::UnknownSynthesis { product }),
            ReactionMatch::Ambiguous => Err(MetabolicError::AmbiguousReaction {
                from: None,
                to: None,
                product: Some(product),
            }),
        }
    }
}

fn validate_parts(
    reactions: &[ReactionDef],
    execution_order: &[u8],
    config: &MetabolismConfig,
) -> Result<(), CatalogError> {
    for pair in reactions.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(CatalogError::DuplicateReactionId(pair[0].id));
        }
    }
    for reaction in reactions {
        reaction
            .validate(config)
            .map_err(|error| CatalogError::InvalidReaction {
                id: reaction.id,
                error,
            })?;
    }

    let mut seen: Vec<u8> = Vec::with_capacity(execution_order.len());
    for &id in execution_order {
        if seen.contains(&id) {
            return Err(CatalogError::DuplicateOrderReaction(id));
        }
        seen.push(id);
        let Some(reaction) = reactions.iter().find(|candidate| candidate.id == id) else {
            return Err(CatalogError::UnknownOrderReaction(id));
        };
        if !reaction.cell_executable {
            return Err(CatalogError::NonCellReactionInOrder(id));
        }
    }
    for reaction in reactions {
        if reaction.cell_executable && !execution_order.contains(&reaction.id) {
            return Err(CatalogError::MissingFromOrder(reaction.id));
        }
    }
    Ok(())
}

/// Returns fresh copies of the v1 reaction definitions (IDs 0–8).
pub fn default_v1_defs() -> Vec<ReactionDef> {
    use FlowSite::{Cell, CellOrLocal, Local};
    use ResourceKind::{Biomass, Detritus, Fuel, Membrane, Nutrients, Toxin};

    vec![
        ReactionDef::new(
            REACTION_PHOTOSYNTHESIS,
            "photosynthesis",
            vec![StoichTerm::quantum(Nutrients, CellOrLocal)],
            vec![StoichTerm::quantum(Fuel, Cell)],
            96,
            176,
            16,
            true,
        ),
        ReactionDef::new(
            REACTION_RESPIRATION,
            "respiration",
            vec![StoichTerm::quantum(Fuel, Cell)],
            vec![StoichTerm::quantum(Nutrients, Cell)],
            56,
            0,
            8,
            true,
        ),
        ReactionDef::new(
            REACTION_DIGESTION,
            "digestion",
            vec![StoichTerm::quantum(Detritus, CellOrLocal)],
            vec![StoichTerm::quantum(Nutrients, Local)],
            40,
            0,
            8,
            true,
        ),
        ReactionDef::new(
            REACTION_BIOMASS_SYNTHESIS,
            "biomass_synthesis",
            vec![StoichTerm::quantum(Fuel, Cell)],
            vec![StoichTerm::quantum(Biomass, Cell)],
            0,
            0,
            16,
            true,
        ),
        ReactionDef::new(
            REACTION_MEMBRANE_SYNTHESIS,
            "membrane_synthesis",
            vec![StoichTerm::quantum(Fuel, Cell)],
            vec![StoichTerm::quantum(Membrane, Cell)],
            0,
            0,
            16,
            true,
        ),
        ReactionDef::new(
            REACTION_TOXIN_SYNTHESIS,
            "toxin_synthesis",
            vec![StoichTerm::quantum(Fuel, Cell)],
            vec![StoichTerm::quantum(Toxin, Cell)],
            -8,
            0,
            40,
            true,
        ),
        ReactionDef::new(
            REACTION_DETOXIFICATION,
            "detoxification",
            vec![StoichTerm::quantum(Toxin, Cell)],
            vec![StoichTerm::quantum(Nutrients, Cell)],
            -8,
            0,
            40,
            true,
        ),
        ReactionDef::new(
            REACTION_DECOMPOSITION,
            "decomposition",
            vec![StoichTerm::quantum(Detritus, Local)],
            vec![StoichTerm::quantum(Nutrients, Local)],
            0,
            0,
            48,
            false,
        ),
        ReactionDef::new(
            REACTION_BIOMASS_CATABOLISM,
            "biomass_catabolism",
            vec![StoichTerm::quantum(Biomass, Cell)],
            vec![StoichTerm::quantum(Nutrients, Cell)],
            32,
            0,
            16,
            true,
        ),
    ]
}

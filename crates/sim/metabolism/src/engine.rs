//! Reaction execution engine, light accumulator, and typed intent resolution.
//!
//! # Typed intent mapping (ISA v1 has no `REACT` opcode)
//!
//! | Intent | Mapping |
//! | --- | --- |
//! | `Convert { from, to, amount }` | Finds the unique cell-executable reaction whose input resource is `from` and output resource is `to` (e.g. `N->F` = 0, `D->N` = 2, `F->N` = 1, `F->B` = 3, `F->M` = 4, `F->X` = 5, `X->N` = 6, `B->N` = 8) and executes exactly one 1q quantum. |
//! | `Synthesize { product, amount }` | Finds the unique cell-executable reaction producing `product` (`F->0`, `B->3`, `M->4`, `X->5`); `F` requires one light accumulator unit. Executes one 1q quantum. |
//! | `Absorb { channel, amount }` | Transfers up to `amount` from the local environment into the cell pool (`N` from the nutrient field, `F`/`D` from local organic/detritus, `X` from the local toxin field), bounded by local availability and cell capacity. Partial transfer is allowed. `B`/`M` cannot be absorbed. |
//!
//! For `Convert`/`Synthesize`, `amount` must be at least `1q` (`Q_RAW` raw);
//! at most one full quantum is executed per reaction kind per call, matching
//! the "max 1 full q per reaction kind per metabolic tick" rule. The scheduler
//! is responsible for requesting each reaction at most once per metabolic tick
//! when using [`apply_intent`] outside [`step_metabolism`]; [`step_metabolism`]
//! deduplicates requests and enforces the 1q cap itself.

use vitagene_cell::Cell;
use vitagene_cell::units::Q_RAW;
use vitagene_genevm::ActionIntent;

use crate::catalog::{FlowSite, ReactionCatalog, ReactionDef};
use crate::config::MetabolismConfig;
use crate::env::EnvironmentExchange;
use crate::error::{MetabolicError, StorageKind};
use crate::resource::ResourceKind;

/// Full light accumulator value (Q16.16 `1.0`).
pub const LIGHT_ACCUMULATOR_FULL_RAW: i32 = Q_RAW as i32;
/// Maximum matter moved by one reaction quantum (`1q`).
pub const REACTION_QUANTUM_RAW: i64 = Q_RAW;

/// Detailed effect of one executed reaction quantum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionEffect {
    /// Reaction id.
    pub reaction_id: u8,
    /// Reaction name from the catalog.
    pub reaction_name: String,
    /// Total matter input (= output) raw per quantum.
    pub quantum_raw: i64,
    /// Inputs taken from the cell pool (raw amount).
    pub cell_inputs: Vec<(ResourceKind, i64)>,
    /// Inputs taken from the local environment (raw amount).
    pub local_inputs: Vec<(ResourceKind, i64)>,
    /// Outputs added to the cell pool (raw amount).
    pub cell_outputs: Vec<(ResourceKind, i64)>,
    /// Outputs added to the local environment (raw amount).
    pub local_outputs: Vec<(ResourceKind, i64)>,
    /// Signed change of cell free energy (raw Q16.16).
    pub energy_delta_raw: i64,
    /// External energy input counted for the world energy ledger (raw).
    pub external_energy_raw: i64,
    /// Heat produced (raw Q16.16).
    pub heat_raw: i64,
    /// Light accumulator consumed (raw Q16.16, `1.0` for photosynthesis).
    pub light_consumed_raw: i32,
}

/// Effect returned by [`apply_intent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetabolicEffect {
    /// A reaction quantum executed.
    Reaction(ReactionEffect),
    /// An absorption transfer completed.
    Absorbed {
        /// Resource absorbed.
        resource: ResourceKind,
        /// Amount actually transferred (raw Q16.16 q).
        amount_raw: i64,
    },
}

/// Per-reaction outcome inside one metabolic tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReactionOutcome {
    /// Reaction executed successfully.
    Executed(ReactionEffect),
    /// Reaction was rejected atomically (inputs untouched).
    Rejected(MetabolicError),
}

/// Result of one 10 Hz metabolic tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetabolicTickReport {
    /// Light accumulator before adding local light.
    pub light_before_raw: i32,
    /// Light accumulator after accumulation and all reactions.
    pub light_after_raw: i32,
    /// Outcomes in canonical processing order.
    pub outcomes: Vec<ReactionOutcome>,
}

impl MetabolicTickReport {
    /// Iterates successfully executed reaction effects.
    pub fn executed(&self) -> impl Iterator<Item = &ReactionEffect> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            ReactionOutcome::Executed(effect) => Some(effect),
            ReactionOutcome::Rejected(_) => None,
        })
    }

    /// Iterates atomic rejection errors.
    pub fn rejected(&self) -> impl Iterator<Item = &MetabolicError> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            ReactionOutcome::Executed(_) => None,
            ReactionOutcome::Rejected(error) => Some(error),
        })
    }
}

/// Adds local light `I` to the cell accumulator: `a' = min(1, a + I)`.
///
/// Light is clamped to `[0, 1]`; any excess above `1.0` is discarded
/// (overflow loss policy v1). This must be called once per metabolic tick
/// (10 Hz) on the intact schedule, not per base tick.
pub fn accumulate_light(cell: &mut Cell, env: &dyn EnvironmentExchange) -> i32 {
    let before = cell
        .light_accumulator_raw
        .clamp(0, LIGHT_ACCUMULATOR_FULL_RAW);
    let light = env.local_light_raw().clamp(0, LIGHT_ACCUMULATOR_FULL_RAW);
    cell.light_accumulator_raw = before.saturating_add(light).min(LIGHT_ACCUMULATOR_FULL_RAW);
    cell.light_accumulator_raw
}

/// Allocation-free summary of one applied metabolic intent.
///
/// Mirrors the scalar effects of [`apply_intent`] without constructing
/// diagnostic `Vec`/`String` payloads; used by the scheduler hot path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntentSummary {
    /// Executive reaction id when a reaction quantum ran.
    pub reaction_id: Option<u8>,
    /// Heat produced by the reaction quantum (raw Q16.16).
    pub heat_raw: i64,
    /// External energy input counted for the world energy ledger (raw).
    pub external_energy_raw: i64,
    /// Exact weighted matter delta `sum(out_raw*pot) - sum(in_raw*pot)`.
    pub weighted_matter_delta: i128,
    pub absorbed_raw: i64,
    pub converted_raw: i64,
    pub built_raw: i64,
    pub released_raw: i64,
    pub energy_delta_raw: i64,
}

const COMPACT_TERM_LIMIT: usize = 8;

#[derive(Clone, Copy)]
struct InputPlan {
    resource: ResourceKind,
    cell_take: i64,
    local_take: i64,
}

fn capped_capacity(config: &MetabolismConfig, resource: ResourceKind) -> i64 {
    config.capacity_raw(resource).min(i64::from(i32::MAX))
}

fn capped_energy_capacity(config: &MetabolismConfig) -> i64 {
    config.max_energy_raw.min(i64::from(i32::MAX))
}

// Both executors must reserve enough space for a whole quantum before
// withdrawing any inputs. Catalog validation forbids duplicate outputs.
fn check_output_capacity(
    reaction: &ReactionDef,
    cell: &Cell,
    env: &dyn EnvironmentExchange,
    config: &MetabolismConfig,
) -> Result<(), MetabolicError> {
    for term in &reaction.outputs {
        let (current, capacity) = match term.site {
            FlowSite::Cell => (
                i64::from(term.resource.cell_raw(cell)),
                capped_capacity(config, term.resource),
            ),
            FlowSite::Local => (
                env.local_available(term.resource),
                env.local_capacity_raw(term.resource),
            ),
            FlowSite::CellOrLocal => return Err(MetabolicError::UnsupportedReaction(reaction.id)),
        };
        let projected = current.checked_add(term.raw_per_quantum);
        if projected.is_none_or(|raw| raw > capacity) {
            return Err(MetabolicError::StorageFull {
                storage: StorageKind::Resource(term.resource),
                capacity_raw: capacity,
                stored_raw: projected.unwrap_or(i64::MAX),
            });
        }
    }
    Ok(())
}

fn plan_inputs(
    reaction: &ReactionDef,
    cell: &Cell,
    env: &dyn EnvironmentExchange,
) -> Result<Vec<InputPlan>, MetabolicError> {
    let mut plans = Vec::with_capacity(reaction.inputs.len());
    for term in &reaction.inputs {
        let required = term.raw_per_quantum;
        let (cell_available, local_available) = match term.site {
            FlowSite::Cell => (term.resource.free_cell_raw(cell), 0),
            FlowSite::Local => (0, env.local_available(term.resource).max(0)),
            FlowSite::CellOrLocal => (
                term.resource.free_cell_raw(cell),
                env.local_available(term.resource).max(0),
            ),
        };
        match term.site {
            FlowSite::Cell => {
                if cell_available < required {
                    return Err(MetabolicError::MissingReactant {
                        resource: term.resource,
                        required_raw: required,
                        available_raw: cell_available,
                    });
                }
                plans.push(InputPlan {
                    resource: term.resource,
                    cell_take: required,
                    local_take: 0,
                });
            }
            FlowSite::Local => {
                if local_available < required {
                    return Err(MetabolicError::MissingReactant {
                        resource: term.resource,
                        required_raw: required,
                        available_raw: local_available,
                    });
                }
                plans.push(InputPlan {
                    resource: term.resource,
                    cell_take: 0,
                    local_take: required,
                });
            }
            FlowSite::CellOrLocal => {
                if cell_available >= required {
                    plans.push(InputPlan {
                        resource: term.resource,
                        cell_take: required,
                        local_take: 0,
                    });
                } else {
                    let remainder = required - cell_available;
                    if local_available < remainder {
                        return Err(MetabolicError::MissingReactant {
                            resource: term.resource,
                            required_raw: required,
                            available_raw: cell_available + local_available,
                        });
                    }
                    plans.push(InputPlan {
                        resource: term.resource,
                        cell_take: cell_available,
                        local_take: remainder,
                    });
                }
            }
        }
    }
    Ok(plans)
}

/// Check a resolved cell reaction without reserving or withdrawing any matter.
/// Used when a separate local resource would block an otherwise viable action.
pub fn check_reaction_quantum(
    cell: &Cell,
    reaction_id: u8,
    amount_raw: i32,
    env: &dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<(), MetabolicError> {
    require_reaction_amount(amount_raw)?;
    prepare_reaction_quantum(cell, reaction_id, env, catalog, config).map(|_| ())
}

fn prepare_reaction_quantum<'a>(
    cell: &Cell,
    reaction_id: u8,
    env: &dyn EnvironmentExchange,
    catalog: &'a ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<(&'a ReactionDef, Vec<InputPlan>, i32), MetabolicError> {
    if !cell.is_alive() {
        return Err(MetabolicError::CellDead(cell.id));
    }
    let reaction = catalog
        .get(reaction_id)
        .ok_or(MetabolicError::UnknownReaction(reaction_id))?;
    if !reaction.cell_executable {
        return Err(MetabolicError::UnsupportedReaction(reaction_id));
    }

    // 1. Reactants (cell free pools and/or local environment).
    let input_plans = plan_inputs(reaction, cell, env)?;

    // 2. Energy check. Positive delta must fit in energy storage.
    let energy_delta = reaction.energy_delta_raw;
    if energy_delta < 0 {
        let required = -energy_delta;
        let available = i64::from(cell.energy_raw.max(0));
        if available < required {
            return Err(MetabolicError::MissingEnergy {
                required_raw: required,
                available_raw: available,
            });
        }
    } else if energy_delta > 0 {
        let capacity = capped_energy_capacity(config);
        let projected = i64::from(cell.energy_raw) + energy_delta;
        if projected > capacity {
            return Err(MetabolicError::StorageFull {
                storage: StorageKind::Energy,
                capacity_raw: capacity,
                stored_raw: projected,
            });
        }
    }

    // 3. Light accumulator requirement for light-driven reactions.
    let light_required = if reaction.external_energy_raw > 0 {
        LIGHT_ACCUMULATOR_FULL_RAW
    } else {
        0
    };
    if light_required > 0 && cell.light_accumulator_raw < light_required {
        return Err(MetabolicError::InsufficientLight {
            accumulator_raw: cell.light_accumulator_raw,
            required_raw: light_required,
        });
    }

    // 4. Output capacity checks.
    check_output_capacity(reaction, cell, env, config)?;
    Ok((reaction, input_plans, light_required))
}

/// Executes exactly one `1q` quantum of a catalog reaction atomically.
///
/// All checks (reactants, energy, light accumulator, output capacities) happen
/// before any input is consumed. For light-driven reactions
/// (`external_energy_raw > 0`, v1 photosynthesis) the cell must already have
/// one full unit in `light_accumulator_raw`; this function consumes it on
/// success but does not add local light (call [`accumulate_light`] or
/// [`step_metabolism`] once per metabolic tick).
pub fn execute_reaction_quantum(
    cell: &mut Cell,
    reaction_id: u8,
    env: &mut dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<ReactionEffect, MetabolicError> {
    let (reaction, input_plans, light_required) =
        prepare_reaction_quantum(cell, reaction_id, env, catalog, config)?;
    let energy_delta = reaction.energy_delta_raw;
    // 5. Commit: withdraw local inputs first (with rollback if the adapter
    //    rejects a withdrawal), then mutate cell pools/energy/light, then
    //    deposit local outputs.
    let mut withdrawn: Vec<(ResourceKind, i64)> = Vec::new();
    for plan in &input_plans {
        if plan.local_take > 0 && !env.withdraw_local(plan.resource, plan.local_take) {
            for (resource, amount) in withdrawn {
                env.deposit_local(resource, amount);
            }
            return Err(MetabolicError::EnvironmentRejected {
                resource: plan.resource,
                amount_raw: plan.local_take,
            });
        }
        if plan.local_take > 0 {
            withdrawn.push((plan.resource, plan.local_take));
        }
    }

    let mut cell_inputs = Vec::new();
    for plan in &input_plans {
        if plan.cell_take > 0 {
            let current = i64::from(plan.resource.cell_raw(cell));
            let updated = current - plan.cell_take;
            plan.resource.set_cell_raw(cell, updated as i32);
            cell_inputs.push((plan.resource, plan.cell_take));
        }
    }
    let local_inputs: Vec<(ResourceKind, i64)> = input_plans
        .iter()
        .filter(|plan| plan.local_take > 0)
        .map(|plan| (plan.resource, plan.local_take))
        .collect();

    let mut cell_outputs = Vec::new();
    let mut local_outputs = Vec::new();
    for term in &reaction.outputs {
        match term.site {
            FlowSite::Cell => {
                let current = i64::from(term.resource.cell_raw(cell));
                let updated = current + term.raw_per_quantum;
                term.resource.set_cell_raw(cell, updated as i32);
                cell_outputs.push((term.resource, term.raw_per_quantum));
            }
            FlowSite::Local => {
                env.deposit_local(term.resource, term.raw_per_quantum);
                local_outputs.push((term.resource, term.raw_per_quantum));
            }
            FlowSite::CellOrLocal => {
                // Rejected by catalog validation for outputs.
                return Err(MetabolicError::UnsupportedReaction(reaction_id));
            }
        }
    }

    cell.energy_raw = (i64::from(cell.energy_raw) + energy_delta) as i32;
    if light_required > 0 {
        cell.light_accumulator_raw -= light_required;
    }

    Ok(ReactionEffect {
        reaction_id,
        reaction_name: reaction.name.clone(),
        quantum_raw: reaction.input_matter_raw(),
        cell_inputs,
        local_inputs,
        cell_outputs,
        local_outputs,
        energy_delta_raw: energy_delta,
        external_energy_raw: reaction.external_energy_raw,
        heat_raw: reaction.heat_raw,
        light_consumed_raw: light_required,
    })
}

/// Runs one 10 Hz metabolic tick for a cell.
///
/// Steps:
/// 1. Add local light to the accumulator: `a = min(1, a + I)`; overflow above
///    `1.0` is discarded.
/// 2. Process requested reaction ids exactly once each in the catalog's
///    canonical execution order (`0,2,1,3,4,5,6,8`). Earlier products are
///    visible to later reactions in the same tick; each reaction runs at most
///    one `1q` quantum.
/// 3. Collect per-reaction outcomes (`Executed` or atomic `Rejected`).
///
/// Unknown/non-cell requests are reported as rejected outcomes in ascending
/// id order after the canonical reactions. Only a dead cell is a fatal error.
pub fn step_metabolism(
    cell: &mut Cell,
    requests: &[u8],
    env: &mut dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<MetabolicTickReport, MetabolicError> {
    if !cell.is_alive() {
        return Err(MetabolicError::CellDead(cell.id));
    }
    let light_before_raw = cell.light_accumulator_raw;
    accumulate_light(cell, env);

    let mut unique: Vec<u8> = requests.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let mut handled = vec![false; unique.len()];
    let mut outcomes = Vec::new();

    for &reaction_id in catalog.execution_order() {
        if let Some(pos) = unique.iter().position(|&id| id == reaction_id) {
            handled[pos] = true;
            match execute_reaction_quantum(cell, reaction_id, env, catalog, config) {
                Ok(effect) => outcomes.push(ReactionOutcome::Executed(effect)),
                Err(error) => outcomes.push(ReactionOutcome::Rejected(error)),
            }
        }
    }
    for (pos, &reaction_id) in unique.iter().enumerate() {
        if handled[pos] {
            continue;
        }
        let error = match catalog.get(reaction_id) {
            Some(def) if !def.cell_executable => MetabolicError::UnsupportedReaction(reaction_id),
            Some(_) => MetabolicError::UnknownReaction(reaction_id),
            None => MetabolicError::UnknownReaction(reaction_id),
        };
        outcomes.push(ReactionOutcome::Rejected(error));
    }

    Ok(MetabolicTickReport {
        light_before_raw,
        light_after_raw: cell.light_accumulator_raw,
        outcomes,
    })
}

fn require_reaction_amount(amount_raw: i32) -> Result<(), MetabolicError> {
    if amount_raw <= 0 {
        return Err(MetabolicError::InvalidAmount(amount_raw));
    }
    if i64::from(amount_raw) < REACTION_QUANTUM_RAW {
        return Err(MetabolicError::AmountBelowQuantum { amount_raw });
    }
    Ok(())
}

fn absorb(
    cell: &mut Cell,
    channel: u8,
    amount_raw: i32,
    env: &mut dyn EnvironmentExchange,
    config: &MetabolismConfig,
) -> Result<MetabolicEffect, MetabolicError> {
    if amount_raw <= 0 {
        return Err(MetabolicError::InvalidAmount(amount_raw));
    }
    let resource =
        ResourceKind::from_channel(channel).ok_or(MetabolicError::UnsupportedChannel(channel))?;
    if matches!(resource, ResourceKind::Biomass | ResourceKind::Membrane) {
        return Err(MetabolicError::UnsupportedAbsorb(resource));
    }
    let capacity = capped_capacity(config, resource);
    let current = i64::from(resource.cell_raw(cell));
    let free_capacity = capacity - current;
    if free_capacity <= 0 {
        return Err(MetabolicError::StorageFull {
            storage: StorageKind::Resource(resource),
            capacity_raw: capacity,
            stored_raw: current,
        });
    }
    let local_available = env.local_available(resource).max(0);
    if local_available <= 0 {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: i64::from(amount_raw),
            available_raw: 0,
        });
    }
    let transfer = i64::from(amount_raw)
        .min(local_available)
        .min(free_capacity);
    if transfer <= 0 {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: i64::from(amount_raw),
            available_raw: local_available,
        });
    }
    if !env.withdraw_local(resource, transfer) {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: transfer,
            available_raw: 0,
        });
    }
    resource.set_cell_raw(cell, (current + transfer) as i32);
    Ok(MetabolicEffect::Absorbed {
        resource,
        amount_raw: transfer,
    })
}

/// Resolves one typed GeneVM intent into metabolic effects.
///
/// `Absorb`, `Synthesize`, and `Convert` are supported (mapping documented in
/// the module docs). Other action intents return [`MetabolicError::UnsupportedIntent`].
/// Reaction execution is atomic; light-driven reactions consume one existing
/// accumulator unit and do not advance local light by themselves.
pub fn apply_intent_compact(
    cell: &mut Cell,
    intent: &ActionIntent,
    env: &mut dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<IntentSummary, MetabolicError> {
    if !cell.is_alive() {
        return Err(MetabolicError::CellDead(cell.id));
    }
    match *intent {
        ActionIntent::Absorb { channel, amount } => {
            let absorbed_raw = absorb_compact(cell, channel, amount, env, config)?;
            Ok(IntentSummary {
                absorbed_raw,
                ..Default::default()
            })
        }
        ActionIntent::Synthesize { product, amount } => {
            let resource = ResourceKind::from_channel(product)
                .ok_or(MetabolicError::UnsupportedChannel(product))?;
            require_reaction_amount(amount)?;
            let reaction_id = catalog.find_synthesis(resource)?;
            execute_reaction_compact(cell, reaction_id, env, catalog, config)
        }
        ActionIntent::Convert { from, to, amount } => {
            let from_resource =
                ResourceKind::from_channel(from).ok_or(MetabolicError::UnsupportedChannel(from))?;
            let to_resource =
                ResourceKind::from_channel(to).ok_or(MetabolicError::UnsupportedChannel(to))?;
            require_reaction_amount(amount)?;
            let reaction_id = catalog.find_conversion(from_resource, to_resource)?;
            execute_reaction_compact(cell, reaction_id, env, catalog, config)
        }
        other => Err(MetabolicError::UnsupportedIntent {
            action: other.name(),
        }),
    }
}

fn absorb_compact(
    cell: &mut Cell,
    channel: u8,
    amount_raw: i32,
    env: &mut dyn EnvironmentExchange,
    config: &MetabolismConfig,
) -> Result<i64, MetabolicError> {
    if amount_raw <= 0 {
        return Err(MetabolicError::InvalidAmount(amount_raw));
    }
    let resource =
        ResourceKind::from_channel(channel).ok_or(MetabolicError::UnsupportedChannel(channel))?;
    if matches!(resource, ResourceKind::Biomass | ResourceKind::Membrane) {
        return Err(MetabolicError::UnsupportedAbsorb(resource));
    }
    let capacity = capped_capacity(config, resource);
    let current = i64::from(resource.cell_raw(cell));
    let free_capacity = capacity - current;
    if free_capacity <= 0 {
        return Err(MetabolicError::StorageFull {
            storage: StorageKind::Resource(resource),
            capacity_raw: capacity,
            stored_raw: current,
        });
    }
    let local_available = env.local_available(resource).max(0);
    if local_available <= 0 {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: i64::from(amount_raw),
            available_raw: 0,
        });
    }
    let transfer = i64::from(amount_raw)
        .min(local_available)
        .min(free_capacity);
    if transfer <= 0 {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: i64::from(amount_raw),
            available_raw: local_available,
        });
    }
    if !env.withdraw_local(resource, transfer) {
        return Err(MetabolicError::MissingReactant {
            resource,
            required_raw: transfer,
            available_raw: 0,
        });
    }
    resource.set_cell_raw(cell, (current + transfer) as i32);
    Ok(transfer)
}

fn summary_from_reaction(reaction: &ReactionDef, effect: Option<&ReactionEffect>) -> IntentSummary {
    let weighted_matter_delta = if let Some(effect) = effect {
        let mut weighted = 0i128;
        for (resource, amount) in effect.cell_inputs.iter().chain(effect.local_inputs.iter()) {
            weighted -= i128::from(*amount) * i128::from(resource.potential_u_per_q());
        }
        for (resource, amount) in effect
            .cell_outputs
            .iter()
            .chain(effect.local_outputs.iter())
        {
            weighted += i128::from(*amount) * i128::from(resource.potential_u_per_q());
        }
        weighted
    } else {
        let mut weighted = 0i128;
        for term in &reaction.inputs {
            weighted -=
                i128::from(term.raw_per_quantum) * i128::from(term.resource.potential_u_per_q());
        }
        for term in &reaction.outputs {
            weighted +=
                i128::from(term.raw_per_quantum) * i128::from(term.resource.potential_u_per_q());
        }
        weighted
    };
    IntentSummary {
        reaction_id: Some(reaction.id),
        heat_raw: reaction.heat_raw,
        external_energy_raw: reaction.external_energy_raw,
        weighted_matter_delta,
        energy_delta_raw: reaction.energy_delta_raw,
        converted_raw: reaction.inputs.iter().map(|t| t.raw_per_quantum).sum(),
        built_raw: reaction
            .outputs
            .iter()
            .filter(|t| {
                matches!(t.site, FlowSite::Cell)
                    && matches!(t.resource, ResourceKind::Biomass | ResourceKind::Membrane)
            })
            .map(|t| t.raw_per_quantum)
            .sum(),
        released_raw: reaction
            .outputs
            .iter()
            .filter(|t| matches!(t.site, FlowSite::Local))
            .map(|t| t.raw_per_quantum)
            .sum(),
        absorbed_raw: 0,
    }
}

fn execute_reaction_compact(
    cell: &mut Cell,
    reaction_id: u8,
    env: &mut dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<IntentSummary, MetabolicError> {
    if !cell.is_alive() {
        return Err(MetabolicError::CellDead(cell.id));
    }
    let reaction = catalog
        .get(reaction_id)
        .ok_or(MetabolicError::UnknownReaction(reaction_id))?;
    if !reaction.cell_executable {
        return Err(MetabolicError::UnsupportedReaction(reaction_id));
    }
    if reaction.inputs.len() > COMPACT_TERM_LIMIT || reaction.outputs.len() > COMPACT_TERM_LIMIT {
        let effect = execute_reaction_quantum(cell, reaction_id, env, catalog, config)?;
        return Ok(summary_from_reaction(reaction, Some(&effect)));
    }

    // 1. Reactants (cell free pools and/or local environment).
    let mut plans = [InputPlan {
        resource: ResourceKind::Nutrients,
        cell_take: 0,
        local_take: 0,
    }; COMPACT_TERM_LIMIT];
    let mut plan_count = 0usize;
    for term in &reaction.inputs {
        let required = term.raw_per_quantum;
        let (cell_available, local_available) = match term.site {
            FlowSite::Cell => (term.resource.free_cell_raw(cell), 0),
            FlowSite::Local => (0, env.local_available(term.resource).max(0)),
            FlowSite::CellOrLocal => (
                term.resource.free_cell_raw(cell),
                env.local_available(term.resource).max(0),
            ),
        };
        let plan = match term.site {
            FlowSite::Cell => {
                if cell_available < required {
                    return Err(MetabolicError::MissingReactant {
                        resource: term.resource,
                        required_raw: required,
                        available_raw: cell_available,
                    });
                }
                InputPlan {
                    resource: term.resource,
                    cell_take: required,
                    local_take: 0,
                }
            }
            FlowSite::Local => {
                if local_available < required {
                    return Err(MetabolicError::MissingReactant {
                        resource: term.resource,
                        required_raw: required,
                        available_raw: local_available,
                    });
                }
                InputPlan {
                    resource: term.resource,
                    cell_take: 0,
                    local_take: required,
                }
            }
            FlowSite::CellOrLocal => {
                if cell_available >= required {
                    InputPlan {
                        resource: term.resource,
                        cell_take: required,
                        local_take: 0,
                    }
                } else {
                    let remainder = required - cell_available;
                    if local_available < remainder {
                        return Err(MetabolicError::MissingReactant {
                            resource: term.resource,
                            required_raw: required,
                            available_raw: cell_available + local_available,
                        });
                    }
                    InputPlan {
                        resource: term.resource,
                        cell_take: cell_available,
                        local_take: remainder,
                    }
                }
            }
        };
        plans[plan_count] = plan;
        plan_count += 1;
    }

    // 2. Energy check. Positive delta must fit in energy storage.
    let energy_delta = reaction.energy_delta_raw;
    if energy_delta < 0 {
        let required = -energy_delta;
        let available = i64::from(cell.energy_raw.max(0));
        if available < required {
            return Err(MetabolicError::MissingEnergy {
                required_raw: required,
                available_raw: available,
            });
        }
    } else if energy_delta > 0 {
        let capacity = capped_energy_capacity(config);
        let projected = i64::from(cell.energy_raw) + energy_delta;
        if projected > capacity {
            return Err(MetabolicError::StorageFull {
                storage: StorageKind::Energy,
                capacity_raw: capacity,
                stored_raw: projected,
            });
        }
    }

    // 3. Light accumulator requirement for light-driven reactions.
    let light_required = if reaction.external_energy_raw > 0 {
        LIGHT_ACCUMULATOR_FULL_RAW
    } else {
        0
    };
    if light_required > 0 && cell.light_accumulator_raw < light_required {
        return Err(MetabolicError::InsufficientLight {
            accumulator_raw: cell.light_accumulator_raw,
            required_raw: light_required,
        });
    }

    // 4. Output capacity checks.
    check_output_capacity(reaction, cell, env, config)?;

    // 5. Commit: withdraw local inputs first (with rollback if the adapter
    //    rejects a withdrawal), then mutate cell pools/energy/light, then
    //    deposit local outputs.
    let mut withdrawn: [(ResourceKind, i64); COMPACT_TERM_LIMIT] =
        [(ResourceKind::Nutrients, 0); COMPACT_TERM_LIMIT];
    let mut withdrawn_count = 0usize;
    for plan in &plans[..plan_count] {
        if plan.local_take > 0 && !env.withdraw_local(plan.resource, plan.local_take) {
            for &(resource, amount) in &withdrawn[..withdrawn_count] {
                env.deposit_local(resource, amount);
            }
            return Err(MetabolicError::EnvironmentRejected {
                resource: plan.resource,
                amount_raw: plan.local_take,
            });
        }
        if plan.local_take > 0 {
            withdrawn[withdrawn_count] = (plan.resource, plan.local_take);
            withdrawn_count += 1;
        }
    }

    for plan in &plans[..plan_count] {
        if plan.cell_take > 0 {
            let current = i64::from(plan.resource.cell_raw(cell));
            let updated = current - plan.cell_take;
            plan.resource.set_cell_raw(cell, updated as i32);
        }
    }

    for term in &reaction.outputs {
        match term.site {
            FlowSite::Cell => {
                let current = i64::from(term.resource.cell_raw(cell));
                let updated = current + term.raw_per_quantum;
                term.resource.set_cell_raw(cell, updated as i32);
            }
            FlowSite::Local => {
                env.deposit_local(term.resource, term.raw_per_quantum);
            }
            FlowSite::CellOrLocal => {
                return Err(MetabolicError::UnsupportedReaction(reaction_id));
            }
        }
    }

    cell.energy_raw = (i64::from(cell.energy_raw) + energy_delta) as i32;
    if light_required > 0 {
        cell.light_accumulator_raw -= light_required;
    }

    let mut summary = summary_from_reaction(reaction, None);
    summary.absorbed_raw = plans[..plan_count].iter().map(|p| p.local_take).sum();
    Ok(summary)
}

pub fn apply_intent(
    cell: &mut Cell,
    intent: &ActionIntent,
    env: &mut dyn EnvironmentExchange,
    catalog: &ReactionCatalog,
    config: &MetabolismConfig,
) -> Result<Vec<MetabolicEffect>, MetabolicError> {
    if !cell.is_alive() {
        return Err(MetabolicError::CellDead(cell.id));
    }
    match *intent {
        ActionIntent::Absorb { channel, amount } => {
            let effect = absorb(cell, channel, amount, env, config)?;
            Ok(vec![effect])
        }
        ActionIntent::Synthesize { product, amount } => {
            let resource = ResourceKind::from_channel(product)
                .ok_or(MetabolicError::UnsupportedChannel(product))?;
            require_reaction_amount(amount)?;
            let reaction_id = catalog.find_synthesis(resource)?;
            let effect = execute_reaction_quantum(cell, reaction_id, env, catalog, config)?;
            Ok(vec![MetabolicEffect::Reaction(effect)])
        }
        ActionIntent::Convert { from, to, amount } => {
            let from_resource =
                ResourceKind::from_channel(from).ok_or(MetabolicError::UnsupportedChannel(from))?;
            let to_resource =
                ResourceKind::from_channel(to).ok_or(MetabolicError::UnsupportedChannel(to))?;
            require_reaction_amount(amount)?;
            let reaction_id = catalog.find_conversion(from_resource, to_resource)?;
            let effect = execute_reaction_quantum(cell, reaction_id, env, catalog, config)?;
            Ok(vec![MetabolicEffect::Reaction(effect)])
        }
        other => Err(MetabolicError::UnsupportedIntent {
            action: other.name(),
        }),
    }
}

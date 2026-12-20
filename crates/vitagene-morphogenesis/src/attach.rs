//! ATTACH / DETACH resolution, bond costs and upkeep.

use std::collections::BTreeMap;

use vitagene_core::{BondId, CellId, Fx, Tick};
use vitagene_physics::{Bond, BondBreakCause, BondRuptureEvent, BondStore, PhysicsBody};
use vitagene_world::World;

use crate::config::{MorphogenesisConfig, MorphogenesisConfigError};

/// Errors from morphogenesis actions and tracker restore.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MorphogenesisError {
    #[error(transparent)]
    Config(#[from] MorphogenesisConfigError),
    #[error(transparent)]
    BondStore(#[from] vitagene_physics::BondStoreError),
    #[error("duplicate body id {0}")]
    DuplicateBodyId(CellId),
    #[error("alive body {id} has invalid {field}")]
    InvalidBody {
        /// Body identifier.
        id: CellId,
        /// Invalid field name.
        field: &'static str,
    },
    #[error("cell {0} is not present")]
    UnknownCell(CellId),
    #[error("invalid component tracker snapshot: {0}")]
    InvalidSnapshot(&'static str),
    #[error("organism id space exhausted")]
    OrganismIdExhausted,
}

/// Available energy and matter budget of one cell.
///
/// `energy` is Q16.16 in `E` units (so `8u` equals `Fx::from_raw(2048)`);
/// `matter` is Q16.16 in `q` units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellBalance {
    /// Available free energy.
    pub energy: Fx,
    /// Available matter.
    pub matter: Fx,
}

impl CellBalance {
    /// Creates a balance from explicit energy and matter amounts.
    pub const fn new(energy: Fx, matter: Fx) -> Self {
        Self { energy, matter }
    }

    /// Returns `true` if this balance can pay both costs.
    pub fn can_afford(&self, energy: Fx, matter: Fx) -> bool {
        self.energy >= energy && self.matter >= matter
    }

    /// Deducts costs, saturating at zero (callers check affordability first).
    pub fn charge(&mut self, energy: Fx, matter: Fx) {
        self.energy = self.energy.saturating_sub(energy).max(Fx::ZERO);
        self.matter = self.matter.saturating_sub(matter).max(Fx::ZERO);
    }
}

/// One `ATTACH` intent emitted by a cell for a partner at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttachRequest {
    /// Requesting cell.
    pub cell: CellId,
    /// Desired partner cell.
    pub partner: CellId,
    /// Tick at which the intent was created.
    pub tick: Tick,
}

impl AttachRequest {
    /// Creates an attach request.
    pub const fn new(cell: CellId, partner: CellId, tick: Tick) -> Self {
        Self {
            cell,
            partner,
            tick,
        }
    }
}

/// Reason a mutually requested attach pair was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachRejectReason {
    /// One endpoint is dead or not present in the supplied bodies.
    MissingOrDeadCell,
    /// The pair is already bonded.
    AlreadyBonded,
    /// Distance exceeds `attach_max_distance_factor * (r_a + r_b)`.
    TooFar,
    /// At least one endpoint has no free bond slot.
    NoFreeSlot,
    /// At least one endpoint cannot pay creation energy/matter.
    InsufficientResources,
}

/// A rejected mutual attach request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttachRejection {
    /// Canonical lower endpoint.
    pub cell_a: CellId,
    /// Canonical higher endpoint.
    pub cell_b: CellId,
    /// Rejection cause.
    pub reason: AttachRejectReason,
    /// Resolution tick.
    pub tick: Tick,
}

/// Result of one deterministic attach resolution batch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AttachBatchReport {
    /// Newly formed bonds in canonical pair order.
    pub formed: Vec<Bond>,
    /// Rejected mutual pairs in canonical pair order.
    pub rejected: Vec<AttachRejection>,
    /// Total energy charged (both sides combined).
    pub energy_spent: Fx,
    /// Total matter charged (both sides combined).
    pub matter_spent: Fx,
    /// Resolution tick.
    pub tick: Tick,
}

/// Resolves mutual `ATTACH` requests deterministically.
///
/// Each cell's active intent is its latest request with `request.tick <= tick`
/// (ties at the same tick pick the smaller partner `CellId`). A pair is
/// mutually requested when both cells point at each other and both intents are
/// at most `attach_intent_window_ticks` old at `tick`. Pairs are processed in
/// ascending canonical `(min, max)` `CellId` order, independent of request and
/// body slice permutation. Both sides are charged creation energy and matter
/// only when a bond is formed; slots are allocated lowest-free first.
pub fn resolve_attach_requests(
    world: &World,
    bodies: &[PhysicsBody],
    bonds: &mut BondStore,
    balances: &mut BTreeMap<CellId, CellBalance>,
    requests: &[AttachRequest],
    config: &MorphogenesisConfig,
    tick: Tick,
) -> Result<AttachBatchReport, MorphogenesisError> {
    config.validate()?;
    let mut ordered_ids: Vec<CellId> = bodies.iter().map(|body| body.id).collect();
    ordered_ids.sort_unstable();
    if let Some(pair) = ordered_ids.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(MorphogenesisError::DuplicateBodyId(pair[0]));
    }
    let mut body_by_id: BTreeMap<CellId, &PhysicsBody> = BTreeMap::new();
    for body in bodies {
        body_by_id.insert(body.id, body);
        if body.alive && body.radius <= Fx::ZERO {
            return Err(MorphogenesisError::InvalidBody {
                id: body.id,
                field: "radius",
            });
        }
    }

    let window = config.attach_intent_window_ticks;
    let mut active: BTreeMap<CellId, (CellId, Tick)> = BTreeMap::new();
    for request in requests {
        if request.cell == request.partner || request.tick > tick {
            continue;
        }
        let candidate = (request.partner, request.tick);
        match active.get(&request.cell).copied() {
            None => {
                active.insert(request.cell, candidate);
            }
            Some(current) => {
                let newer = candidate.1 > current.1
                    || (candidate.1 == current.1 && candidate.0 < current.0);
                if newer {
                    active.insert(request.cell, candidate);
                }
            }
        }
    }

    let age_ok = |request_tick: Tick| {
        tick.get().saturating_sub(request_tick.get()) <= window && request_tick <= tick
    };

    let mut mutual_pairs: Vec<(CellId, CellId)> = Vec::new();
    for (&cell, &(partner, cell_tick)) in &active {
        if cell >= partner {
            continue;
        }
        let Some(&(back_partner, partner_tick)) = active.get(&partner) else {
            continue;
        };
        if back_partner != cell {
            continue;
        }
        if age_ok(cell_tick) && age_ok(partner_tick) {
            mutual_pairs.push((cell, partner));
        }
    }

    let max_bonds = config.physics.max_bonds_per_cell;
    let energy_cost = config.bond_creation_energy_per_side;
    let matter_cost = config.bond_creation_matter_per_side;
    let mut report = AttachBatchReport {
        tick,
        ..AttachBatchReport::default()
    };

    for (cell_a, cell_b) in mutual_pairs {
        let reject = |reason: AttachRejectReason| AttachRejection {
            cell_a,
            cell_b,
            reason,
            tick,
        };
        let Some(body_a) = body_by_id.get(&cell_a).copied() else {
            report
                .rejected
                .push(reject(AttachRejectReason::MissingOrDeadCell));
            continue;
        };
        let Some(body_b) = body_by_id.get(&cell_b).copied() else {
            report
                .rejected
                .push(reject(AttachRejectReason::MissingOrDeadCell));
            continue;
        };
        if !body_a.alive || !body_b.alive {
            report
                .rejected
                .push(reject(AttachRejectReason::MissingOrDeadCell));
            continue;
        }
        if bonds.has_bond(cell_a, cell_b) {
            report
                .rejected
                .push(reject(AttachRejectReason::AlreadyBonded));
            continue;
        }
        let radius_sum = body_a.radius.saturating_add(body_b.radius);
        let max_distance = config.attach_max_distance_factor.saturating_mul(radius_sum);
        let max_raw = max_distance.raw() as i128;
        let delta = world.min_image_delta(body_a.pos, body_b.pos);
        let dx = delta.x.raw() as i128;
        let dy = delta.y.raw() as i128;
        let d_sq = dx * dx + dy * dy;
        if max_raw <= 0 || d_sq > max_raw * max_raw {
            report.rejected.push(reject(AttachRejectReason::TooFar));
            continue;
        }
        let Some(slot_a) = bonds.find_free_slot(cell_a, max_bonds) else {
            report.rejected.push(reject(AttachRejectReason::NoFreeSlot));
            continue;
        };
        let Some(slot_b) = bonds.find_free_slot(cell_b, max_bonds) else {
            report.rejected.push(reject(AttachRejectReason::NoFreeSlot));
            continue;
        };
        let balance_a = balances.get(&cell_a).copied().unwrap_or_default();
        let balance_b = balances.get(&cell_b).copied().unwrap_or_default();
        if !balance_a.can_afford(energy_cost, matter_cost)
            || !balance_b.can_afford(energy_cost, matter_cost)
        {
            report
                .rejected
                .push(reject(AttachRejectReason::InsufficientResources));
            continue;
        }

        let bond_id = bonds.allocate_bond_id();
        let bond = Bond {
            bond_id,
            cell_a,
            cell_b,
            slot_a,
            slot_b,
            rest_length: radius_sum,
            stiffness: config.physics.bond_stiffness,
            damping: config.physics.bond_damping,
            strain_ticks: 0,
        };
        bonds.insert(bond)?;

        balances
            .entry(cell_a)
            .or_default()
            .charge(energy_cost, matter_cost);
        balances
            .entry(cell_b)
            .or_default()
            .charge(energy_cost, matter_cost);
        report.energy_spent = report
            .energy_spent
            .saturating_add(energy_cost)
            .saturating_add(energy_cost);
        report.matter_spent = report
            .matter_spent
            .saturating_add(matter_cost)
            .saturating_add(matter_cost);
        report.formed.push(bond);
    }

    Ok(report)
}

/// Removes a bond explicitly (voluntary `DETACH` or intervention).
pub fn break_bond(
    bonds: &mut BondStore,
    bond_id: BondId,
    tick: Tick,
    cause: BondBreakCause,
) -> Option<BondRuptureEvent> {
    let bond = bonds.remove(bond_id)?;
    Some(BondRuptureEvent {
        tick,
        bond_id,
        cell_a: bond.cell_a,
        cell_b: bond.cell_b,
        cause,
        strain_ticks: bond.strain_ticks,
    })
}

/// One-sided voluntary `DETACH` by bond ID.
pub fn detach_bond(bonds: &mut BondStore, bond_id: BondId, tick: Tick) -> Option<BondRuptureEvent> {
    break_bond(bonds, bond_id, tick, BondBreakCause::Voluntary)
}

/// One-sided voluntary `DETACH` by endpoint pair (order-independent).
pub fn detach_pair(
    bonds: &mut BondStore,
    cell: CellId,
    partner: CellId,
    tick: Tick,
) -> Option<BondRuptureEvent> {
    let bond_id = bonds.bond_between(cell, partner)?;
    detach_bond(bonds, bond_id, tick)
}

/// Returns `true` when bond upkeep is due on `tick` (tick 0 is the initial
/// state and never charges upkeep).
pub fn bond_upkeep_due(tick: Tick, config: &MorphogenesisConfig) -> bool {
    let interval = config.bond_upkeep_interval_ticks.max(1);
    tick.get() > 0 && tick.get().is_multiple_of(interval)
}

/// Report from bond upkeep charging.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpkeepReport {
    /// Tick passed to the upkeep call.
    pub tick: Tick,
    /// Whether upkeep was due and processed on this tick.
    pub applied: bool,
    /// Number of bonds whose two sides paid upkeep.
    pub charged_bonds: u32,
    /// Bonds ruptured because a side could not pay.
    pub ruptured_bonds: Vec<BondRuptureEvent>,
    /// Total energy charged (both sides combined).
    pub energy_spent: Fx,
}

/// Charges `bond_upkeep_energy_per_side` to both endpoints every configured
/// interval (default 1u per side every 6 base ticks).
///
/// When either side cannot pay, the bond is removed without charging either
/// side and a rupture event with [`BondBreakCause::Energy`] is emitted. On
/// ticks where upkeep is not due the call is a no-op with `applied = false`.
pub fn charge_bond_upkeep(
    bonds: &mut BondStore,
    balances: &mut BTreeMap<CellId, CellBalance>,
    config: &MorphogenesisConfig,
    tick: Tick,
) -> Result<UpkeepReport, MorphogenesisError> {
    config.validate()?;
    if !bond_upkeep_due(tick, config) {
        return Ok(UpkeepReport {
            tick,
            applied: false,
            ..UpkeepReport::default()
        });
    }
    let cost = config.bond_upkeep_energy_per_side;
    let bond_ids: Vec<BondId> = bonds.iter().map(|(id, _)| id).collect();
    let mut report = UpkeepReport {
        tick,
        applied: true,
        ..UpkeepReport::default()
    };
    for bond_id in bond_ids {
        let Some(bond) = bonds.get(bond_id).copied() else {
            continue;
        };
        let available_a = balances.get(&bond.cell_a).copied().unwrap_or_default();
        let available_b = balances.get(&bond.cell_b).copied().unwrap_or_default();
        if available_a.energy >= cost && available_b.energy >= cost {
            let entry_a = balances.entry(bond.cell_a).or_default();
            entry_a.energy = entry_a.energy.saturating_sub(cost);
            let entry_b = balances.entry(bond.cell_b).or_default();
            entry_b.energy = entry_b.energy.saturating_sub(cost);
            report.charged_bonds = report.charged_bonds.saturating_add(1);
            report.energy_spent = report
                .energy_spent
                .saturating_add(cost)
                .saturating_add(cost);
        } else {
            bonds.remove(bond_id);
            report.ruptured_bonds.push(BondRuptureEvent {
                tick,
                bond_id,
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
                cause: BondBreakCause::Energy,
                strain_ticks: bond.strain_ticks,
            });
        }
    }
    Ok(report)
}

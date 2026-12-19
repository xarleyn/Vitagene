//! Deterministic cell store, id allocator, division, and death.

use std::collections::BTreeMap;

use vitagene_core::{CellId, GenomeId, Tick, Vec2};

use crate::cell::Cell;
use crate::config::{BOND_SLOTS, CellConfig};
use crate::envelope::{PhenotypeMechanicsConfig, Q16_ONE_RAW};
use crate::error::CellError;
use crate::lifecycle::{
    DeathCause, DeathOutcome, LifecycleState, MaintenanceOutcome, ReplicationAdvance,
    ReplicationCancellation, ReplicationStart,
};

/// Default equal child share in Q16.16 (`0.5 = 32_768`).
pub const DIVISION_SHARE_HALF_Q16: i32 = 32_768;
/// Q16.16 representation of `1.0` for division shares.
pub const DIVISION_SHARE_ONE_Q16: i32 = 65_536;

/// Configurable asymmetric distribution of free energy and matter at division
/// (VIT-110, ADR-0019).
///
/// The default shares (`0.5` each) reproduce the legacy equal split exactly:
/// the child receives `floor(remaining / 2)` and the parent keeps the
/// remainder. Reserved biomass/membrane always move to the child exactly;
/// unreserved structural matter remains with the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DivisionSplitPolicy {
    /// Child share of remaining energy after division cost (Q16.16 `[0, 1]`).
    pub energy_child_share_q16: i32,
    /// Child share of free pools `N/F/D/X` (Q16.16 `[0, 1]`).
    pub matter_child_share_q16: i32,
}

impl Default for DivisionSplitPolicy {
    fn default() -> Self {
        Self {
            energy_child_share_q16: DIVISION_SHARE_HALF_Q16,
            matter_child_share_q16: DIVISION_SHARE_HALF_Q16,
        }
    }
}

impl DivisionSplitPolicy {
    /// Returns (parent, child) after the common division cost, before
    /// parent-only costs. The parent keeps the rounding remainder.
    pub fn split_energy(&self, remaining: i64) -> (i64, i64) {
        let child = share_of(
            remaining,
            self.energy_child_share_q16.clamp(0, DIVISION_SHARE_ONE_Q16),
        );
        (remaining - child, child)
    }

    /// Returns true when both shares equal the legacy equal split.
    pub const fn is_legacy_equal(&self) -> bool {
        self.energy_child_share_q16 == DIVISION_SHARE_HALF_Q16
            && self.matter_child_share_q16 == DIVISION_SHARE_HALF_Q16
    }

    fn validate(&self) -> Result<(), CellError> {
        for share in [self.energy_child_share_q16, self.matter_child_share_q16] {
            if !(0..=DIVISION_SHARE_ONE_Q16).contains(&share) {
                return Err(CellError::InvalidDivisionShare(share));
            }
        }
        Ok(())
    }
}

/// Outcome of a successful division.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DivisionOutcome {
    /// Id of the parent cell that divided (still present in the store).
    pub parent_id: CellId,
    /// Snapshot of the newly created child (also inserted into the store).
    pub child: Cell,
    /// `true` when the caller-supplied child genome differs from the parent's.
    pub mutated: bool,
}

impl DivisionOutcome {
    /// Convenience accessor for the new child id.
    pub const fn child_id(&self) -> CellId {
        self.child.id
    }
}

/// Serializable in-memory snapshot of a [`CellStore`].
///
/// `cells` are exported in sorted `CellId` order, making the snapshot
/// deterministic and independent of map iteration details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellStoreSnapshot {
    /// Next id that will be handed out by the allocator.
    pub next_cell_id: u64,
    /// Cells sorted by ascending `CellId`.
    pub cells: Vec<Cell>,
}

/// Deterministic ordered store of live cells with a stable id allocator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellStore {
    cells: BTreeMap<CellId, Cell>,
    next_cell_id: u64,
}

impl Default for CellStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CellStore {
    /// Creates an empty store; the first allocated id is `CellId(1)`.
    pub fn new() -> Self {
        Self {
            cells: BTreeMap::new(),
            next_cell_id: 1,
        }
    }

    /// Peeks the next id that would be allocated without consuming it.
    pub fn peek_next_cell_id(&self) -> Result<CellId, CellError> {
        if self.next_cell_id.checked_add(1).is_none() {
            return Err(CellError::IdExhausted);
        }
        Ok(CellId::new(self.next_cell_id))
    }

    /// Raw value of the next id (for snapshots and debugging).
    pub const fn next_cell_id_raw(&self) -> u64 {
        self.next_cell_id
    }

    /// Allocates a fresh, never-before-used id. The allocator is monotonic and
    /// never wraps.
    pub fn allocate_id(&mut self) -> Result<CellId, CellError> {
        let id = self.next_cell_id;
        let next = id.checked_add(1).ok_or(CellError::IdExhausted)?;
        if self.cells.contains_key(&CellId::new(id)) {
            return Err(CellError::IdExhausted);
        }
        self.next_cell_id = next;
        Ok(CellId::new(id))
    }

    /// Inserts a cell with a pre-existing id. Rejects duplicates and advances
    /// the allocator past the inserted id if necessary.
    pub fn insert(&mut self, cell: Cell) -> Result<(), CellError> {
        let id = cell.id;
        if self.cells.contains_key(&id) {
            return Err(CellError::DuplicateCellId(id));
        }
        self.next_cell_id = self.next_cell_id.max(id.raw().saturating_add(1));
        self.cells.insert(id, cell);
        Ok(())
    }

    /// Allocates an id and creates a founder-depth (`0`) active cell with the
    /// configured initial energy/mass.
    pub fn spawn(
        &mut self,
        genome: GenomeId,
        position: Vec2,
        birth_tick: Tick,
        config: &CellConfig,
    ) -> Result<CellId, CellError> {
        let id = self.allocate_id()?;
        let cell = Cell::new(id, genome, position, birth_tick, 0, config);
        self.insert(cell)?;
        Ok(id)
    }

    /// Returns a shared reference to a cell.
    pub fn get(&self, id: CellId) -> Option<&Cell> {
        self.cells.get(&id)
    }

    /// Returns a mutable reference to a cell.
    pub fn get_mut(&mut self, id: CellId) -> Option<&mut Cell> {
        self.cells.get_mut(&id)
    }

    /// Returns `true` if the id is present.
    pub fn contains(&self, id: CellId) -> bool {
        self.cells.contains_key(&id)
    }

    /// Removes and returns a cell without running death resource return.
    /// Prefer [`CellStore::kill_cell`] for game logic.
    pub fn remove(&mut self, id: CellId) -> Option<Cell> {
        self.cells.remove(&id)
    }

    /// Number of cells in the store.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Returns `true` when the store has no cells.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Iterates cells in ascending `CellId` order.
    pub fn iter(&self) -> impl Iterator<Item = &Cell> + '_ {
        self.cells.values()
    }

    /// Iterates ids in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = CellId> + '_ {
        self.cells.keys().copied()
    }

    /// Iterates mutable cell references in ascending `CellId` order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Cell> + '_ {
        self.cells.values_mut()
    }

    /// Clones all cells in ascending id order.
    pub fn cells_sorted(&self) -> Vec<Cell> {
        self.cells.values().cloned().collect()
    }

    /// Sum of all free cell energy in raw Q16.16 units.
    pub fn total_energy_raw(&self) -> i64 {
        self.cells
            .values()
            .map(|cell| i64::from(cell.energy_raw))
            .sum()
    }

    /// Sum of all cell matter across all pools in raw Q16.16 `q` units,
    /// including implicit wall mass under the default phenotype config.
    pub fn total_matter_raw(&self) -> i64 {
        self.total_matter_raw_with(&PhenotypeMechanicsConfig::default())
    }

    /// Sum of all cell matter including implicit wall mass `M_env(e)` under
    /// an explicit phenotype mechanics configuration.
    pub fn total_matter_raw_with(&self, phenotype: &PhenotypeMechanicsConfig) -> i64 {
        self.cells
            .values()
            .map(|cell| cell.total_matter_raw_with(phenotype))
            .sum()
    }

    /// Starts replication for `id` via [`Cell::start_replication`].
    pub fn start_replication(
        &mut self,
        id: CellId,
        tick: Tick,
        genome_len_instructions: u32,
        config: &CellConfig,
    ) -> Result<ReplicationStart, CellError> {
        let cell = self.get_mut(id).ok_or(CellError::CellNotFound(id))?;
        cell.start_replication(tick, genome_len_instructions, config)
    }

    /// Advances replication for `id` via [`Cell::advance_replication`].
    pub fn advance_replication(
        &mut self,
        id: CellId,
        tick: Tick,
        config: &CellConfig,
    ) -> Result<ReplicationAdvance, CellError> {
        let cell = self.get_mut(id).ok_or(CellError::CellNotFound(id))?;
        cell.advance_replication(tick, config)
    }

    /// Cancels replication for `id` via [`Cell::cancel_replication`].
    pub fn cancel_replication(&mut self, id: CellId) -> Result<ReplicationCancellation, CellError> {
        let cell = self.get_mut(id).ok_or(CellError::CellNotFound(id))?;
        cell.cancel_replication()
    }

    /// Charges maintenance for one base tick.
    ///
    /// If the cell cannot pay, it dies with [`DeathCause::MaintenanceUnpaid`]
    /// and is removed; resource return is included in the outcome.
    pub fn charge_maintenance(
        &mut self,
        id: CellId,
        config: &CellConfig,
    ) -> Result<MaintenanceOutcome, CellError> {
        let cost = config.maintenance_cost_raw.max(0);
        let (alive, energy) = {
            let cell = self.get(id).ok_or(CellError::CellNotFound(id))?;
            (cell.is_alive(), cell.energy_raw)
        };
        if !alive {
            return Err(CellError::CellDead(id));
        }
        if energy >= cost {
            if let Some(cell) = self.get_mut(id) {
                cell.energy_raw -= cost;
            }
            Ok(MaintenanceOutcome::Paid { cost_raw: cost })
        } else {
            let outcome = self.kill_cell(id, DeathCause::MaintenanceUnpaid)?;
            Ok(MaintenanceOutcome::Died(outcome))
        }
    }

    /// Computes death resource return for `id` without mutating the store
    /// using the default phenotype configuration.
    pub fn preview_death(&self, id: CellId, cause: DeathCause) -> Result<DeathOutcome, CellError> {
        self.preview_death_with_config(id, cause, &PhenotypeMechanicsConfig::default())
    }

    /// Computes death resource return for `id` without mutating the store
    /// using an explicit phenotype configuration for implicit wall mass.
    pub fn preview_death_with_config(
        &self,
        id: CellId,
        cause: DeathCause,
        phenotype: &PhenotypeMechanicsConfig,
    ) -> Result<DeathOutcome, CellError> {
        let cell = self.get(id).ok_or(CellError::CellNotFound(id))?;
        cell.preview_death_with_config(cause, phenotype)
    }

    /// Kills and removes a cell, returning its matter/energy return outcome.
    ///
    /// Reserves are included exactly once because they remain inside the
    /// cell's `b_raw`/`m_raw` pools. Built wall mass `M_env(e)` is returned to
    /// detritus with the same potential. A second call returns `CellNotFound`
    /// (no double release).
    pub fn kill_cell(&mut self, id: CellId, cause: DeathCause) -> Result<DeathOutcome, CellError> {
        self.kill_cell_with_config(id, cause, &PhenotypeMechanicsConfig::default())
    }

    /// Kills and removes a cell with an explicit phenotype configuration so
    /// implicit wall mass is accounted with `envelope_full_mass_q_raw`.
    pub fn kill_cell_with_config(
        &mut self,
        id: CellId,
        cause: DeathCause,
        phenotype: &PhenotypeMechanicsConfig,
    ) -> Result<DeathOutcome, CellError> {
        let outcome = {
            let cell = self.cells.get(&id).ok_or(CellError::CellNotFound(id))?;
            cell.preview_death_with_config(cause, phenotype)?
        };
        self.cells.remove(&id);
        Ok(outcome)
    }

    /// Divides a `ReadyToDivide` parent, creating and inserting the child.
    ///
    /// The placement predicate receives a fully formed candidate child (with
    /// the prospective next `CellId` but no id consumed yet). If it returns
    /// `false`, `Err(NoSpace)` is returned and every bit of parent state is
    /// left unchanged (still `ReadyToDivide`, energy uncharged, id unconsumed).
    ///
    /// On success:
    /// * division cost (`64u`) is charged from parent energy;
    /// * remaining energy is split with `floor(remaining / 2)` to the child
    ///   and the remainder to the parent;
    /// * reserved `B`/`M` move from parent to child exactly, so any extra
    ///   unreserved `B`/`M` stays with the parent;
    /// * all other free pools (`N`, `F`, `D`, `X`) are split with floor half
    ///   to the child and the remainder to the parent;
    /// * the parent returns to `Active`; the child starts `Active` with
    ///   `damage == 0`, full membrane integrity, empty bonds, zero built wall
    ///   (`envelope_q16 = 0`, `envelope_integrity_q16 = Q`,
    ///   `phenotype_maintained = false`), and `birth_depth = parent.birth_depth + 1`.
    ///   The parent's built wall and its implicit mass remain with the parent;
    ///   the child inherits the genome target and rebuilds from its own pools.
    ///
    /// `child_genome` is supplied by the caller (mutation/evolution logic
    /// lives outside this crate). `mutated` in the outcome is
    /// `child_genome != parent.genome`.
    pub fn divide<F>(
        &mut self,
        parent_id: CellId,
        tick: Tick,
        child_genome: GenomeId,
        child_position: Vec2,
        has_space: F,
        config: &CellConfig,
    ) -> Result<DivisionOutcome, CellError>
    where
        F: FnOnce(&Cell) -> bool,
    {
        self.divide_with_policy(
            parent_id,
            tick,
            child_genome,
            child_position,
            has_space,
            config,
            DivisionSplitPolicy::default(),
        )
    }

    /// Divides a `ReadyToDivide` parent with an explicit child-share policy
    /// for energy and free matter pools (VIT-110, ADR-0019).
    ///
    /// With [`DivisionSplitPolicy::default`] this is identical to
    /// [`CellStore::divide`]. Both resulting cells must keep at least
    /// `min_daughter_energy_raw` after the split; otherwise the division is
    /// rejected atomically with `DivisionEnergyTooLow` and no state changes.
    #[allow(clippy::too_many_arguments)]
    pub fn divide_with_policy<F>(
        &mut self,
        parent_id: CellId,
        tick: Tick,
        child_genome: GenomeId,
        child_position: Vec2,
        has_space: F,
        config: &CellConfig,
        policy: DivisionSplitPolicy,
    ) -> Result<DivisionOutcome, CellError>
    where
        F: FnOnce(&Cell) -> bool,
    {
        policy.validate()?;
        let parent = self
            .cells
            .get(&parent_id)
            .ok_or(CellError::CellNotFound(parent_id))?
            .clone();
        if !parent.is_alive() {
            return Err(CellError::CellDead(parent_id));
        }
        let (expires_tick, reserved_b_raw, reserved_m_raw) = match parent.lifecycle {
            LifecycleState::ReadyToDivide {
                expires_tick,
                reserved_b_raw,
                reserved_m_raw,
                ..
            } => (expires_tick, reserved_b_raw, reserved_m_raw),
            _ => return Err(CellError::NotReadyToDivide),
        };
        if tick >= expires_tick {
            if let Some(cell) = self.cells.get_mut(&parent_id) {
                cell.lifecycle = LifecycleState::Active;
            }
            return Err(CellError::ReservationExpired);
        }
        if reserved_b_raw > parent.b_raw || reserved_m_raw > parent.m_raw {
            return Err(CellError::ReservationInvariant);
        }

        let division_cost = i64::from(config.division_cost_raw.max(0));
        let min_daughter = i64::from(config.min_daughter_energy_raw.max(0));
        let required = division_cost + 2 * min_daughter;
        let available = i64::from(parent.energy_raw);
        if available < required {
            return Err(CellError::DivisionEnergyTooLow {
                required_raw: required,
                available_raw: available,
            });
        }
        let remaining = available - division_cost;
        let (parent_energy, child_energy) = policy.split_energy(remaining);
        if child_energy < min_daughter || parent_energy < min_daughter {
            return Err(CellError::DivisionEnergyTooLow {
                required_raw: required,
                available_raw: available,
            });
        }

        let (child_n, parent_n) = split_pool(parent.n_raw, policy.matter_child_share_q16);
        let (child_f, parent_f) = split_pool(parent.f_raw, policy.matter_child_share_q16);
        let (child_d, parent_d) = split_pool(parent.d_raw, policy.matter_child_share_q16);
        let (child_x, parent_x) = split_pool(parent.x_raw, policy.matter_child_share_q16);
        let parent_b = parent.b_raw - reserved_b_raw;
        let parent_m = parent.m_raw - reserved_m_raw;

        let prospective_id = self.peek_next_cell_id()?;
        let candidate = Cell {
            id: prospective_id,
            genome: child_genome,
            position: child_position,
            velocity: Vec2::ZERO,
            radius: parent.radius,
            energy_raw: child_energy as i32,
            n_raw: child_n,
            f_raw: child_f,
            b_raw: reserved_b_raw,
            m_raw: reserved_m_raw,
            d_raw: child_d,
            x_raw: child_x,
            age_ticks: 0,
            birth_tick: tick,
            birth_depth: parent.birth_depth.saturating_add(1),
            membrane_integrity_raw: config.max_membrane_integrity_raw.max(0),
            damage_raw: 0,
            envelope_q16: 0,
            envelope_integrity_q16: Q16_ONE_RAW,
            phenotype_maintained: false,
            light_accumulator_raw: 0,
            alive: true,
            lifecycle: LifecycleState::Active,
            bond_slots: [None; BOND_SLOTS],
        };

        if !has_space(&candidate) {
            return Err(CellError::NoSpace);
        }

        let child_id = self.allocate_id()?;
        if child_id != prospective_id {
            return Err(CellError::InvalidLifecycle(
                "cell id allocator changed during division",
            ));
        }

        let mutated = child_genome != parent.genome;
        let parent_cell = self
            .cells
            .get_mut(&parent_id)
            .ok_or(CellError::CellNotFound(parent_id))?;
        parent_cell.energy_raw = parent_energy as i32;
        parent_cell.n_raw = parent_n;
        parent_cell.f_raw = parent_f;
        parent_cell.b_raw = parent_b;
        parent_cell.m_raw = parent_m;
        parent_cell.d_raw = parent_d;
        parent_cell.x_raw = parent_x;
        parent_cell.lifecycle = LifecycleState::Active;

        self.cells.insert(child_id, candidate.clone());

        Ok(DivisionOutcome {
            parent_id,
            child: candidate,
            mutated,
        })
    }

    /// Creates a deterministic sorted in-memory snapshot.
    pub fn snapshot(&self) -> CellStoreSnapshot {
        CellStoreSnapshot {
            next_cell_id: self.next_cell_id,
            cells: self.cells_sorted(),
        }
    }

    /// Restores a store from a snapshot, validating unique sorted ids and the
    /// next-id invariant.
    pub fn restore(snapshot: CellStoreSnapshot) -> Result<Self, CellError> {
        let mut cells = BTreeMap::new();
        let mut previous: Option<CellId> = None;
        for cell in snapshot.cells {
            if previous.is_some_and(|prev| cell.id <= prev) {
                return Err(CellError::DuplicateCellId(cell.id));
            }
            previous = Some(cell.id);
            let id = cell.id;
            if cells.insert(id, cell).is_some() {
                return Err(CellError::DuplicateCellId(id));
            }
        }
        let max_id = cells.keys().next_back().map_or(0, |id| id.raw());
        if snapshot.next_cell_id <= max_id {
            return Err(CellError::InvalidNextCellId {
                next: snapshot.next_cell_id,
                max: max_id,
            });
        }
        Ok(Self {
            cells,
            next_cell_id: snapshot.next_cell_id,
        })
    }
}

/// Splits a pool by a Q16.16 child share into `(child, parent = remainder)`.
///
/// The legacy default share `0.5` yields `child = floor(raw / 2)`.
fn split_pool(raw: i32, child_share_q16: i32) -> (i32, i32) {
    let child = ((i128::from(raw) * i128::from(child_share_q16))
        / i128::from(DIVISION_SHARE_ONE_Q16)) as i32;
    (child, raw - child)
}

/// Returns the child's share of `amount` (Q16.16 share) truncated toward zero.
fn share_of(amount: i64, child_share_q16: i32) -> i64 {
    ((i128::from(amount) * i128::from(child_share_q16)) / i128::from(DIVISION_SHARE_ONE_Q16)) as i64
}

//! Cell lifecycle states and transition results.

use vitagene_core::Tick;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeathCause {
    /// The cell could not pay mandatory base-tick maintenance.
    MaintenanceUnpaid,
    /// The membrane integrity reached zero.
    MembraneRuptured,
    /// Accumulated damage exceeded the viability limit.
    DamageLimitExceeded,
    /// Structural biomass collapsed below the viability limit.
    BiomassCollapsed,
    /// An environmental hazard or scripted event killed the cell.
    Environmental,
    /// Local toxin field exposure reached the lethal damage threshold.
    ToxinDamage,
    /// An explicit user/administrative command killed the cell.
    UserCommand,
}

impl DeathCause {
    /// Stable lowercase identifier for logs and snapshots.
    pub const fn name(self) -> &'static str {
        match self {
            DeathCause::MaintenanceUnpaid => "maintenance_unpaid",
            DeathCause::MembraneRuptured => "membrane_ruptured",
            DeathCause::DamageLimitExceeded => "damage_limit_exceeded",
            DeathCause::BiomassCollapsed => "biomass_collapsed",
            DeathCause::Environmental => "environmental",
            DeathCause::ToxinDamage => "toxin_damage",
            DeathCause::UserCommand => "user_command",
        }
    }
}

/// Cell lifecycle state.
///
/// `Replicating` and `ReadyToDivide` carry the reserved biomass/membrane
/// amounts in raw Q16.16 `q` units. Reserves remain inside the cell's `b_raw`
/// / `m_raw` pools (counted once in every audit) and are only moved to the
/// child on successful division, or released in place on cancellation/timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleState {
    /// Normal active cell.
    Active,
    /// Genome copy in progress.
    Replicating {
        /// Base tick when replication started.
        started_tick: Tick,
        /// Length of the genome being copied, in instructions.
        genome_len_instructions: u32,
        /// Copy duration in base ticks (`2 * ceil(L / 12)` by default).
        duration_ticks: u32,
        /// Elapsed copy ticks recorded by the last advance call.
        elapsed_ticks: u32,
        /// Biomass reserved for the daughter (raw Q16.16 q).
        reserved_b_raw: i32,
        /// Membrane reserved for the daughter (raw Q16.16 q).
        reserved_m_raw: i32,
    },
    /// Copy complete; waiting for space and a successful division.
    ReadyToDivide {
        /// Base tick when replication started.
        started_tick: Tick,
        /// Base tick when the copy completed.
        ready_tick: Tick,
        /// Base tick at which the reservation expires (`ready_tick + timeout`).
        expires_tick: Tick,
        /// Length of the copied genome, in instructions.
        genome_len_instructions: u32,
        /// Copy duration in base ticks.
        duration_ticks: u32,
        /// Biomass reserved for the daughter (raw Q16.16 q).
        reserved_b_raw: i32,
        /// Membrane reserved for the daughter (raw Q16.16 q).
        reserved_m_raw: i32,
    },
    /// Cell is dead (normally removed from the store by `kill_cell`).
    Dead {
        /// Cause of death.
        cause: DeathCause,
    },
}

impl LifecycleState {
    /// Returns `true` for the `Active` state.
    pub const fn is_active(&self) -> bool {
        matches!(self, LifecycleState::Active)
    }

    /// Returns `true` for the `Replicating` state.
    pub const fn is_replicating(&self) -> bool {
        matches!(self, LifecycleState::Replicating { .. })
    }

    /// Returns `true` for the `ReadyToDivide` state.
    pub const fn is_ready_to_divide(&self) -> bool {
        matches!(self, LifecycleState::ReadyToDivide { .. })
    }

    /// Returns `true` for the `Dead` state.
    pub const fn is_dead(&self) -> bool {
        matches!(self, LifecycleState::Dead { .. })
    }

    /// Reserved biomass raw amount (0 outside replication states).
    pub const fn reserved_b_raw(&self) -> i32 {
        match self {
            LifecycleState::Replicating { reserved_b_raw, .. }
            | LifecycleState::ReadyToDivide { reserved_b_raw, .. } => *reserved_b_raw,
            LifecycleState::Active | LifecycleState::Dead { .. } => 0,
        }
    }

    /// Reserved membrane raw amount (0 outside replication states).
    pub const fn reserved_m_raw(&self) -> i32 {
        match self {
            LifecycleState::Replicating { reserved_m_raw, .. }
            | LifecycleState::ReadyToDivide { reserved_m_raw, .. } => *reserved_m_raw,
            LifecycleState::Active | LifecycleState::Dead { .. } => 0,
        }
    }
}

/// Outcome of [`crate::Cell::start_replication`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicationStart {
    /// Base tick when replication started.
    pub started_tick: Tick,
    /// Genome length in instructions.
    pub genome_len_instructions: u32,
    /// Copy duration in base ticks.
    pub duration_ticks: u32,
    /// Copying energy charged immediately (non-refundable).
    pub copy_cost_raw: i64,
    /// Biomass reserved for the child (raw Q16.16 q).
    pub reserved_b_raw: i32,
    /// Membrane reserved for the child (raw Q16.16 q).
    pub reserved_m_raw: i32,
}

/// Result of advancing the replication state machine by a base tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicationAdvance {
    /// The cell is not replicating and not ready to divide.
    NotReplicating,
    /// Copying is still in progress.
    InProgress {
        /// Elapsed base ticks capped at duration.
        elapsed_ticks: u32,
        /// Total duration in base ticks.
        duration_ticks: u32,
    },
    /// Copy is complete and the cell is ready to divide.
    Ready {
        /// Base tick when the copy completed.
        ready_tick: Tick,
        /// Base tick when the reservation expires.
        expires_tick: Tick,
    },
    /// The reservation expired and reserves were released in place.
    TimedOut {
        /// Biomass released from the reservation (still in `b_raw`).
        released_b_raw: i32,
        /// Membrane released from the reservation (still in `m_raw`).
        released_m_raw: i32,
    },
}

/// Result of cancelling an active replication or ready reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicationCancellation {
    /// Released biomass raw amount (stays in `b_raw`).
    pub released_b_raw: i32,
    /// Released membrane raw amount (stays in `m_raw`).
    pub released_m_raw: i32,
    /// Energy refunded; always zero because copy cost is non-refundable.
    pub energy_refunded_raw: i64,
}

/// Result of a successful envelope + cell repair action (`REPAIR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeRepairOutcome {
    /// Wall integrity restored (raw Q16.16 integrity units).
    pub envelope_repaired_raw: i32,
    /// Cell damage repaired (raw Q16.16 damage units).
    pub cell_repaired_raw: i32,
    /// Energy charged for the combined repair (raw energy).
    pub energy_paid_raw: i32,
}

/// Result of a successful repair operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepairOutcome {
    /// Damage actually removed (raw Q16.16 damage units).
    pub repaired_raw: i32,
    /// Energy charged for the repair (raw Q16.16 energy).
    pub energy_paid_raw: i32,
}

/// Result of [crate::Cell::preview_death] / [crate::CellStore::kill_cell].
///
/// All matter fields are raw Q16.16 `q` units; energy fields are raw Q16.16
/// energy units (`1u = 256 raw`). The cell and store report the isolated
/// cell's potential. The scheduler reports its contribution to the world
/// relative to the same background stock before and after the return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeathOutcome {
    /// Id of the dead cell.
    pub cell_id: vitagene_core::CellId,
    /// Cause of death.
    pub cause: DeathCause,
    /// Matter returned to the detritus pool: `B + M + M_env(wall) + F + D`.
    pub to_detritus_q: i64,
    /// Matter returned to the nutrient field (`N`).
    pub to_field_nutrients_q: i64,
    /// Matter returned to the toxin field (`X`).
    pub to_field_toxin_q: i64,
    /// Irreversible heat: remaining free energy plus the `F -> D` chemical
    /// potential difference (16u per full q of F; exact integer rounding).
    pub heat_raw: i64,
    /// Total cell matter before death (raw q).
    pub matter_in_raw: i64,
    /// Total matter returned to pools (raw q).
    pub matter_out_raw: i64,
    /// Total cell energy + matter potential before death (raw energy).
    pub energy_in_raw: i64,
    /// Potential returned to pools + heat after death (raw energy).
    pub energy_out_raw: i64,
}

impl DeathOutcome {
    /// Returns `true` when all cell matter is accounted for exactly.
    pub const fn is_matter_conserved(&self) -> bool {
        self.matter_in_raw == self.matter_out_raw
    }

    /// Returns `true` when cell energy + chemical potential is accounted for
    /// exactly as returned potential plus heat.
    pub const fn is_energy_conserved(&self) -> bool {
        self.energy_in_raw == self.energy_out_raw
    }

    /// Returns `true` when both matter and energy balances close exactly.
    pub const fn is_conserved(&self) -> bool {
        self.is_matter_conserved() && self.is_energy_conserved()
    }
}

/// Result of charging base-tick maintenance through the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaintenanceOutcome {
    /// Maintenance was paid from free energy.
    Paid {
        /// Amount charged (raw energy).
        cost_raw: i32,
    },
    /// The cell could not pay and was removed by death.
    Died(DeathOutcome),
}

//! Canonical action envelopes, conflict policy and reservation ledger
//! (ADR-0010).
//!
//! GeneVM emits typed [`ActionIntent`] values into a per-cell buffer. The
//! scheduler wraps each intent in an [`ActionEnvelope`] carrying stable
//! provenance independent of execution layout:
//! `(tick, phase, source_cell, source_gene_reference,
//! source_instruction_address, action_ordinal, kind, target, payload,
//! reservation_ref)`. The typed [`ActionIntent`] is the canonical payload;
//! [`ActionEnvelope::kind`], [`ActionEnvelope::target`] and
//! [`ActionEnvelope::payload_bytes`] expose the canonical projections without
//! changing the 45-op ISA or `ActionIntent`.
//!
//! Conflict policy v1: **action priority descending, then source `CellId`
//! ascending, then originating tick ascending, then `action_ordinal`
//! ascending**. A canonical intent-bytes tie-breaker makes the order a strict
//! total order even for manually constructed envelopes with duplicate keys, so
//! resolving a shuffled input produces the same outcome.
//!
//! `source_gene_reference`, `source_instruction_address` and `reservation_ref`
//! are optional metadata populated honestly by the scheduler/trace layer. The
//! current ISA v1 VM API (`run_tick`/`run_tick_summary`) does not expose the
//! emitting gene/instruction per intent, so the scheduler deliberately keeps
//! them `None` ("Unavailable") instead of inventing an origin. Debugger traces
//! are opt-in and diagnostic and never alter authoritative envelopes.
//!
//! Multi-object conflicts (`ATTACH`, `TRANSFER`, `DIVIDE`, contact
//! attack/defense) are resolved in that canonical order and acquire their
//! concrete resource/attachment reservations through [`ReservationLedger`]
//! before mutation. All-or-nothing reservation batches, settle-on-success and
//! release-on-rejection keep concurrent intents from double-spending energy,
//! matter pools, bond slots or division slots and leave rejected operations
//! without partial mutation.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use vitagene_core::{CellId, Tick};
use vitagene_genevm::ActionIntent;
use vitagene_metabolism::{MetabolicError, ReactionCatalog, ResourceKind};
use vitagene_replay::Phase;

/// Priority of `ABSORB` intents (highest; acquisition is resolved first).
pub const PRIORITY_ABSORB: u8 = 90;
/// Priority of `SYNTHESIZE` intents.
pub const PRIORITY_SYNTHESIZE: u8 = 80;
/// Priority of `CONVERT` intents.
pub const PRIORITY_CONVERT: u8 = 70;
/// Priority of `REPAIR` intents.
pub const PRIORITY_REPAIR: u8 = 60;
/// Priority of `REPLICATE` intents.
pub const PRIORITY_REPLICATE: u8 = 50;
/// Priority of `DIVIDE` intents.
pub const PRIORITY_DIVIDE: u8 = 40;

/// Canonical envelope of one intent emitted by a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEnvelope {
    /// Tick in which the intent was emitted.
    pub tick: Tick,
    /// Phase within the tick (always [`Phase::TICK`] for VM intents in v1).
    pub phase: Phase,
    /// Source cell (`CellId` is the stable conflict tie-breaker).
    pub source_cell: CellId,
    /// Gene index that emitted the intent, when the VM exposes it.
    pub source_gene_reference: Option<u16>,
    /// Instruction address within the gene, when the VM exposes it.
    pub source_instruction_address: Option<u16>,
    /// Ordinal of the intent in the source cell's per-tick action buffer.
    pub action_ordinal: u16,
    /// Typed intent emitted by the VM.
    pub intent: ActionIntent,
    /// Optional reservation reference for future resource-reservation tracking.
    pub reservation_ref: Option<u64>,
}

/// Canonical semantic target projection of an intent.
///
/// This is derived from [`ActionIntent`] and never changes the intent payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActionTarget {
    /// Intent has no target object.
    None,
    /// Signal/channel id (`Emit`, `Receive`, `Absorb`, `Synthesize`).
    Channel(u8),
    /// Contact/partner selector (`Attach`, `Detach`, `Digest`, `Puncture`,
    /// `Exchange`).
    CellSelector(i32),
    /// Substance channel transferred to a partner selector (`Transfer`).
    SubstanceTarget {
        /// Transferred resource channel.
        substance: u8,
        /// Partner selector.
        target: i32,
    },
    /// Target gene index (`Express`, `Silence`).
    Gene(u16),
    /// Integration locus (`Integrate`).
    Locus(u16),
}

/// Returns the canonical semantic target projection of an intent.
pub const fn action_target(intent: &ActionIntent) -> ActionTarget {
    match *intent {
        ActionIntent::Absorb { channel, .. }
        | ActionIntent::Synthesize {
            product: channel, ..
        } => ActionTarget::Channel(channel),
        ActionIntent::Emit { channel, .. } | ActionIntent::Receive { slot: channel } => {
            ActionTarget::Channel(channel)
        }
        ActionIntent::Attach { target }
        | ActionIntent::Detach { target }
        | ActionIntent::Digest { target, .. }
        | ActionIntent::Puncture { target }
        | ActionIntent::Exchange { partner: target } => ActionTarget::CellSelector(target),
        ActionIntent::Transfer {
            substance, target, ..
        } => ActionTarget::SubstanceTarget { substance, target },
        ActionIntent::Express { gene } | ActionIntent::Silence { gene } => ActionTarget::Gene(gene),
        ActionIntent::Integrate { locus } => ActionTarget::Locus(locus),
        ActionIntent::Move { .. }
        | ActionIntent::Rotate { .. }
        | ActionIntent::Thrust { .. }
        | ActionIntent::Convert { .. }
        | ActionIntent::Replicate
        | ActionIntent::Divide
        | ActionIntent::Repair { .. }
        | ActionIntent::Reinforce { .. } => ActionTarget::None,
    }
}

/// Multi-object conflict cluster class of an intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActionConflictClass {
    /// Bond/attachment state (`ATTACH`/`DETACH`, pair and bond-slot use).
    Attachment,
    /// Bond-gated substance transfer (`TRANSFER`, donor pool and receiver
    /// capacity).
    Transfer,
    /// Division/replication lifecycle requests (`DIVIDE`/`REPLICATE`,
    /// daughter placement and reserved pools).
    Division,
    /// Contact attack/defense intents (`DIGEST`, `PUNCTURE`, `REINFORCE`).
    Contact,
}

/// Returns the multi-object conflict cluster class of an intent, if any.
///
/// Clusters are connected components over concrete cells/resource keys; the
/// scheduler always applies the canonical v1 order across and within clusters,
/// and concrete reservations prevent double-spending shared resources.
pub const fn action_conflict_class(intent: &ActionIntent) -> Option<ActionConflictClass> {
    match intent {
        ActionIntent::Attach { .. } | ActionIntent::Detach { .. } => {
            Some(ActionConflictClass::Attachment)
        }
        ActionIntent::Transfer { .. } => Some(ActionConflictClass::Transfer),
        ActionIntent::Divide | ActionIntent::Replicate => Some(ActionConflictClass::Division),
        ActionIntent::Digest { .. }
        | ActionIntent::Puncture { .. }
        | ActionIntent::Reinforce { .. } => Some(ActionConflictClass::Contact),
        _ => None,
    }
}

impl ActionEnvelope {
    /// Creates a minimal envelope for a VM-emitted intent in `tick`.
    pub fn new(tick: Tick, source_cell: CellId, action_ordinal: u16, intent: ActionIntent) -> Self {
        Self {
            tick,
            phase: Phase::TICK,
            source_cell,
            source_gene_reference: None,
            source_instruction_address: None,
            action_ordinal,
            intent,
            reservation_ref: None,
        }
    }

    /// Attaches optional trace/provenance metadata (used by restore and
    /// debugger/trace tooling; VM v1 leaves origin fields `None`).
    pub fn with_provenance(
        mut self,
        source_gene_reference: Option<u16>,
        source_instruction_address: Option<u16>,
        reservation_ref: Option<u64>,
    ) -> Self {
        self.source_gene_reference = source_gene_reference;
        self.source_instruction_address = source_instruction_address;
        self.reservation_ref = reservation_ref;
        self
    }

    /// Stable kind name of the canonical payload (`ActionIntent`).
    pub fn kind(&self) -> &'static str {
        self.intent.name()
    }

    /// Canonical target projection of the payload.
    pub fn target(&self) -> ActionTarget {
        action_target(&self.intent)
    }

    /// Canonical typed payload (unchanged `ActionIntent`).
    pub fn payload(&self) -> &ActionIntent {
        &self.intent
    }

    /// Canonical platform-independent payload bytes (same encoding as
    /// [`encode_envelope`]).
    pub fn payload_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        encode_intent(&self.intent, &mut out);
        out
    }

    /// Conflict resolution priority (higher is resolved first).
    pub fn priority(&self) -> u8 {
        intent_priority(&self.intent)
    }
}

/// Returns the v1 conflict priority of an intent (higher resolved first).
pub const fn intent_priority(intent: &ActionIntent) -> u8 {
    match intent {
        ActionIntent::Absorb { .. } => PRIORITY_ABSORB,
        ActionIntent::Synthesize { .. } => PRIORITY_SYNTHESIZE,
        ActionIntent::Convert { .. } => PRIORITY_CONVERT,
        ActionIntent::Repair { .. } => PRIORITY_REPAIR,
        ActionIntent::Replicate => PRIORITY_REPLICATE,
        ActionIntent::Divide => PRIORITY_DIVIDE,
        _ => 0,
    }
}

/// Orders envelopes into the canonical deterministic resolution order.
///
/// Order: priority descending, `source_cell` ascending, emitted tick
/// ascending, `action_ordinal` ascending, phase ascending, canonical intent
/// bytes ascending. The comparator is independent of the input order except
/// for envelopes with identical keys and identical canonical payload (which
/// are indistinguishable).
pub fn order_action_envelopes(envelopes: &mut [ActionEnvelope]) {
    envelopes.sort_by(|a, b| {
        b.priority()
            .cmp(&a.priority())
            .then_with(|| a.source_cell.cmp(&b.source_cell))
            .then_with(|| a.tick.cmp(&b.tick))
            .then_with(|| a.action_ordinal.cmp(&b.action_ordinal))
            .then_with(|| a.phase.code().cmp(&b.phase.code()))
            .then_with(|| {
                if a.intent == b.intent
                    && a.source_gene_reference == b.source_gene_reference
                    && a.source_instruction_address == b.source_instruction_address
                    && a.reservation_ref == b.reservation_ref
                {
                    return std::cmp::Ordering::Equal;
                }
                let mut left = Vec::with_capacity(24);
                let mut right = Vec::with_capacity(24);
                encode_envelope(a, &mut left);
                encode_envelope(b, &mut right);
                left.cmp(&right)
            })
    });
}

/// VM lanes and the deterministic worker merge emit cells in ascending ID
/// order. Keeping each priority together preserves that order. The normal
/// comparator handles exceptional ties (e.g. saturated ordinals) and unsorted
/// inputs while taking a single linear pass over an already sorted bucket.
#[derive(Default)]
pub(crate) struct VmActionBatch {
    buckets: BTreeMap<std::cmp::Reverse<u8>, Vec<ActionEnvelope>>,
}

impl VmActionBatch {
    pub(crate) fn push(&mut self, action: ActionEnvelope) {
        self.buckets
            .entry(std::cmp::Reverse(action.priority()))
            .or_default()
            .push(action);
    }

    pub(crate) fn ordered(&mut self) -> impl Iterator<Item = &ActionEnvelope> {
        for bucket in self.buckets.values_mut() {
            order_action_envelopes(bucket);
        }
        self.buckets.values().flatten()
    }
}

/// True for intents handled by the metabolism subsystem (`ABSORB`,
/// `SYNTHESIZE`, `CONVERT`).
pub const fn is_metabolic_intent(intent: &ActionIntent) -> bool {
    matches!(
        intent,
        ActionIntent::Absorb { .. }
            | ActionIntent::Synthesize { .. }
            | ActionIntent::Convert { .. }
    )
}

/// Per-metabolic-tick deduplication key: one absorption per resource channel
/// and one full `1q` quantum per reaction kind per cell and metabolic tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetabolicKey {
    /// Absorption from `channel` (`N/F/D/X` resource id `0..=5`).
    Absorb(u8),
    /// Reaction id from the v1 reaction catalog (`0..=8`).
    Reaction(u8),
}

/// Resolves the canonical deduplication key of a metabolic intent.
///
/// Channel bytes are the `vitagene-metabolism` v1 resource namespace:
/// `0 = N`, `1 = F`, `2 = B`, `3 = M`, `4 = D`, `5 = X`. Other channel ids
/// (including genome `Channel::Biomass = 6`, which is not the metabolism
/// `Biomass = 2` channel) are rejected atomically with
/// [`MetabolicError::UnsupportedChannel`].
pub fn metabolic_key(
    catalog: &ReactionCatalog,
    intent: &ActionIntent,
) -> Result<MetabolicKey, MetabolicError> {
    match *intent {
        ActionIntent::Absorb { channel, .. } => {
            ResourceKind::from_channel(channel)
                .ok_or(MetabolicError::UnsupportedChannel(channel))?;
            Ok(MetabolicKey::Absorb(channel))
        }
        ActionIntent::Synthesize { product, .. } => {
            let resource = ResourceKind::from_channel(product)
                .ok_or(MetabolicError::UnsupportedChannel(product))?;
            Ok(MetabolicKey::Reaction(catalog.find_synthesis(resource)?))
        }
        ActionIntent::Convert { from, to, .. } => {
            let from_resource =
                ResourceKind::from_channel(from).ok_or(MetabolicError::UnsupportedChannel(from))?;
            let to_resource =
                ResourceKind::from_channel(to).ok_or(MetabolicError::UnsupportedChannel(to))?;
            Ok(MetabolicKey::Reaction(
                catalog.find_conversion(from_resource, to_resource)?,
            ))
        }
        ref other => Err(MetabolicError::UnsupportedIntent {
            action: other.name(),
        }),
    }
}

/// Appends a canonical, platform-independent encoding of one envelope to
/// `out` (used by the state hash for pending intents and in tests).
pub fn encode_envelope(envelope: &ActionEnvelope, out: &mut Vec<u8>) {
    out.extend_from_slice(&envelope.tick.get().to_le_bytes());
    out.push(envelope.phase.code());
    out.extend_from_slice(&envelope.source_cell.raw().to_le_bytes());
    match envelope.source_gene_reference {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
    match envelope.source_instruction_address {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&envelope.action_ordinal.to_le_bytes());
    encode_intent(&envelope.intent, out);
    match envelope.reservation_ref {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
}

/// Appends a canonical encoding of an [`ActionIntent`] to `out`.
pub fn encode_intent(intent: &ActionIntent, out: &mut Vec<u8>) {
    match *intent {
        ActionIntent::Move { heading, distance } => {
            out.push(0);
            out.extend_from_slice(&heading.to_le_bytes());
            out.extend_from_slice(&distance.to_le_bytes());
        }
        ActionIntent::Rotate { delta } => {
            out.push(1);
            out.extend_from_slice(&delta.to_le_bytes());
        }
        ActionIntent::Thrust { force } => {
            out.push(2);
            out.extend_from_slice(&force.to_le_bytes());
        }
        ActionIntent::Absorb { channel, amount } => {
            out.push(3);
            out.push(channel);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Synthesize { product, amount } => {
            out.push(4);
            out.push(product);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Convert { from, to, amount } => {
            out.push(5);
            out.push(from);
            out.push(to);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Emit { channel, strength } => {
            out.push(6);
            out.push(channel);
            out.extend_from_slice(&strength.to_le_bytes());
        }
        ActionIntent::Receive { slot } => {
            out.push(7);
            out.push(slot);
        }
        ActionIntent::Attach { target } => {
            out.push(8);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Detach { target } => {
            out.push(9);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Transfer {
            substance,
            amount,
            target,
        } => {
            out.push(10);
            out.push(substance);
            out.extend_from_slice(&amount.to_le_bytes());
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Replicate => out.push(11),
        ActionIntent::Divide => out.push(12),
        ActionIntent::Express { gene } => {
            out.push(13);
            out.extend_from_slice(&gene.to_le_bytes());
        }
        ActionIntent::Silence { gene } => {
            out.push(14);
            out.extend_from_slice(&gene.to_le_bytes());
        }
        ActionIntent::Repair { amount } => {
            out.push(15);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Reinforce { amount } => {
            out.push(16);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Digest { target, amount } => {
            out.push(17);
            out.extend_from_slice(&target.to_le_bytes());
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Puncture { target } => {
            out.push(18);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Exchange { partner } => {
            out.push(19);
            out.extend_from_slice(&partner.to_le_bytes());
        }
        ActionIntent::Integrate { locus } => {
            out.push(20);
            out.extend_from_slice(&locus.to_le_bytes());
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic resource / attachment reservation ledger
// ---------------------------------------------------------------------------

/// Kind of one scheduler reservation (stable wire code `0..=7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum ReservationKind {
    /// Energy reserved from a source cell's free energy.
    EnergyDebit = 0,
    /// Matter channel reserved from a source cell's internal pool.
    PoolDebit = 1,
    /// Free capacity reserved on a target cell's matter channel.
    PoolCredit = 2,
    /// One free bond slot reserved on a cell.
    BondSlot = 3,
    /// Pending directional `ATTACH` reservation from source to partner.
    Attachment = 4,
    /// Pending division/replication slot reserved for a parent cell.
    Division = 5,
    /// Contact attack marker/reservation (`DIGEST`/`PUNCTURE`).
    ContactAttack = 6,
    /// Contact defense reservation (`REINFORCE`/toxin excretion marker).
    ContactDefense = 7,
}

impl ReservationKind {
    /// Stable wire code.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Decodes a stable wire code.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::EnergyDebit),
            1 => Some(Self::PoolDebit),
            2 => Some(Self::PoolCredit),
            3 => Some(Self::BondSlot),
            4 => Some(Self::Attachment),
            5 => Some(Self::Division),
            6 => Some(Self::ContactAttack),
            7 => Some(Self::ContactDefense),
            _ => None,
        }
    }
}

/// Concrete conflict/resource key of a reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReservationKey {
    /// Energy debit reserved on `cell`.
    EnergyDebit(CellId),
    /// Matter debit reserved on `cell` channel `channel` (`0..=5`).
    PoolDebit {
        /// Cell whose internal pool is reserved.
        cell: CellId,
        /// Metabolism resource channel.
        channel: u8,
    },
    /// Matter credit capacity reserved on `cell` channel `channel` (`0..=5`).
    PoolCredit {
        /// Target cell whose free capacity is reserved.
        cell: CellId,
        /// Metabolism resource channel.
        channel: u8,
    },
    /// Free bond slot reserved on `cell`.
    BondSlot(CellId),
    /// Directional pending attach reservation `source -> target`.
    Attachment {
        /// Requesting cell.
        source: CellId,
        /// Desired partner cell.
        target: CellId,
    },
    /// Pending divide request slot on `parent`.
    Division(CellId),
    /// Contact attack reservation from `source` onto `target`.
    ContactAttack {
        /// Attacking cell.
        source: CellId,
        /// Target cell.
        target: CellId,
    },
    /// Contact defense/self-protection reservation on `cell`.
    ContactDefense(CellId),
}

impl ReservationKey {
    /// Reservation kind matching this key.
    pub const fn kind(self) -> ReservationKind {
        match self {
            Self::EnergyDebit(_) => ReservationKind::EnergyDebit,
            Self::PoolDebit { .. } => ReservationKind::PoolDebit,
            Self::PoolCredit { .. } => ReservationKind::PoolCredit,
            Self::BondSlot(_) => ReservationKind::BondSlot,
            Self::Attachment { .. } => ReservationKind::Attachment,
            Self::Division(_) => ReservationKind::Division,
            Self::ContactAttack { .. } => ReservationKind::ContactAttack,
            Self::ContactDefense(_) => ReservationKind::ContactDefense,
        }
    }

    /// Primary cell whose pool/slot this key reserves.
    pub const fn cell(self) -> CellId {
        match self {
            Self::EnergyDebit(cell)
            | Self::PoolDebit { cell, .. }
            | Self::PoolCredit { cell, .. }
            | Self::BondSlot(cell)
            | Self::Division(cell)
            | Self::ContactDefense(cell) => cell,
            Self::Attachment { source, .. } | Self::ContactAttack { source, .. } => source,
        }
    }

    /// Target cell for pair keys, if any.
    pub const fn target_cell(self) -> Option<CellId> {
        match self {
            Self::PoolCredit { cell, .. } => Some(cell),
            Self::Attachment { target, .. } | Self::ContactAttack { target, .. } => Some(target),
            _ => None,
        }
    }

    /// Resource channel for pool keys, if any.
    pub const fn channel(self) -> Option<u8> {
        match self {
            Self::PoolDebit { channel, .. } | Self::PoolCredit { channel, .. } => Some(channel),
            _ => None,
        }
    }

    /// True when the key directly touches `cell`.
    pub const fn involves_cell(self, cell: CellId) -> bool {
        match self {
            Self::EnergyDebit(c)
            | Self::PoolDebit { cell: c, .. }
            | Self::PoolCredit { cell: c, .. }
            | Self::BondSlot(c)
            | Self::Division(c)
            | Self::ContactDefense(c) => c.raw() == cell.raw(),
            Self::Attachment { source, target } | Self::ContactAttack { source, target } => {
                source.raw() == cell.raw() || target.raw() == cell.raw()
            }
        }
    }
}

/// One requested reservation in an all-or-nothing batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservationRequest {
    /// Concrete resource/attachment key.
    pub key: ReservationKey,
    /// Reserved amount in raw units (`>= 0`; `1` for slots/markers).
    pub amount_raw: i64,
}

impl ReservationRequest {
    /// Creates one reservation request.
    pub const fn new(key: ReservationKey, amount_raw: i64) -> Self {
        Self { key, amount_raw }
    }
}

/// One active reservation entry with stable provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reservation {
    /// Stable reservation id (`reservation_ref` in trace envelopes).
    pub id: u64,
    /// Tick in which the reservation was acquired.
    pub tick: Tick,
    /// Phase within the tick.
    pub phase: Phase,
    /// Source cell/request owner.
    pub source_cell: CellId,
    /// Source action ordinal within the cell/tick buffer.
    pub action_ordinal: u16,
    /// Concrete resource/attachment key.
    pub key: ReservationKey,
    /// Reserved amount in raw units.
    pub amount_raw: i64,
}

/// Errors returned by reservation ledger operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationError {
    /// Amounts must be non-negative.
    NegativeAmount,
    /// Reservation id/counter space exhausted.
    CounterOverflow,
    /// Restored ledger invariants were violated.
    InvalidLedger(&'static str),
}

/// Deterministic reservation ledger (ids ordered by `BTreeMap`).
///
/// Entries are authoritative scheduler/trace state; the active entries and
/// monotonic `next_id`/settle/release counters are persisted in the v2
/// snapshot action-state extension. Resource keys aggregate reserved amounts
/// so callers can check `available - reserved >= requested` before acquiring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationLedger {
    next_id: u64,
    entries: BTreeMap<u64, Reservation>,
    // Derived only from active entries. A key can have several IDs, including
    // those with a zero amount, which are absent from the positive totals.
    by_key: BTreeSet<(ReservationKey, u64)>,
    // Only positive sums. A zero-amount reservation still owns an entry and
    // an ID; completed contacts must not retain every historical pair.
    totals: BTreeMap<ReservationKey, i64>,
    settled: u64,
    released: u64,
}

impl Default for ReservationLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl ReservationLedger {
    /// Creates an empty ledger with reservation ids starting at `1`.
    pub fn new() -> Self {
        Self {
            next_id: 1,
            entries: BTreeMap::new(),
            by_key: BTreeSet::new(),
            totals: BTreeMap::new(),
            settled: 0,
            released: 0,
        }
    }

    /// Rebuilds a ledger from persisted state (used by snapshot restore).
    pub fn from_parts(
        next_id: u64,
        settled: u64,
        released: u64,
        entries: Vec<Reservation>,
    ) -> Result<Self, ReservationError> {
        if next_id == 0 {
            return Err(ReservationError::InvalidLedger("next_id must be positive"));
        }
        let mut ledger = Self {
            next_id,
            entries: BTreeMap::new(),
            by_key: BTreeSet::new(),
            totals: BTreeMap::new(),
            settled,
            released,
        };
        for wa in entries.windows(2) {
            if wa[0].id >= wa[1].id {
                return Err(ReservationError::InvalidLedger(
                    "reservations must be strictly sorted by id",
                ));
            }
        }
        for reservation in entries {
            if reservation.id == 0 || reservation.id >= next_id {
                return Err(ReservationError::InvalidLedger(
                    "reservation id must be in 1..next_id",
                ));
            }
            if reservation.amount_raw < 0 {
                return Err(ReservationError::NegativeAmount);
            }
            if ledger.entries.contains_key(&reservation.id) {
                return Err(ReservationError::InvalidLedger("duplicate reservation id"));
            }
            let total = ledger
                .totals
                .get(&reservation.key)
                .copied()
                .unwrap_or(0)
                .checked_add(reservation.amount_raw)
                .ok_or(ReservationError::CounterOverflow)?;
            if total > 0 {
                ledger.totals.insert(reservation.key, total);
            }
            ledger.insert_active(reservation);
        }
        Ok(ledger)
    }

    /// Next reservation id that will be allocated.
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Number of settled reservations (lifetime monotonic counter).
    pub fn settled_count(&self) -> u64 {
        self.settled
    }

    /// Number of released reservations (lifetime monotonic counter).
    pub fn released_count(&self) -> u64 {
        self.released
    }

    /// Number of active reservations.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no reservation is active.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Active entries in ascending id order.
    pub fn entries(&self) -> impl Iterator<Item = &Reservation> {
        self.entries.values()
    }

    /// Looks up an active reservation by id.
    pub fn get(&self, id: u64) -> Option<&Reservation> {
        self.entries.get(&id)
    }

    /// Total reserved amount for an exact key.
    pub fn reserved(&self, key: &ReservationKey) -> i64 {
        self.totals.get(key).copied().unwrap_or(0)
    }

    /// Total reserved energy debit for `cell`.
    pub fn reserved_energy(&self, cell: CellId) -> i64 {
        self.reserved(&ReservationKey::EnergyDebit(cell))
    }

    /// Total reserved pool debit for `(cell, channel)`.
    pub fn reserved_pool_debit(&self, cell: CellId, channel: u8) -> i64 {
        self.reserved(&ReservationKey::PoolDebit { cell, channel })
    }

    /// Total reserved receiver capacity for `(cell, channel)`.
    pub fn reserved_pool_credit(&self, cell: CellId, channel: u8) -> i64 {
        self.reserved(&ReservationKey::PoolCredit { cell, channel })
    }

    /// Total reserved bond slots for `cell`.
    pub fn reserved_bond_slots(&self, cell: CellId) -> i64 {
        self.reserved(&ReservationKey::BondSlot(cell))
    }

    /// True when an active reservation with `key` exists.
    pub fn contains_key(&self, key: &ReservationKey) -> bool {
        self.first_id(*key).is_some()
    }

    fn insert_active(&mut self, reservation: Reservation) {
        self.by_key.insert((reservation.key, reservation.id));
        self.entries.insert(reservation.id, reservation);
    }

    fn first_id(&self, key: ReservationKey) -> Option<u64> {
        self.by_key
            .range((key, 0)..=(key, u64::MAX))
            .next()
            .map(|&(_, id)| id)
    }

    // Division and directed attachment lookups have one or two keys. Merge
    // the heads in ID order, just like scanning the authoritative ledger.
    pub(crate) fn settle_keys(&mut self, keys: &[ReservationKey]) -> usize {
        let before = self.len();
        while let Some(id) = keys.iter().filter_map(|&key| self.first_id(key)).min() {
            self.settle(id);
        }
        before - self.len()
    }

    pub(crate) fn release_keys(&mut self, keys: &[ReservationKey]) -> usize {
        let before = self.len();
        while let Some(id) = keys.iter().filter_map(|&key| self.first_id(key)).min() {
            self.release(id);
        }
        before - self.len()
    }

    // Division needs one marker per parent. It has no resource amount to
    // merge with an existing key and the caller never consumes the ID.
    pub(crate) fn ensure_division(
        &mut self,
        source_cell: CellId,
        tick: Tick,
        action_ordinal: u16,
    ) -> Result<(), ReservationError> {
        let key = ReservationKey::Division(source_cell);
        if self.contains_key(&key) {
            return Ok(());
        }
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(ReservationError::CounterOverflow)?;
        self.totals.insert(key, 1);
        self.insert_active(Reservation {
            id,
            tick,
            phase: Phase::TICK,
            source_cell,
            action_ordinal,
            key,
            amount_raw: 1,
        });
        Ok(())
    }

    pub(crate) fn release_divisions(&mut self) {
        let is_division = |r: &Reservation| matches!(r.key, ReservationKey::Division(_));
        if self.entries.values().all(is_division) {
            self.released = self.released.saturating_add(self.len() as u64);
            self.entries.clear();
            self.by_key.clear();
            self.totals.clear();
        } else {
            self.release_matching(is_division);
        }
    }

    /// Atomically acquires a batch of reservations in request order.
    ///
    /// On any validation or overflow error the ledger is unchanged and no id
    /// is consumed.
    pub fn reserve_batch(
        &mut self,
        requests: &[ReservationRequest],
        tick: Tick,
        phase: Phase,
        source_cell: CellId,
        action_ordinal: u16,
    ) -> Result<Vec<u64>, ReservationError> {
        if requests.iter().any(|request| request.amount_raw < 0) {
            return Err(ReservationError::NegativeAmount);
        }
        let count = u64::try_from(requests.len()).map_err(|_| ReservationError::CounterOverflow)?;
        let next_id = self
            .next_id
            .checked_add(count)
            .ok_or(ReservationError::CounterOverflow)?;
        let mut additions: BTreeMap<ReservationKey, i64> = BTreeMap::new();
        for request in requests {
            let entry = additions.entry(request.key).or_insert(0);
            *entry = entry
                .checked_add(request.amount_raw)
                .ok_or(ReservationError::CounterOverflow)?;
        }
        for (key, add) in &additions {
            self.totals
                .get(key)
                .copied()
                .unwrap_or(0)
                .checked_add(*add)
                .ok_or(ReservationError::CounterOverflow)?;
        }
        let mut ids = Vec::with_capacity(requests.len());
        for (index, request) in requests.iter().enumerate() {
            let id = self.next_id + index as u64;
            let reservation = Reservation {
                id,
                tick,
                phase,
                source_cell,
                action_ordinal,
                key: request.key,
                amount_raw: request.amount_raw,
            };
            if request.amount_raw > 0 {
                *self.totals.entry(request.key).or_insert(0) += request.amount_raw;
            }
            self.insert_active(reservation);
            ids.push(id);
        }
        self.next_id = next_id;
        Ok(ids)
    }

    /// Settles one active reservation (consumes it successfully).
    pub fn settle(&mut self, id: u64) -> Option<Reservation> {
        let reservation = self.entries.remove(&id)?;
        self.remove_indexes(&reservation);
        self.settled = self.settled.saturating_add(1);
        Some(reservation)
    }

    /// Releases one active reservation without consuming it.
    pub fn release(&mut self, id: u64) -> Option<Reservation> {
        let reservation = self.entries.remove(&id)?;
        self.remove_indexes(&reservation);
        self.released = self.released.saturating_add(1);
        Some(reservation)
    }

    /// Settles a batch of ids, returning how many were active.
    pub fn settle_batch(&mut self, ids: &[u64]) -> usize {
        ids.iter().filter_map(|id| self.settle(*id)).count()
    }

    /// Releases a batch of ids, returning how many were active.
    pub fn release_batch(&mut self, ids: &[u64]) -> usize {
        ids.iter().filter_map(|id| self.release(*id)).count()
    }

    /// Settles every active reservation matching `predicate`.
    pub fn settle_matching<F>(&mut self, predicate: F) -> usize
    where
        F: Fn(&Reservation) -> bool,
    {
        let ids: Vec<u64> = self
            .entries
            .values()
            .filter(|reservation| predicate(reservation))
            .map(|reservation| reservation.id)
            .collect();
        self.settle_batch(&ids)
    }

    /// Releases every active reservation matching `predicate`.
    pub fn release_matching<F>(&mut self, predicate: F) -> usize
    where
        F: Fn(&Reservation) -> bool,
    {
        let ids: Vec<u64> = self
            .entries
            .values()
            .filter(|reservation| predicate(reservation))
            .map(|reservation| reservation.id)
            .collect();
        self.release_batch(&ids)
    }

    /// Releases every reservation owned by or touching `cell` (death cleanup).
    pub fn release_involving_cell(&mut self, cell: CellId) -> usize {
        self.release_matching(|reservation| {
            reservation.source_cell == cell || reservation.key.involves_cell(cell)
        })
    }

    fn remove_indexes(&mut self, reservation: &Reservation) {
        self.by_key.remove(&(reservation.key, reservation.id));
        if let Entry::Occupied(mut total) = self.totals.entry(reservation.key) {
            *total.get_mut() -= reservation.amount_raw;
            if *total.get() == 0 {
                total.remove();
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/actions_tests.rs"]
mod tests;

//! Headless state and deterministic formatting for the desktop v2.1 debugger
//! queries: `GetCellVm` (VM, Regulation and Energy views) and `GetTraceV2`.
//!
//! The state is pure UI-local data: it only stores DTOs returned by the
//! read-only protocol v2.1 queries, correlates replies by `request_id` and
//! snapshot, throttles background refreshes while the world is running and
//! drops stale snapshot/epoch/revision replies explicitly. No mutation is ever
//! issued from this module.

use vitagene_protocol::BranchId;
use vitagene_protocol::sim::{SimErrorCode, SnapshotRefV1, SubscriptionId, TraceEntryV1};
use vitagene_protocol::sim_v2_queries::{
    ActionIntentPayloadV1, CellVmViewV1, SIM_V2_QUERY_FLAG_EQ, SIM_V2_QUERY_FLAG_GT,
    SIM_V2_QUERY_FLAG_LT, SIM_V2_QUERY_MEMORY_BYTES, SIM_V2_QUERY_REGISTER_COUNT, SimV2GeneState,
    SimV2IntentKind, SimV2PromoterReason, SimV2StopReason, SimV2VmFault, TraceEntryV2,
};

use crate::sim_bridge::{V2BridgeError, V2BridgeResult};

/// While running, background VM/TraceV2 refreshes are throttled to at most one
/// per this many committed ticks (~0.5 s at 60 Hz). Paused/step/keyframe
/// snapshots refresh immediately.
pub const DEBUGGER_V2_REFRESH_TICKS_RUNNING: u64 = 30;
/// Maximum trace pages fetched per refresh (same bound as the v1 path).
pub const DEBUGGER_V2_MAX_TRACE_PAGES_PER_REFRESH: u8 = 4;

/// Snapshot/selection key bound to one VM query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugQueryKey {
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub revision: u64,
    pub cell_id: u64,
}

impl DebugQueryKey {
    pub fn from_snapshot(snapshot: &SnapshotRefV1, cell_id: u64) -> Self {
        Self {
            world_epoch: snapshot.world_epoch,
            branch_id: snapshot.branch_id,
            tick: snapshot.tick,
            revision: snapshot.revision,
            cell_id,
        }
    }
}

/// One in-flight `GetCellVm` query correlated by request id and snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingVmQuery {
    pub request_id: u128,
    pub cell_id: u64,
    pub snapshot: SnapshotRefV1,
}

/// Snapshot/subscription key bound to one TraceV2 refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceQueryKey {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub revision: u64,
}

impl TraceQueryKey {
    pub fn from_snapshot(snapshot: &SnapshotRefV1, subscription_id: SubscriptionId) -> Self {
        Self {
            subscription_id,
            world_epoch: snapshot.world_epoch,
            branch_id: snapshot.branch_id,
            tick: snapshot.tick,
            revision: snapshot.revision,
        }
    }

    pub fn snapshot(&self) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            tick: self.tick,
            revision: self.revision,
            snapshot_token: None,
        }
    }
}

/// Current UI trace context used to reject replies for a superseded
/// subscription or world/branch context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceCurrentContext {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
}

/// One in-flight `GetTraceV2` page query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTraceV2Query {
    pub request_id: u128,
    pub subscription_id: SubscriptionId,
    pub snapshot: SnapshotRefV1,
    pub continuation: bool,
}

/// Result of correlating one VM query reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmReplyOutcome {
    Applied,
    StaleDropped,
    LateIgnored,
    Error(String),
}

/// Result of correlating one TraceV2 page reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceV2ReplyOutcome {
    Applied {
        next_cursor: Option<Vec<u8>>,
        continue_pages: bool,
    },
    StaleDropped,
    LateIgnored,
    Unsupported(String),
    Error(String),
}

/// Returns true for transient snapshot/busy errors that are expected while the
/// world advances and should trigger a fresh retry rather than an error flash.
pub fn is_transient_debug_error(error: &V2BridgeError) -> bool {
    error.is_core(SimErrorCode::StaleSnapshot)
        || error.is_core(SimErrorCode::StaleEpoch)
        || error.is_core(SimErrorCode::RevisionConflict)
        || error.is_core(SimErrorCode::Busy)
}

/// True when an error means the source does not implement v2.1 queries or the
/// subscription is unknown, so the UI should fall back to the v1 trace path.
pub fn is_unsupported_debug_error(error: &V2BridgeError) -> bool {
    error.is_core(SimErrorCode::UnsupportedVersion)
        || error.is_core(SimErrorCode::CheckpointUnavailable)
        || error.is_core(SimErrorCode::NotFound)
        || error.is_core(SimErrorCode::InvalidArgument)
        || error.is_core(SimErrorCode::InvalidState)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEnergySummary {
    pub samples: usize,
    pub latest_before_q16_16: i32,
    pub latest_after_q16_16: i32,
    pub delta_q16_16: i32,
}

/// Pure UI-local state for the v2.1 debugger queries.
#[derive(Debug, Clone, Default)]
pub struct DebuggerV2State {
    /// Latest committed `CellVmViewV1` for the selected cell.
    pub vm_view: Option<CellVmViewV1>,
    pub vm_pending: Option<PendingVmQuery>,
    /// Last requested key (throttle/dedupe); cleared on transient stale drops.
    pub vm_last_key: Option<DebugQueryKey>,
    pub vm_supported: Option<bool>,
    pub vm_last_error: Option<String>,
    pub vm_stale_dropped: u32,

    /// Latest `GetTraceV2` ring entries (strictly increasing `sequence`).
    pub trace_v2_entries: Vec<TraceEntryV2>,
    pub trace_v2_pending: Option<PendingTraceV2Query>,
    pub trace_v2_last_key: Option<TraceQueryKey>,
    pub trace_v2_capacity: Option<u32>,
    pub trace_v2_dropped_count: Option<u64>,
    pub trace_v2_supported: Option<bool>,
    pub trace_v2_fallback_reason: Option<String>,
    pub trace_v2_last_error: Option<String>,
    pub trace_v2_stale_dropped: u32,
    pub trace_v2_pages_in_refresh: u8,
}

impl DebuggerV2State {
    pub fn reset_vm(&mut self) {
        self.vm_view = None;
        self.vm_pending = None;
        self.vm_last_key = None;
        self.vm_supported = None;
        self.vm_last_error = None;
        self.vm_stale_dropped = 0;
    }

    pub fn reset_trace_v2(&mut self) {
        self.trace_v2_entries.clear();
        self.trace_v2_pending = None;
        self.trace_v2_last_key = None;
        self.trace_v2_capacity = None;
        self.trace_v2_dropped_count = None;
        self.trace_v2_supported = None;
        self.trace_v2_fallback_reason = None;
        self.trace_v2_last_error = None;
        self.trace_v2_stale_dropped = 0;
        self.trace_v2_pages_in_refresh = 0;
    }

    pub fn reset_context(&mut self) {
        self.reset_vm();
        self.reset_trace_v2();
    }

    pub fn has_pending_work(&self) -> bool {
        self.vm_pending.is_some() || self.trace_v2_pending.is_some()
    }

    pub fn is_vm_pending(&self, request_id: u128) -> bool {
        self.vm_pending
            .as_ref()
            .is_some_and(|pending| pending.request_id == request_id)
    }

    pub fn is_trace_pending(&self, request_id: u128) -> bool {
        self.trace_v2_pending
            .as_ref()
            .is_some_and(|pending| pending.request_id == request_id)
    }

    pub fn vm_for_cell(&self, cell_id: u64) -> Option<&CellVmViewV1> {
        self.vm_view.as_ref().filter(|view| view.cell_id == cell_id)
    }

    /// True when a VM query should be issued for `key` under the current run
    /// state: no duplicate in-flight query, no fresh cached result for the exact
    /// snapshot, and running refreshes throttled to 30 ticks unless paused/step.
    pub fn vm_should_request(&self, key: &DebugQueryKey, running: bool) -> bool {
        if self.vm_supported == Some(false) || self.vm_pending.is_some() {
            return false;
        }
        if let Some(view) = &self.vm_view
            && view.cell_id == key.cell_id
            && view.snapshot.world_epoch == key.world_epoch
            && view.snapshot.branch_id == key.branch_id
            && view.snapshot.tick == key.tick
            && view.snapshot.revision == key.revision
        {
            return false;
        }
        if running
            && let Some(last) = self.vm_last_key
            && last.world_epoch == key.world_epoch
            && last.branch_id == key.branch_id
            && last.cell_id == key.cell_id
            && key.tick >= last.tick
            && key.tick.saturating_sub(last.tick) < DEBUGGER_V2_REFRESH_TICKS_RUNNING
        {
            return false;
        }
        true
    }

    pub fn begin_vm_request(&mut self, request_id: u128, snapshot: SnapshotRefV1, cell_id: u64) {
        let key = DebugQueryKey::from_snapshot(&snapshot, cell_id);
        self.vm_last_key = Some(key);
        self.vm_pending = Some(PendingVmQuery {
            request_id,
            cell_id,
            snapshot,
        });
    }

    /// Records a transport-level send failure for the VM query.
    pub fn record_vm_transport_error(&mut self, error: &V2BridgeError, key: &DebugQueryKey) {
        if is_transient_debug_error(error) {
            self.vm_last_key = None;
            self.vm_stale_dropped = self.vm_stale_dropped.saturating_add(1);
        } else {
            self.vm_supported = Some(false);
            self.vm_last_error = Some(format!(
                "GetCellVm: {} — {}",
                error.code_name(),
                error.detail()
            ));
            self.vm_last_key = Some(*key);
        }
    }

    /// Correlates and applies a `GetCellVm` reply. Replies whose
    /// request_id/snapshot/cell/epoch/branch/revision do not match the pending
    /// query and current context are dropped explicitly.
    pub fn apply_vm_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
        current: Option<&DebugQueryKey>,
    ) -> VmReplyOutcome {
        let Some(pending) = self.vm_pending.clone() else {
            return VmReplyOutcome::LateIgnored;
        };
        if pending.request_id != request_id {
            return VmReplyOutcome::LateIgnored;
        }
        self.vm_pending = None;
        match result {
            Ok(V2BridgeResult::CellVm(view)) => {
                let matches_pending = view.cell_id == pending.cell_id
                    && view.snapshot.world_epoch == pending.snapshot.world_epoch
                    && view.snapshot.branch_id == pending.snapshot.branch_id
                    && view.snapshot.tick == pending.snapshot.tick
                    && view.snapshot.revision == pending.snapshot.revision;
                let matches_current = current.is_none_or(|key| {
                    key.cell_id == pending.cell_id
                        && key.world_epoch == pending.snapshot.world_epoch
                        && key.branch_id == pending.snapshot.branch_id
                        && key.tick == pending.snapshot.tick
                        && key.revision == pending.snapshot.revision
                });
                if !matches_pending || !matches_current {
                    self.vm_stale_dropped = self.vm_stale_dropped.saturating_add(1);
                    self.vm_last_key = None;
                    return VmReplyOutcome::StaleDropped;
                }
                self.vm_view = Some(*view);
                self.vm_supported = Some(true);
                self.vm_last_error = None;
                self.vm_stale_dropped = 0;
                VmReplyOutcome::Applied
            }
            Ok(_) => {
                self.vm_last_key = None;
                self.vm_last_error = Some("GetCellVm: unexpected reply payload".to_owned());
                VmReplyOutcome::Error("unexpected reply payload".to_owned())
            }
            Err(error) => {
                if is_transient_debug_error(&error) {
                    self.vm_stale_dropped = self.vm_stale_dropped.saturating_add(1);
                    self.vm_last_key = None;
                    VmReplyOutcome::StaleDropped
                } else {
                    let message = format!("GetCellVm: {} — {}", error.code_name(), error.detail());
                    if is_unsupported_debug_error(&error) {
                        self.vm_supported = Some(false);
                    }
                    self.vm_last_error = Some(message.clone());
                    self.vm_last_key = None;
                    VmReplyOutcome::Error(message)
                }
            }
        }
    }

    /// True when a TraceV2 page should be requested. Running refreshes are
    /// throttled to one per 30 committed ticks; paused/step/new subscription
    /// snapshots refresh immediately; duplicate in-flight requests are refused.
    pub fn trace_v2_should_request(&self, key: &TraceQueryKey, running: bool) -> bool {
        if self.trace_v2_supported == Some(false)
            || self.trace_v2_pending.is_some()
            || self.trace_v2_pages_in_refresh > 0
        {
            return false;
        }
        if let Some(last) = self.trace_v2_last_key {
            if last == *key {
                return false;
            }
            if running
                && last.subscription_id == key.subscription_id
                && last.world_epoch == key.world_epoch
                && last.branch_id == key.branch_id
                && key.tick >= last.tick
                && key.tick.saturating_sub(last.tick) < DEBUGGER_V2_REFRESH_TICKS_RUNNING
            {
                return false;
            }
        }
        true
    }

    pub fn begin_trace_v2_request(
        &mut self,
        request_id: u128,
        key: &TraceQueryKey,
        continuation: bool,
    ) {
        if !continuation {
            self.trace_v2_last_key = Some(*key);
        }
        self.trace_v2_pending = Some(PendingTraceV2Query {
            request_id,
            subscription_id: key.subscription_id,
            snapshot: key.snapshot(),
            continuation,
        });
    }

    /// Marks TraceV2 unsupported (source lacks v2.1 queries / unknown
    /// subscription) so the UI falls back to the v1 `GetTrace` path.
    pub fn mark_trace_v2_unsupported(&mut self, reason: impl Into<String>) {
        self.trace_v2_supported = Some(false);
        self.trace_v2_fallback_reason = Some(reason.into());
        self.trace_v2_pending = None;
        self.trace_v2_pages_in_refresh = 0;
        self.trace_v2_last_key = None;
    }

    /// Records a transport-level send failure for TraceV2.
    pub fn record_trace_v2_transport_error(&mut self, error: &V2BridgeError) {
        if is_transient_debug_error(error) {
            self.trace_v2_stale_dropped = self.trace_v2_stale_dropped.saturating_add(1);
            self.trace_v2_last_key = None;
        } else {
            self.mark_trace_v2_unsupported(format!("{} — {}", error.code_name(), error.detail()));
        }
    }

    /// Correlates and applies a `GetTraceV2` page reply. Stale pages
    /// (mismatched request/subscription/epoch/branch/current context) are
    /// dropped; unsupported errors mark fallback to v1 explicitly.
    pub fn apply_trace_v2_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
        current: Option<&TraceCurrentContext>,
        max_pages_per_refresh: u8,
    ) -> TraceV2ReplyOutcome {
        let Some(pending) = self.trace_v2_pending.clone() else {
            return TraceV2ReplyOutcome::LateIgnored;
        };
        if pending.request_id != request_id {
            return TraceV2ReplyOutcome::LateIgnored;
        }
        self.trace_v2_pending = None;
        match result {
            Ok(V2BridgeResult::TraceV2(page)) => {
                let matches_pending = page.subscription_id == pending.subscription_id
                    && page.world_epoch == pending.snapshot.world_epoch
                    && page.branch_id == pending.snapshot.branch_id;
                let matches_current = current.is_none_or(|context| {
                    context.subscription_id == pending.subscription_id
                        && context.world_epoch == pending.snapshot.world_epoch
                        && context.branch_id == pending.snapshot.branch_id
                });
                if !matches_pending || !matches_current {
                    self.trace_v2_stale_dropped = self.trace_v2_stale_dropped.saturating_add(1);
                    self.trace_v2_pages_in_refresh = 0;
                    self.trace_v2_last_key = None;
                    return TraceV2ReplyOutcome::StaleDropped;
                }
                if !pending.continuation {
                    self.trace_v2_entries.clear();
                }
                for entry in &page.entries {
                    if self
                        .trace_v2_entries
                        .last()
                        .is_none_or(|last| entry.sequence > last.sequence)
                    {
                        self.trace_v2_entries.push(entry.clone());
                    }
                }
                self.trace_v2_capacity = Some(page.capacity);
                self.trace_v2_dropped_count = Some(match self.trace_v2_dropped_count {
                    Some(previous) => previous.max(page.dropped_count),
                    None => page.dropped_count,
                });
                self.trace_v2_supported = Some(true);
                self.trace_v2_fallback_reason = None;
                self.trace_v2_last_error = None;
                self.trace_v2_pages_in_refresh = self.trace_v2_pages_in_refresh.saturating_add(1);
                let continue_pages = page.next_cursor.is_some()
                    && self.trace_v2_pages_in_refresh < max_pages_per_refresh.max(1);
                if !continue_pages {
                    self.trace_v2_pages_in_refresh = 0;
                }
                TraceV2ReplyOutcome::Applied {
                    next_cursor: page.next_cursor,
                    continue_pages,
                }
            }
            Ok(_) => {
                self.trace_v2_pages_in_refresh = 0;
                self.trace_v2_last_key = None;
                self.trace_v2_last_error = Some("GetTraceV2: unexpected reply payload".to_owned());
                TraceV2ReplyOutcome::Error("unexpected reply payload".to_owned())
            }
            Err(error) => {
                self.trace_v2_pages_in_refresh = 0;
                if is_transient_debug_error(&error) {
                    self.trace_v2_stale_dropped = self.trace_v2_stale_dropped.saturating_add(1);
                    self.trace_v2_last_key = None;
                    TraceV2ReplyOutcome::StaleDropped
                } else if is_unsupported_debug_error(&error) {
                    let reason = format!("{} — {}", error.code_name(), error.detail());
                    self.mark_trace_v2_unsupported(reason.clone());
                    TraceV2ReplyOutcome::Unsupported(reason)
                } else {
                    let message = format!("GetTraceV2: {} — {}", error.code_name(), error.detail());
                    self.trace_v2_last_error = Some(message.clone());
                    self.trace_v2_last_key = None;
                    TraceV2ReplyOutcome::Error(message)
                }
            }
        }
    }
}

/// Formats a Q16.16 `fuel_q16_16` value with raw/`u`/`E` units (`1u = 256 raw`,
/// `1E = 65536 raw`). Never rounds away the raw value.
pub fn format_fuel(raw: u32) -> String {
    format!(
        "{raw} raw · {:.3} u · {:.5} E",
        raw as f32 / 256.0,
        raw as f32 / 65_536.0
    )
}

/// Formats one `R0..R15` register value as raw / Q16.16 / hex.
pub fn format_register_value(value: i32) -> String {
    format!(
        "{value} raw · {:.5} Q16.16 · 0x{:08X}",
        value as f32 / 65_536.0,
        value as u32
    )
}

/// Formats the `CMP` flags byte (`eq`/`lt`/`gt`) non-color and with raw bits.
pub fn format_flags(flags: u8) -> String {
    format!(
        "eq={} lt={} gt={} · raw 0x{:02X}",
        flags & SIM_V2_QUERY_FLAG_EQ != 0,
        flags & SIM_V2_QUERY_FLAG_LT != 0,
        flags & SIM_V2_QUERY_FLAG_GT != 0,
        flags
    )
}

/// Decodes the 64-byte RAM into 16 little-endian `u32` words. Returns `None`
/// when the DTO length is not the protocol-fixed 64 bytes (honest gap).
pub fn memory_words(memory: &[u8]) -> Option<Vec<u32>> {
    if memory.len() != SIM_V2_QUERY_MEMORY_BYTES {
        return None;
    }
    Some(
        memory
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect(),
    )
}

/// 4 rows of 4 little-endian RAM words (`W00..W15`).
pub fn memory_word_rows(memory: &[u8]) -> Option<Vec<String>> {
    let words = memory_words(memory)?;
    Some(
        words
            .chunks(4)
            .enumerate()
            .map(|(row, chunk)| {
                let base = row * 4;
                chunk
                    .iter()
                    .enumerate()
                    .map(|(index, word)| format!("W{:02} 0x{word:08X}", base + index))
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .collect(),
    )
}

/// 4 rows of 16 raw RAM bytes as uppercase hex (byte-exact, safe display).
pub fn memory_hex_rows(memory: &[u8]) -> Option<Vec<String>> {
    if memory.len() != SIM_V2_QUERY_MEMORY_BYTES {
        return None;
    }
    Some(
        memory
            .chunks(16)
            .enumerate()
            .map(|(row, chunk)| {
                let bytes = chunk
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{:02X}: {bytes}", row * 16)
            })
            .collect(),
    )
}

/// Decodes the epigenome active/silenced bitmask (bit `i` = gene `i` active).
/// Returns `None` when the byte length or trailing bits are inconsistent with
/// `gene_count` (honest gap instead of guessing).
pub fn epigenome_bits(epigenome: &[u8], gene_count: u16) -> Option<Vec<bool>> {
    let expected = usize::from(gene_count).div_ceil(8);
    if epigenome.len() != expected {
        return None;
    }
    if let Some(&last) = epigenome.last() {
        let used_bits = gene_count % 8;
        if used_bits != 0 && last & (0xFFu8 << used_bits) != 0 {
            return None;
        }
    }
    Some(
        (0..usize::from(gene_count))
            .map(|index| (epigenome[index / 8] >> (index % 8)) & 1 == 1)
            .collect(),
    )
}

/// True when the VM DTO has all fixed-length fields consistent (16 registers,
/// 64-byte RAM, gene states/promoter reasons matching `gene_count`).
pub fn vm_fields_consistent(vm: &CellVmViewV1) -> bool {
    let genes = usize::from(vm.gene_count);
    vm.registers.len() == SIM_V2_QUERY_REGISTER_COUNT
        && vm.memory.len() == SIM_V2_QUERY_MEMORY_BYTES
        && vm.gene_states.len() == genes
        && vm.promoter_reasons.len() == genes
        && epigenome_bits(&vm.epigenome, vm.gene_count).is_some()
}

/// Non-color glyph for a gene state (paired with the state name in UI).
pub fn gene_state_glyph(state: SimV2GeneState) -> &'static str {
    match state {
        SimV2GeneState::Silenced => "○",
        SimV2GeneState::PromoterFalse => "◇",
        SimV2GeneState::NotReached => "·",
        SimV2GeneState::Executing => "▶",
        SimV2GeneState::Halted => "■",
        SimV2GeneState::CutOff => "✕",
    }
}

pub fn stop_reason_label(reason: SimV2StopReason) -> &'static str {
    reason.name()
}

pub fn fault_label(fault: SimV2VmFault) -> &'static str {
    fault.name()
}

pub fn promoter_reason_label(reason: SimV2PromoterReason) -> &'static str {
    reason.name()
}

pub fn intent_kind_label(kind: SimV2IntentKind) -> &'static str {
    kind.name()
}

/// Formats a complete `ActionIntentPayloadV1` including every payload field.
pub fn format_action_intent(intent: &ActionIntentPayloadV1) -> String {
    match intent {
        ActionIntentPayloadV1::Move { heading, distance } => {
            format!("Move {{ heading: {heading}, distance: {distance} }}")
        }
        ActionIntentPayloadV1::Rotate { delta } => {
            format!("Rotate {{ delta: {delta} }}")
        }
        ActionIntentPayloadV1::Thrust { force } => {
            format!("Thrust {{ force: {force} }}")
        }
        ActionIntentPayloadV1::Absorb { channel, amount } => {
            format!("Absorb {{ channel: {channel}, amount: {amount} }}")
        }
        ActionIntentPayloadV1::Synthesize { product, amount } => {
            format!("Synthesize {{ product: {product}, amount: {amount} }}")
        }
        ActionIntentPayloadV1::Convert { from, to, amount } => {
            format!("Convert {{ from: {from}, to: {to}, amount: {amount} }}")
        }
        ActionIntentPayloadV1::Emit { channel, strength } => {
            format!("Emit {{ channel: {channel}, strength: {strength} }}")
        }
        ActionIntentPayloadV1::Receive { slot } => {
            format!("Receive {{ slot: {slot} }}")
        }
        ActionIntentPayloadV1::Attach { target } => {
            format!("Attach {{ target: {target} }}")
        }
        ActionIntentPayloadV1::Detach { target } => {
            format!("Detach {{ target: {target} }}")
        }
        ActionIntentPayloadV1::Transfer {
            substance,
            amount,
            target,
        } => format!("Transfer {{ substance: {substance}, amount: {amount}, target: {target} }}"),
        ActionIntentPayloadV1::Replicate => "Replicate".to_owned(),
        ActionIntentPayloadV1::Divide => "Divide".to_owned(),
        ActionIntentPayloadV1::Express { gene } => format!("Express {{ gene: {gene} }}"),
        ActionIntentPayloadV1::Silence { gene } => format!("Silence {{ gene: {gene} }}"),
        ActionIntentPayloadV1::Repair { amount } => format!("Repair {{ amount: {amount} }}"),
        ActionIntentPayloadV1::Reinforce { amount } => {
            format!("Reinforce {{ amount: {amount} }}")
        }
        ActionIntentPayloadV1::Digest { target, amount } => {
            format!("Digest {{ target: {target}, amount: {amount} }}")
        }
        ActionIntentPayloadV1::Puncture { target } => {
            format!("Puncture {{ target: {target} }}")
        }
        ActionIntentPayloadV1::Exchange { partner } => {
            format!("Exchange {{ partner: {partner} }}")
        }
        ActionIntentPayloadV1::Integrate { locus } => {
            format!("Integrate {{ locus: {locus} }}")
        }
    }
}

/// Deterministic one-line rendering of a `TraceEntryV2` row: includes `ip_after`,
/// `budget_before/after`, the full intent payload, promoter reason and hit count.
pub fn format_trace_v2_entry(entry: &TraceEntryV2) -> String {
    let intent = entry
        .intent
        .as_ref()
        .map(format_action_intent)
        .unwrap_or_else(|| "none".to_owned());
    let fault = entry.fault.map(fault_label).unwrap_or("none");
    format!(
        "#{} t{} c{} g{} ip{}→{} word 0x{:08X} flags {}→{} fuel {}→{} budget {}→{} energy {}→{} Δr{} Δm{} intent {} fault {} promoter {} hit {}",
        entry.sequence,
        entry.tick,
        entry.cell_id,
        entry.gene_index,
        entry.ip_before,
        entry.ip_after,
        entry.instruction_word,
        entry.flags_before,
        entry.flags_after,
        entry.fuel_before,
        entry.fuel_after,
        entry.budget_before,
        entry.budget_after,
        entry.energy_before_q16_16,
        entry.energy_after_q16_16,
        entry.register_deltas.len(),
        entry.memory_deltas.len(),
        intent,
        fault,
        entry.promoter_reason.name(),
        entry.hit_count
    )
}

/// Latest available-energy sample from typed TraceV2 entries (for the selected
/// cell). Returns `None` when no entry exists (never fabricates values).
pub fn trace_energy_summary_v2(
    entries: &[TraceEntryV2],
    cell_id: u64,
) -> Option<TraceEnergySummary> {
    let matching = entries
        .iter()
        .filter(|entry| entry.cell_id == cell_id)
        .collect::<Vec<_>>();
    let latest = matching.last()?;
    Some(TraceEnergySummary {
        samples: matching.len(),
        latest_before_q16_16: latest.energy_before_q16_16,
        latest_after_q16_16: latest.energy_after_q16_16,
        delta_q16_16: latest
            .energy_after_q16_16
            .saturating_sub(latest.energy_before_q16_16),
    })
}

/// Latest available-energy sample from v1 trace entries (fallback path).
pub fn trace_energy_summary_v1(
    entries: &[TraceEntryV1],
    cell_id: u64,
) -> Option<TraceEnergySummary> {
    let matching = entries
        .iter()
        .filter(|entry| entry.cell_id == cell_id)
        .collect::<Vec<_>>();
    let latest = matching.last()?;
    Some(TraceEnergySummary {
        samples: matching.len(),
        latest_before_q16_16: latest.energy_before_q16_16,
        latest_after_q16_16: latest.energy_after_q16_16,
        delta_q16_16: latest
            .energy_after_q16_16
            .saturating_sub(latest.energy_before_q16_16),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_protocol::sim::GenomeRefV1;
    use vitagene_protocol::sim_v2_queries::{FieldTilesResultV1, TracePageV2};
    use vitagene_protocol::{BranchId, Digest};

    const BRANCH: BranchId = BranchId::from_bytes(*b"debug-test-br001");

    fn snapshot(tick: u64, revision: u64) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: 3,
            branch_id: BRANCH,
            tick,
            revision,
            snapshot_token: None,
        }
    }

    fn key(tick: u64, revision: u64, cell_id: u64) -> DebugQueryKey {
        DebugQueryKey {
            world_epoch: 3,
            branch_id: BRANCH,
            tick,
            revision,
            cell_id,
        }
    }

    fn vm(tick: u64, revision: u64, cell_id: u64) -> CellVmViewV1 {
        CellVmViewV1 {
            snapshot: snapshot(tick, revision),
            cell_id,
            vm_tick: 7,
            ip: 3,
            active_gene: Some(1),
            halted: false,
            stop_reason: None,
            flags: SIM_V2_QUERY_FLAG_EQ | SIM_V2_QUERY_FLAG_GT,
            registers: (0..16).map(|i| i * 65_536).collect(),
            memory: (0..64).map(|i| i as u8).collect(),
            fuel_q16_16: 256,
            faults: 2,
            last_fault: Some(SimV2VmFault::InvalidAddress),
            gene_count: 2,
            gene_states: vec![SimV2GeneState::Executing, SimV2GeneState::Silenced],
            promoter_reasons: vec![
                SimV2PromoterReason::AllConditionsSatisfied,
                SimV2PromoterReason::SilencedByEpigenome,
            ],
            epigenome: vec![0b01],
        }
    }

    fn trace_entry(sequence: u64, cell_id: u64) -> TraceEntryV2 {
        TraceEntryV2 {
            sequence,
            tick: 10,
            cell_id,
            genome: GenomeRefV1::new(1, Digest::from_bytes([7; 32])),
            gene_index: 0,
            ip_before: 1,
            ip_after: 2,
            instruction_word: 0x3400_0000,
            flags_before: 0,
            flags_after: 1,
            fuel_before: 512,
            fuel_after: 256,
            budget_before: 32,
            budget_after: 31,
            energy_before_q16_16: 1000,
            energy_after_q16_16: 900,
            register_deltas: Vec::new(),
            memory_deltas: Vec::new(),
            intent: Some(ActionIntentPayloadV1::Move {
                heading: 90,
                distance: 4,
            }),
            fault: None,
            promoter_reason: SimV2PromoterReason::NoConditions,
            hit_count: 3,
        }
    }

    fn trace_page(_tick: u64, sequence: u64) -> TracePageV2 {
        TracePageV2 {
            subscription_id: SubscriptionId(9),
            world_epoch: 3,
            branch_id: BRANCH,
            capacity: 128,
            dropped_count: 4,
            entries: vec![trace_entry(sequence, 42)],
            next_cursor: None,
        }
    }

    #[test]
    fn vm_reply_correlation_stale_drop_and_throttle() {
        let mut state = DebuggerV2State::default();
        let k10 = key(10, 10, 42);
        assert!(state.vm_should_request(&k10, true));
        state.begin_vm_request(700, snapshot(10, 10), 42);
        // No duplicate in-flight query.
        assert!(!state.vm_should_request(&k10, true));
        assert!(state.is_vm_pending(700));

        // A reply for a different request id is ignored, not applied.
        assert_eq!(
            state.apply_vm_reply(
                701,
                Ok(V2BridgeResult::CellVm(Box::new(vm(10, 10, 42)))),
                Some(&k10)
            ),
            VmReplyOutcome::LateIgnored
        );
        assert!(state.is_vm_pending(700));

        // Bound snapshot matches pending and current: applied.
        assert_eq!(
            state.apply_vm_reply(
                700,
                Ok(V2BridgeResult::CellVm(Box::new(vm(10, 10, 42)))),
                Some(&k10)
            ),
            VmReplyOutcome::Applied
        );
        assert_eq!(state.vm_view.as_ref().unwrap().cell_id, 42);
        assert!(!state.vm_should_request(&k10, true));

        // Running throttle: tick 11..39 no refresh, tick 40 requested again.
        assert!(!state.vm_should_request(&key(11, 11, 42), true));
        assert!(!state.vm_should_request(&key(39, 39, 42), true));
        assert!(state.vm_should_request(&key(40, 40, 42), true));
        // Paused/step requests the exact snapshot immediately.
        assert!(state.vm_should_request(&key(11, 11, 42), false));

        // Stale reply (wrong tick vs pending) is dropped and not applied.
        let k20 = key(20, 20, 42);
        state.begin_vm_request(800, snapshot(20, 20), 42);
        assert_eq!(
            state.apply_vm_reply(
                800,
                Ok(V2BridgeResult::CellVm(Box::new(vm(19, 19, 42)))),
                Some(&k20)
            ),
            VmReplyOutcome::StaleDropped
        );
        assert_eq!(state.vm_view.as_ref().unwrap().snapshot.tick, 10);
        assert_eq!(state.vm_stale_dropped, 1);

        // Success whose snapshot matches pending but current moved on is stale.
        state.begin_vm_request(801, snapshot(20, 20), 42);
        assert_eq!(
            state.apply_vm_reply(
                801,
                Ok(V2BridgeResult::CellVm(Box::new(vm(20, 20, 42)))),
                Some(&key(21, 21, 42))
            ),
            VmReplyOutcome::StaleDropped
        );

        // Transient stale error is dropped silently and allows retry.
        state.begin_vm_request(802, snapshot(20, 20), 42);
        let transient = V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
            code: SimErrorCode::StaleSnapshot,
            retryable: true,
            detail: "tick moved".to_owned(),
        });
        assert_eq!(
            state.apply_vm_reply(802, Err(transient), Some(&k20)),
            VmReplyOutcome::StaleDropped
        );
        assert!(state.vm_last_error.is_none());
        assert!(state.vm_last_key.is_none());
        assert!(state.vm_should_request(&k20, true));

        // Unsupported source marks VM unavailable honestly and stops retrying.
        state.begin_vm_request(803, snapshot(20, 20), 42);
        let unsupported = V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            retryable: false,
            detail: "no host".to_owned(),
        });
        assert!(matches!(
            state.apply_vm_reply(803, Err(unsupported), Some(&k20)),
            VmReplyOutcome::Error(_)
        ));
        assert_eq!(state.vm_supported, Some(false));
        assert!(
            state
                .vm_last_error
                .as_deref()
                .unwrap()
                .contains("GetCellVm")
        );
        assert!(!state.vm_should_request(&k20, false));

        // FieldTiles result is the wrong payload for GetCellVm.
        state.reset_vm();
        state.begin_vm_request(900, snapshot(10, 10), 42);
        let wrong = V2BridgeResult::FieldTiles(Box::new(FieldTilesResultV1 {
            snapshot: snapshot(10, 10),
            field_id: 0,
            layer: 0,
            channel: vitagene_protocol::sim_v2_queries::SimV2FieldChannel::Light,
            units: None,
            scale: vitagene_protocol::sim_v2_queries::SimV2FieldScale::Absolute,
            derived: false,
            opacity_q16_16: 0,
            range_min_q16_16: 0,
            range_max_q16_16: 0,
            tile_width: 64,
            tile_height: 64,
            tiles: Vec::new(),
            catalog: Vec::new(),
            next_cursor: None,
        }));
        assert!(matches!(
            state.apply_vm_reply(900, Ok(wrong), Some(&k10)),
            VmReplyOutcome::Error(_)
        ));
    }

    #[test]
    fn trace_v2_correlation_pagination_stale_and_fallback() {
        let mut state = DebuggerV2State::default();
        let trace_key = TraceQueryKey {
            subscription_id: SubscriptionId(9),
            world_epoch: 3,
            branch_id: BRANCH,
            tick: 10,
            revision: 10,
        };
        let context = TraceCurrentContext {
            subscription_id: SubscriptionId(9),
            world_epoch: 3,
            branch_id: BRANCH,
        };
        assert!(state.trace_v2_should_request(&trace_key, true));
        state.begin_trace_v2_request(100, &trace_key, false);
        assert!(!state.trace_v2_should_request(&trace_key, true));
        assert!(state.is_trace_pending(100));

        assert_eq!(
            state.apply_trace_v2_reply(
                101,
                Ok(V2BridgeResult::TraceV2(Box::new(trace_page(10, 1)))),
                Some(&context),
                4
            ),
            TraceV2ReplyOutcome::LateIgnored
        );
        assert_eq!(
            state.apply_trace_v2_reply(
                100,
                Ok(V2BridgeResult::TraceV2(Box::new(trace_page(10, 1)))),
                Some(&context),
                4
            ),
            TraceV2ReplyOutcome::Applied {
                next_cursor: None,
                continue_pages: false,
            }
        );
        assert_eq!(state.trace_v2_entries.len(), 1);
        assert_eq!(state.trace_v2_capacity, Some(128));
        assert_eq!(state.trace_v2_dropped_count, Some(4));
        assert_eq!(state.trace_v2_supported, Some(true));
        assert!(state.trace_v2_fallback_reason.is_none());
        // Running throttle 30 ticks, pause immediate, exact key deduped.
        assert!(!state.trace_v2_should_request(&trace_key, false));
        let tick11 = TraceQueryKey {
            tick: 11,
            revision: 11,
            ..trace_key
        };
        assert!(!state.trace_v2_should_request(&tick11, true));
        assert!(state.trace_v2_should_request(&tick11, false));
        let tick40 = TraceQueryKey {
            tick: 40,
            revision: 40,
            ..trace_key
        };
        assert!(state.trace_v2_should_request(&tick40, true));

        // Pagination: first page with next_cursor continues within budget.
        let mut page = trace_page(10, 5);
        page.next_cursor = Some(vec![1, 2, 3]);
        state.begin_trace_v2_request(110, &trace_key, false);
        assert_eq!(
            state.apply_trace_v2_reply(
                110,
                Ok(V2BridgeResult::TraceV2(Box::new(page.clone()))),
                Some(&context),
                4
            ),
            TraceV2ReplyOutcome::Applied {
                next_cursor: Some(vec![1, 2, 3]),
                continue_pages: true,
            }
        );
        assert_eq!(state.trace_v2_pages_in_refresh, 1);
        // Continuation dedupes overlapping sequence and appends new ones.
        let mut page2 = trace_page(10, 5);
        page2.entries = vec![trace_entry(5, 42), trace_entry(6, 42)];
        page2.next_cursor = None;
        state.begin_trace_v2_request(111, &trace_key, true);
        assert_eq!(
            state.apply_trace_v2_reply(
                111,
                Ok(V2BridgeResult::TraceV2(Box::new(page2))),
                Some(&context),
                4
            ),
            TraceV2ReplyOutcome::Applied {
                next_cursor: None,
                continue_pages: false,
            }
        );
        assert_eq!(
            state
                .trace_v2_entries
                .iter()
                .map(|entry| entry.sequence)
                .collect::<Vec<_>>(),
            vec![5, 6]
        );
        assert_eq!(state.trace_v2_pages_in_refresh, 0);

        // Stale page (wrong world epoch/branch or stale subscription) is dropped.
        state.begin_trace_v2_request(112, &trace_key, false);
        let mut stale_page = trace_page(10, 9);
        stale_page.world_epoch = 99;
        assert_eq!(
            state.apply_trace_v2_reply(
                112,
                Ok(V2BridgeResult::TraceV2(Box::new(stale_page))),
                Some(&context),
                4
            ),
            TraceV2ReplyOutcome::StaleDropped
        );
        assert_eq!(state.trace_v2_stale_dropped, 1);
        assert_eq!(state.trace_v2_entries.len(), 2);

        // Transient stale error: drop silently, retry next frame.
        state.begin_trace_v2_request(113, &trace_key, false);
        let transient = V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
            code: SimErrorCode::StaleSnapshot,
            retryable: true,
            detail: "snapshot moved".to_owned(),
        });
        assert_eq!(
            state.apply_trace_v2_reply(113, Err(transient), Some(&context), 4),
            TraceV2ReplyOutcome::StaleDropped
        );
        assert_eq!(state.trace_v2_supported, Some(true));
        assert!(state.trace_v2_last_key.is_none());

        // Unsupported error triggers explicit v1 fallback and stops v2 retries.
        state.begin_trace_v2_request(114, &trace_key, false);
        let unsupported = V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            retryable: false,
            detail: "source has no v2.1".to_owned(),
        });
        let outcome = state.apply_trace_v2_reply(114, Err(unsupported), Some(&context), 4);
        assert!(matches!(outcome, TraceV2ReplyOutcome::Unsupported(_)));
        assert_eq!(state.trace_v2_supported, Some(false));
        assert!(
            state
                .trace_v2_fallback_reason
                .as_deref()
                .unwrap()
                .contains("CheckpointUnavailable")
        );
        assert!(!state.trace_v2_should_request(&tick40, true));
    }

    #[test]
    fn formatting_helpers_are_deterministic_and_honest() {
        assert!(format_fuel(256).contains("256 raw"));
        assert!(format_fuel(256).contains("1.000 u"));
        assert!(format_fuel(65_536).contains("1.00000 E"));
        let reg = format_register_value(-65_536);
        assert!(reg.contains("-65536 raw"));
        assert!(reg.contains("0xFFFF0000"));

        let flags = format_flags(SIM_V2_QUERY_FLAG_EQ | SIM_V2_QUERY_FLAG_GT);
        assert_eq!(flags, "eq=true lt=false gt=true · raw 0x05");

        let memory: Vec<u8> = (0..64).map(|i| i as u8).collect();
        let words = memory_words(&memory).expect("64 bytes");
        assert_eq!(words.len(), 16);
        assert_eq!(words[0], 0x0302_0100);
        assert_eq!(words[15], 0x3F3E_3D3C);
        assert!(memory_word_rows(&memory).unwrap()[0].contains("W00 0x03020100"));
        assert!(memory_hex_rows(&memory).unwrap()[0].starts_with("00: 00 01"));
        assert!(memory_words(&memory[..63]).is_none());
        assert!(memory_word_rows(&memory[..10]).is_none());
        assert!(memory_hex_rows(&memory[..10]).is_none());

        let vm = vm(10, 10, 42);
        assert!(vm_fields_consistent(&vm));
        assert_eq!(epigenome_bits(&[0b01], 2).unwrap(), vec![true, false]);
        assert!(epigenome_bits(&[], 2).is_none());
        assert!(epigenome_bits(&[0x80], 2).is_none());
        assert_eq!(gene_state_glyph(SimV2GeneState::Executing), "▶");
        assert_eq!(
            stop_reason_label(SimV2StopReason::BudgetExhausted),
            "BudgetExhausted"
        );
        assert_eq!(fault_label(SimV2VmFault::InvalidAddress), "InvalidAddress");
        assert_eq!(
            promoter_reason_label(SimV2PromoterReason::NoConditions),
            "NoConditions"
        );
        assert_eq!(intent_kind_label(SimV2IntentKind::Move), "Move");

        let intent = ActionIntentPayloadV1::Transfer {
            substance: 2,
            amount: 400,
            target: 9,
        };
        assert_eq!(
            format_action_intent(&intent),
            "Transfer { substance: 2, amount: 400, target: 9 }"
        );
        assert_eq!(
            format_action_intent(&ActionIntentPayloadV1::Replicate),
            "Replicate"
        );

        let entry = trace_entry(1, 42);
        let row = format_trace_v2_entry(&entry);
        assert!(row.contains("ip1→2"));
        assert!(row.contains("budget 32→31"));
        assert!(row.contains("Move { heading: 90, distance: 4 }"));
        assert!(row.contains("promoter NoConditions"));
        assert!(row.contains("hit 3"));

        let summary = trace_energy_summary_v2(std::slice::from_ref(&entry), 42).unwrap();
        assert_eq!(summary.samples, 1);
        assert_eq!(summary.latest_before_q16_16, 1000);
        assert_eq!(summary.latest_after_q16_16, 900);
        assert_eq!(summary.delta_q16_16, -100);
        assert!(trace_energy_summary_v2(&[entry], 99).is_none());
    }
}

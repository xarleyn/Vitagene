//! Session-scoped event subscriptions and proactive watchers.
//!
//! Control/lab mode exposes five subscription tools (`subscribe_events`,
//! `list_event_subscriptions`, `unsubscribe_events`, `poll_events`,
//! `wait_events`) over observational Simulation Gateway v1 events drained from
//! `SimHost::drain_events()` plus synthetic threshold/lifecycle events
//! evaluated by the adapter. Everything here is observational: draining host
//! events, evaluating thresholds and tracking cursors never mutates the
//! simulation, RNG, audit or `state_hash`. There is no durable event history:
//! queues live in process memory, are bounded per subscription and vanish when
//! the server process exits.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use vitagene_protocol::sim::{
    CellBornEventV1, CellDiedEventV1, MutationKindV2, SimEventPayloadV1, SimEventV1, SnapshotRefV1,
    WorldSummaryV1,
};

use crate::adapter::Adapter;
use crate::args::{expect_arguments, optional_bool, reject_unknown, required_u64};
use crate::error::AdapterError;
use crate::formats::genome_ref_json;
use crate::host::{ObservedSnapshot, WorldGateway};
use crate::limits::{
    CLASS_UNTRUSTED_WORLD, DEFAULT_EVENT_MAX_QUEUE, DEFAULT_EVENT_POLL_LIMIT,
    DEFAULT_EVENT_WAIT_TIMEOUT_MS, EVENT_NOTIFICATION_METHOD, MAX_EVENT_MAX_QUEUE,
    MAX_EVENT_NOTIFICATION_BURST, MAX_EVENT_POLL_LIMIT, MAX_EVENT_SUBSCRIPTIONS,
    MAX_EVENT_THRESHOLDS, MAX_EVENT_WAIT_TIMEOUT_MS, UNTRUSTED_NOTICE,
};

/// Event filter names accepted by `subscribe_events.events`.
pub const EVENT_FILTER_VALUES: &[&str] = &[
    "all",
    "mutation",
    "birth",
    "division",
    "death",
    "horizontal_transfer",
    "crossover",
    "extinction",
    "population_above",
    "population_below",
    "world_change",
    "state_changed",
    "error",
    "frame_gap",
    "event_gap",
    "breakpoint_hit",
    "trace_dropped",
    "cell_attack",
    "cell_damage",
    "cell_transfer",
    "transmission_impulse",
    "transmission_fire",
    "transmission_plasticity",
    "signal_emit",
    "checkpoint_started",
    "checkpoint_completed",
    "checkpoint_failed",
    "running",
    "paused",
];

/// Canonical `MutationKindV2` names accepted by `mutation_kinds`.
pub const MUTATION_KIND_VALUES: &[&str] = &[
    "Founder",
    "Root",
    "Point",
    "Substitution",
    "Insertion",
    "Deletion",
    "DuplicationGene",
    "DuplicationSegment",
    "Inversion",
    "Translocation",
    "Crossover",
    "Regulatory",
    "HorizontalTransfer",
    "GenomeDuplication",
    "UserInjection",
];

const HOST_EVENT_KINDS: &[&str] = &[
    "mutation",
    "birth",
    "division",
    "death",
    "state_changed",
    "error",
    "frame_gap",
    "breakpoint_hit",
    "trace_dropped",
    "checkpoint_started",
    "checkpoint_completed",
    "checkpoint_failed",
    "cell_attack",
    "cell_damage",
    "cell_transfer",
    "transmission_impulse",
    "transmission_fire",
    "transmission_plasticity",
    "signal_emit",
];

const SYNTHETIC_EVENT_KINDS: &[&str] = &[
    "population_above",
    "population_below",
    "extinction",
    "world_change",
    "event_gap",
];

pub(crate) struct EventHub {
    sync_lock: Mutex<()>,
    state: Mutex<HubState>,
    first_peer_seen: AtomicBool,
}

impl EventHub {
    pub(crate) fn new() -> Self {
        Self {
            sync_lock: Mutex::new(()),
            state: Mutex::new(HubState::new()),
            first_peer_seen: AtomicBool::new(false),
        }
    }

    /// Marks that at least one MCP peer context was observed (used only for
    /// capability/diagnostic honesty; notifications do not depend on it).
    #[allow(dead_code)]
    pub(crate) fn note_peer_seen(&self) {
        self.first_peer_seen.store(true, Ordering::Release);
    }

    #[allow(dead_code)]
    pub(crate) fn peer_seen(&self) -> bool {
        self.first_peer_seen.load(Ordering::Acquire)
    }
}

struct HubState {
    subscriptions: BTreeMap<u64, Subscription>,
    next_subscription_id: u64,
    last_identity: Option<WorldIdentity>,
    last_tick: u64,
    last_metrics: Option<WorldMetrics>,
    last_lost_total: u64,
    pending_world_change_reason: Option<String>,
}

impl HubState {
    fn new() -> Self {
        Self {
            subscriptions: BTreeMap::new(),
            next_subscription_id: 1,
            last_identity: None,
            last_tick: 0,
            last_metrics: None,
            last_lost_total: 0,
            pending_world_change_reason: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorldIdentity {
    world_id: String,
    branch_id: String,
    world_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorldMetrics {
    cells: u64,
    bonds: u64,
    genomes: u64,
}

impl WorldMetrics {
    fn from_summary(summary: &WorldSummaryV1) -> Self {
        Self {
            cells: summary.cell_count,
            bonds: summary.bond_count,
            genomes: summary.genome_count,
        }
    }

    fn get(self, metric: ThresholdMetric) -> u64 {
        match metric {
            ThresholdMetric::Cells => self.cells,
            ThresholdMetric::Bonds => self.bonds,
            ThresholdMetric::Genomes => self.genomes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ThresholdMetric {
    Cells,
    Bonds,
    Genomes,
}

impl ThresholdMetric {
    fn as_str(self) -> &'static str {
        match self {
            Self::Cells => "cells",
            Self::Bonds => "bonds",
            Self::Genomes => "genomes",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "cells" => Some(Self::Cells),
            "bonds" => Some(Self::Bonds),
            "genomes" => Some(Self::Genomes),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ThresholdOp {
    Gt,
    Ge,
    Lt,
    Le,
}

impl ThresholdOp {
    fn as_str(self) -> &'static str {
        match self {
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Le => "<=",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            ">" => Some(Self::Gt),
            ">=" => Some(Self::Ge),
            "<" => Some(Self::Lt),
            "<=" => Some(Self::Le),
            _ => None,
        }
    }

    fn matches(self, value: u64, threshold: u64) -> bool {
        match self {
            Self::Gt => value > threshold,
            Self::Ge => value >= threshold,
            Self::Lt => value < threshold,
            Self::Le => value <= threshold,
        }
    }

    fn event_kind(self) -> &'static str {
        match self {
            Self::Gt | Self::Ge => "population_above",
            Self::Lt | Self::Le => "population_below",
        }
    }
}

#[derive(Debug, Clone)]
struct ThresholdSpec {
    metric: ThresholdMetric,
    op: ThresholdOp,
    threshold: u64,
    cooldown_ticks: u32,
}

#[derive(Debug, Clone)]
struct ThresholdState {
    spec: ThresholdSpec,
    last_condition: bool,
    last_fired_tick: Option<u64>,
    fire_count: u64,
}

#[derive(Debug, Clone)]
struct QueuedEvent {
    sequence: u64,
    event: Value,
}

struct Subscription {
    id: u64,
    name: Option<String>,
    events: Vec<String>,
    mutation_kinds: Vec<MutationKindV2>,
    thresholds: Vec<ThresholdState>,
    max_queue: usize,
    emit_initial: bool,
    notifications: bool,
    queue: VecDeque<QueuedEvent>,
    next_sequence: u64,
    dropped_events: u64,
    total_enqueued: u64,
    total_delivered: u64,
    total_notified: u64,
    notify_cursor: u64,
    created_tick: u64,
    last_sync_tick: u64,
    world_epoch: u64,
}

struct SubscriptionConfig {
    name: Option<String>,
    events: Vec<String>,
    mutation_kinds: Vec<MutationKindV2>,
    thresholds: Vec<ThresholdSpec>,
    max_queue: usize,
    emit_initial: bool,
    notifications: bool,
}

impl Subscription {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: u64,
        config: SubscriptionConfig,
        tick: u64,
        identity: &WorldIdentity,
        metrics: WorldMetrics,
    ) -> Self {
        let thresholds: Vec<ThresholdState> = config
            .thresholds
            .into_iter()
            .map(|spec| {
                let last_condition = spec.op.matches(metrics.get(spec.metric), spec.threshold);
                ThresholdState {
                    spec,
                    last_condition,
                    last_fired_tick: None,
                    fire_count: 0,
                }
            })
            .collect();
        let mut sub = Self {
            id,
            name: config.name,
            events: config.events,
            mutation_kinds: config.mutation_kinds,
            thresholds,
            max_queue: config.max_queue,
            emit_initial: config.emit_initial,
            notifications: config.notifications,
            queue: VecDeque::new(),
            next_sequence: 1,
            dropped_events: 0,
            total_enqueued: 0,
            total_delivered: 0,
            total_notified: 0,
            notify_cursor: 0,
            created_tick: tick,
            last_sync_tick: tick,
            world_epoch: identity.world_epoch,
        };
        if sub.emit_initial {
            let len = sub.thresholds.len();
            for index in 0..len {
                let emit = sub.thresholds[index].last_condition;
                if !emit {
                    continue;
                }
                let value = metrics.get(sub.thresholds[index].spec.metric);
                let spec = sub.thresholds[index].spec.clone();
                let fire_count = {
                    let threshold = &mut sub.thresholds[index];
                    threshold.last_fired_tick = Some(tick);
                    threshold.fire_count = threshold.fire_count.saturating_add(1);
                    threshold.fire_count
                };
                let payload = threshold_payload(&spec, value, None, index, fire_count, "initial");
                sub.enqueue(
                    &identity.world_id,
                    &identity.branch_id,
                    identity.world_epoch,
                    tick,
                    spec.op.event_kind(),
                    "threshold",
                    payload,
                );
            }
        }
        sub
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue(
        &mut self,
        world_id: &str,
        branch_id: &str,
        world_epoch: u64,
        tick: u64,
        kind: &str,
        source: &str,
        payload: Value,
    ) {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        let event = json!({
            "subscription_id": self.id,
            "sequence": sequence,
            "world_id": world_id,
            "branch_id": branch_id,
            "world_epoch": world_epoch,
            "tick": tick,
            "kind": kind,
            "source": source,
            "payload": payload,
        });
        if self.queue.len() >= self.max_queue {
            self.queue.pop_front();
            self.dropped_events = self.dropped_events.saturating_add(1);
        }
        self.queue.push_back(QueuedEvent { sequence, event });
        self.total_enqueued = self.total_enqueued.saturating_add(1);
    }

    fn oldest_sequence(&self) -> u64 {
        self.queue
            .front()
            .map(|item| item.sequence)
            .unwrap_or(self.next_sequence)
    }

    fn matches_event(
        &self,
        kind: &str,
        mutation_kind: Option<MutationKindV2>,
        state: Option<&str>,
    ) -> bool {
        for filter in &self.events {
            let matched = match filter.as_str() {
                "all" => true,
                "birth" => kind == "birth" || kind == "division",
                "division" => kind == "division",
                "mutation" => kind == "mutation",
                "horizontal_transfer" => {
                    kind == "mutation" && mutation_kind == Some(MutationKindV2::HorizontalTransfer)
                }
                "crossover" => {
                    kind == "mutation" && mutation_kind == Some(MutationKindV2::Crossover)
                }
                "state_changed" => kind == "state_changed",
                "running" => {
                    kind == "state_changed"
                        && state.is_some_and(|value| value.eq_ignore_ascii_case("running"))
                }
                "paused" => {
                    kind == "state_changed"
                        && state.is_some_and(|value| value.eq_ignore_ascii_case("paused"))
                }
                other => kind == other,
            };
            if matched {
                return true;
            }
        }
        false
    }

    fn matches_plain_kind(&self, kind: &str) -> bool {
        self.events
            .iter()
            .any(|filter| filter == "all" || filter == kind)
    }
}

fn threshold_payload(
    spec: &ThresholdSpec,
    value: u64,
    previous_value: Option<u64>,
    threshold_index: usize,
    fire_count: u64,
    trigger: &str,
) -> Value {
    json!({
        "metric": spec.metric.as_str(),
        "op": spec.op.as_str(),
        "threshold": spec.threshold,
        "value": value,
        "previous_value": previous_value,
        "cooldown_ticks": spec.cooldown_ticks,
        "threshold_index": threshold_index,
        "fire_count": fire_count,
        "trigger": trigger,
    })
}

fn subscription_json(sub: &Subscription) -> Value {
    let thresholds: Vec<Value> = sub
        .thresholds
        .iter()
        .map(|threshold| {
            let cooldown_until_tick = threshold
                .last_fired_tick
                .map(|last| last.saturating_add(u64::from(threshold.spec.cooldown_ticks)));
            json!({
                "metric": threshold.spec.metric.as_str(),
                "op": threshold.spec.op.as_str(),
                "threshold": threshold.spec.threshold,
                "cooldown_ticks": threshold.spec.cooldown_ticks,
                "current_condition": threshold.last_condition,
                "armed": !threshold.last_condition,
                "last_fired_tick": threshold.last_fired_tick,
                "cooldown_until_tick": cooldown_until_tick,
                "fire_count": threshold.fire_count,
            })
        })
        .collect();
    let mutation_kinds: Vec<&str> = sub.mutation_kinds.iter().map(|kind| kind.name()).collect();
    json!({
        "subscription_id": sub.id,
        "name": sub.name,
        "events": sub.events,
        "mutation_kinds": mutation_kinds,
        "thresholds": thresholds,
        "max_queue": sub.max_queue,
        "emit_initial": sub.emit_initial,
        "notifications_enabled": sub.notifications,
        "created_tick": sub.created_tick,
        "world_epoch": sub.world_epoch,
        "next_sequence": sub.next_sequence,
        "oldest_sequence": sub.oldest_sequence(),
        "queued_count": sub.queue.len(),
        "total_enqueued": sub.total_enqueued,
        "total_delivered": sub.total_delivered,
        "dropped_events": sub.dropped_events,
        "last_sync_tick": sub.last_sync_tick,
        "notification_cursor": sub.notify_cursor,
        "total_notified": sub.total_notified,
    })
}

fn host_event_parts(event: &SimEventV1) -> (&'static str, Value, Option<MutationKindV2>) {
    match &event.payload {
        SimEventPayloadV1::CellBorn(born) => {
            let kind = if born.parent_cell_id.is_some() {
                "division"
            } else {
                "birth"
            };
            (kind, cell_born_payload(born), None)
        }
        SimEventPayloadV1::CellDied(died) => ("death", cell_died_payload(died), None),
        SimEventPayloadV1::Mutation(mutation) => {
            let payload = json!({
                "mutation_kind": mutation.mutation_kind.name(),
                "mutation_kind_tag": mutation.mutation_kind.as_u16(),
                "cell_id": mutation.cell_id,
                "parent_cell_id": mutation.parent_cell_id,
                "genome": genome_ref_json(&mutation.genome),
                "parent_genomes": mutation.parent_genomes.iter().map(genome_ref_json).collect::<Vec<_>>(),
                "lineage_id": mutation.lineage_id,
                "birth_depth": mutation.birth_depth,
                "lineage_event_id": mutation.lineage_event_id,
            });
            ("mutation", payload, Some(mutation.mutation_kind))
        }
        SimEventPayloadV1::BreakpointHit(hit) => (
            "breakpoint_hit",
            json!({
                "breakpoint_id": hit.breakpoint_id.as_u64(),
                "cell_id": hit.cell_id,
                "gene_index": hit.gene_index,
                "ip": hit.ip,
                "hit_tick": hit.hit_tick,
            }),
            None,
        ),
        SimEventPayloadV1::CheckpointStarted(started) => (
            "checkpoint_started",
            json!({
                "job_id": started.job_id.as_u64(),
                "capture_tick": started.capture_tick,
            }),
            None,
        ),
        SimEventPayloadV1::CheckpointCompleted(completed) => (
            "checkpoint_completed",
            json!({
                "job_id": completed.job_id.as_u64(),
                "checkpoint_id": completed.checkpoint_id.to_hex(),
                "captured_tick": completed.captured_tick,
            }),
            None,
        ),
        SimEventPayloadV1::CheckpointFailed(failed) => (
            "checkpoint_failed",
            json!({
                "job_id": failed.job_id.as_u64(),
                "error": {
                    "code": failed.error.code.name(),
                    "code_id": failed.error.code.as_u16(),
                    "retryable": failed.error.retryable,
                    "detail": failed.error.detail,
                },
            }),
            None,
        ),
        SimEventPayloadV1::TraceDropped(dropped) => (
            "trace_dropped",
            json!({
                "subscription_id": dropped.subscription_id.as_u64(),
                "dropped_count": dropped.dropped_count,
                "oldest_available_sequence": dropped.oldest_available_sequence,
            }),
            None,
        ),
        SimEventPayloadV1::SimulationError(error) => (
            "error",
            json!({
                "code": error.code.name(),
                "code_id": error.code.as_u16(),
                "retryable": error.recoverable,
                "recoverable": error.recoverable,
                "detail": error.detail,
            }),
            None,
        ),
        SimEventPayloadV1::FrameGap(gap) => (
            "frame_gap",
            json!({
                "subscription_id": gap.subscription_id.as_u64(),
                "last_frame_id": gap.last_frame_id,
                "next_available_frame_id": gap.next_available_frame_id,
            }),
            None,
        ),
        SimEventPayloadV1::StateChanged(changed) => (
            "state_changed",
            json!({
                "state": changed.state.name(),
                "state_id": changed.state.as_u16(),
                "revision": changed.revision,
            }),
            None,
        ),
        SimEventPayloadV1::CellAttack(attack) => (
            "cell_attack",
            json!({
                "source_cell": attack.source_cell,
                "target_cell": attack.target_cell,
                "attack_kind": attack.attack_kind.name(),
                "attack_kind_tag": attack.attack_kind.as_u8(),
                "damage_applied_raw": attack.damage_applied_raw,
                "damage_mitigated_raw": attack.damage_mitigated_raw,
                "energy_received_raw": attack.energy_received_raw,
                "biomass_raw": attack.biomass_raw,
                "membrane_raw": attack.membrane_raw,
                "ruptured": attack.ruptured,
            }),
            None,
        ),
        SimEventPayloadV1::CellDamage(damage) => (
            "cell_damage",
            json!({
                "target_cell": damage.target_cell,
                "damage_kind": damage.damage_kind.name(),
                "damage_kind_tag": damage.damage_kind.as_u8(),
                "requested_raw": damage.requested_raw,
                "envelope_mitigated_raw": damage.envelope_mitigated_raw,
                "pigment_mitigated_raw": damage.pigment_mitigated_raw,
                "reinforcement_mitigated_raw": damage.reinforcement_mitigated_raw,
                "applied_raw": damage.applied_raw,
            }),
            None,
        ),
        SimEventPayloadV1::CellTransfer(transfer) => (
            "cell_transfer",
            json!({
                "source_cell": transfer.source_cell,
                "target_cell": transfer.target_cell,
                "bond_id": transfer.bond_id,
                "substance": transfer.substance,
                "amount_raw": transfer.amount_raw,
            }),
            None,
        ),
        SimEventPayloadV1::TransmissionImpulse(impulse) => (
            "transmission_impulse",
            json!({
                "source_cell": impulse.source_cell,
                "target_cell": impulse.target_cell,
                "bond_id": impulse.bond_id,
                "due_tick": impulse.due_tick,
                "amplitude_raw": impulse.amplitude_raw,
            }),
            None,
        ),
        SimEventPayloadV1::TransmissionFire(fire) => (
            "transmission_fire",
            json!({
                "cell_id": fire.cell_id,
                "bond_id": fire.bond_id,
                "potential_before_raw": fire.potential_before_raw,
                "threshold_raw": fire.threshold_raw,
                "potential_after_raw": fire.potential_after_raw,
            }),
            None,
        ),
        SimEventPayloadV1::TransmissionPlasticity(plasticity) => (
            "transmission_plasticity",
            json!({
                "cell_id": plasticity.cell_id,
                "bond_id": plasticity.bond_id,
                "old_weight_raw": plasticity.old_weight_raw,
                "new_weight_raw": plasticity.new_weight_raw,
                "strengthened": plasticity.strengthened,
                "energy_spent_raw": plasticity.energy_spent_raw,
            }),
            None,
        ),
        SimEventPayloadV1::SignalEmit(emit) => (
            "signal_emit",
            json!({
                "cell_id": emit.cell_id,
                "channel": emit.channel,
                "strength_raw": emit.strength_raw,
            }),
            None,
        ),
    }
}

fn cell_born_payload(born: &CellBornEventV1) -> Value {
    json!({
        "cell_id": born.cell_id,
        "parent_cell_id": born.parent_cell_id,
        "genome": genome_ref_json(&born.genome),
        "birth_depth": born.birth_depth,
        "x_q16_16": born.x_q16_16,
        "y_q16_16": born.y_q16_16,
    })
}

fn cell_died_payload(died: &CellDiedEventV1) -> Value {
    json!({
        "cell_id": died.cell_id,
        "cause_code": died.cause_code,
        "age_ticks": died.age_ticks,
        "returned_matter_raw": died.returned_matter_raw,
    })
}

fn emit_host_event(sub: &mut Subscription, event: &SimEventV1) {
    let (kind, payload, mutation_kind) = host_event_parts(event);
    if kind == "mutation"
        && !sub.mutation_kinds.is_empty()
        && !mutation_kind.is_some_and(|kind| sub.mutation_kinds.contains(&kind))
    {
        return;
    }
    let state = (kind == "state_changed")
        .then(|| payload.get("state").and_then(Value::as_str))
        .flatten();
    if !sub.matches_event(kind, mutation_kind, state) {
        return;
    }
    sub.enqueue(
        &event.world_id.to_hex(),
        &event.branch_id.to_hex(),
        event.world_epoch,
        event.tick,
        kind,
        "host",
        payload,
    );
}

#[allow(clippy::too_many_arguments)]
fn evaluate_thresholds(
    subscriptions: &mut BTreeMap<u64, Subscription>,
    metric: ThresholdMetric,
    previous_value: u64,
    value: u64,
    tick: u64,
    world_id: &str,
    branch_id: &str,
    world_epoch: u64,
) {
    if previous_value == value {
        return;
    }
    for sub in subscriptions.values_mut() {
        let len = sub.thresholds.len();
        for index in 0..len {
            let fired = {
                let threshold = &mut sub.thresholds[index];
                if threshold.spec.metric != metric {
                    continue;
                }
                let condition = threshold.spec.op.matches(value, threshold.spec.threshold);
                let was = threshold.last_condition;
                threshold.last_condition = condition;
                let cooldown_ok = threshold.last_fired_tick.is_none_or(|last| {
                    tick >= last.saturating_add(u64::from(threshold.spec.cooldown_ticks))
                });
                if !was && condition && cooldown_ok {
                    threshold.last_fired_tick = Some(tick);
                    threshold.fire_count = threshold.fire_count.saturating_add(1);
                    Some((threshold.spec.clone(), threshold.fire_count))
                } else {
                    None
                }
            };
            if let Some((spec, fire_count)) = fired {
                let payload = threshold_payload(
                    &spec,
                    value,
                    Some(previous_value),
                    index,
                    fire_count,
                    "edge",
                );
                sub.enqueue(
                    world_id,
                    branch_id,
                    world_epoch,
                    tick,
                    spec.op.event_kind(),
                    "threshold",
                    payload,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_extinction(
    subscriptions: &mut BTreeMap<u64, Subscription>,
    previous_cells: u64,
    next_cells: u64,
    tick: u64,
    world_id: &str,
    branch_id: &str,
    world_epoch: u64,
) {
    if !(previous_cells > 0 && next_cells == 0) {
        return;
    }
    let payload = json!({
        "previous_cell_count": previous_cells,
        "cell_count": next_cells,
        "metric": "cells",
        "trigger": "transition_to_zero",
    });
    for sub in subscriptions.values_mut() {
        if sub.matches_plain_kind("extinction") {
            sub.enqueue(
                world_id,
                branch_id,
                world_epoch,
                tick,
                "extinction",
                "synthetic",
                payload.clone(),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_metric_transition(
    subscriptions: &mut BTreeMap<u64, Subscription>,
    metric: ThresholdMetric,
    previous_value: u64,
    value: u64,
    tick: u64,
    world_id: &str,
    branch_id: &str,
    world_epoch: u64,
) {
    evaluate_thresholds(
        subscriptions,
        metric,
        previous_value,
        value,
        tick,
        world_id,
        branch_id,
        world_epoch,
    );
    if metric == ThresholdMetric::Cells {
        emit_extinction(
            subscriptions,
            previous_value,
            value,
            tick,
            world_id,
            branch_id,
            world_epoch,
        );
    }
}

impl EventHub {
    pub(crate) fn has_notification_subscriptions(&self) -> bool {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.subscriptions.values().any(|sub| sub.notifications)
    }

    pub(crate) fn collect_pending_notifications(&self, max: usize) -> Vec<Value> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut out = Vec::new();
        for sub in guard.subscriptions.values_mut() {
            if !sub.notifications || out.len() >= max {
                continue;
            }
            let oldest = sub.oldest_sequence();
            if sub.notify_cursor.saturating_add(1) < oldest {
                sub.notify_cursor = oldest.saturating_sub(1);
            }
            let mut cursor = sub.notify_cursor;
            let mut sent = 0u64;
            for item in &sub.queue {
                if item.sequence <= cursor {
                    continue;
                }
                if out.len() >= max {
                    break;
                }
                out.push(json!({
                    "event": item.event.clone(),
                    "data_classification": CLASS_UNTRUSTED_WORLD,
                    "notice": UNTRUSTED_NOTICE,
                }));
                cursor = item.sequence;
                sent = sent.saturating_add(1);
            }
            sub.notify_cursor = cursor;
            sub.total_notified = sub.total_notified.saturating_add(sent);
        }
        out
    }

    fn apply_sync(
        &self,
        snapshot: &SnapshotRefV1,
        summary: &WorldSummaryV1,
        events: Vec<SimEventV1>,
        lost_total: u64,
    ) {
        let world_id = summary.world_id.to_hex();
        let branch_id = snapshot.branch_id.to_hex();
        let epoch = snapshot.world_epoch;
        let tick = snapshot.tick;
        let new_identity = WorldIdentity {
            world_id: world_id.clone(),
            branch_id: branch_id.clone(),
            world_epoch: epoch,
        };
        let new_metrics = WorldMetrics::from_summary(summary);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lost_delta = lost_total.saturating_sub(guard.last_lost_total);
        let previous_metrics = guard.last_metrics;

        if guard.last_identity.as_ref() != Some(&new_identity) {
            if let Some(old_identity) = guard.last_identity.clone() {
                let mut old_events = Vec::new();
                let mut new_events = Vec::new();
                for event in events {
                    let event_identity = WorldIdentity {
                        world_id: event.world_id.to_hex(),
                        branch_id: event.branch_id.to_hex(),
                        world_epoch: event.world_epoch,
                    };
                    if event_identity == new_identity {
                        new_events.push(event);
                    } else {
                        old_events.push(event);
                    }
                }
                for event in &old_events {
                    for sub in guard.subscriptions.values_mut() {
                        emit_host_event(sub, event);
                    }
                }
                let reason = guard
                    .pending_world_change_reason
                    .take()
                    .unwrap_or_else(|| "identity_changed".to_owned());
                let old_tick = guard.last_tick;
                for sub in guard.subscriptions.values_mut() {
                    if sub.matches_plain_kind("world_change") {
                        let payload = json!({
                            "reason": reason,
                            "old_world_id": old_identity.world_id,
                            "old_branch_id": old_identity.branch_id,
                            "old_world_epoch": old_identity.world_epoch,
                            "old_tick": old_tick,
                            "new_world_id": new_identity.world_id,
                            "new_branch_id": new_identity.branch_id,
                            "new_world_epoch": new_identity.world_epoch,
                            "new_tick": tick,
                        });
                        sub.enqueue(
                            &new_identity.world_id,
                            &new_identity.branch_id,
                            new_identity.world_epoch,
                            tick,
                            "world_change",
                            "synthetic",
                            payload,
                        );
                    }
                }
                for event in &new_events {
                    for sub in guard.subscriptions.values_mut() {
                        emit_host_event(sub, event);
                    }
                }
                for sub in guard.subscriptions.values_mut() {
                    for threshold in &mut sub.thresholds {
                        threshold.last_condition = threshold.spec.op.matches(
                            new_metrics.get(threshold.spec.metric),
                            threshold.spec.threshold,
                        );
                        threshold.last_fired_tick = None;
                    }
                    sub.last_sync_tick = tick;
                    sub.world_epoch = epoch;
                }
                guard.last_identity = Some(new_identity);
                guard.last_metrics = Some(new_metrics);
                guard.last_tick = tick;
                guard.last_lost_total = lost_total;
                return;
            }
            guard.last_identity = Some(new_identity);
            guard.last_metrics = Some(new_metrics);
            guard.last_tick = tick;
            guard.last_lost_total = lost_total;
            guard.pending_world_change_reason.take();
            for sub in guard.subscriptions.values_mut() {
                sub.last_sync_tick = tick;
                sub.world_epoch = epoch;
            }
            return;
        }

        let previous_metrics = previous_metrics.unwrap_or(new_metrics);

        if lost_delta > 0 {
            let payload = json!({
                "lost_events": lost_delta,
                "previous_lost_total": guard.last_lost_total,
                "total_lost": lost_total,
                "reason": "host_event_loss",
                "tick": tick,
            });
            for sub in guard.subscriptions.values_mut() {
                if sub.matches_plain_kind("event_gap") {
                    sub.enqueue(
                        &world_id,
                        &branch_id,
                        epoch,
                        tick,
                        "event_gap",
                        "synthetic",
                        payload.clone(),
                    );
                }
            }
        }

        for event in &events {
            for sub in guard.subscriptions.values_mut() {
                emit_host_event(sub, event);
            }
        }

        if lost_delta > 0 {
            for metric in [
                ThresholdMetric::Cells,
                ThresholdMetric::Bonds,
                ThresholdMetric::Genomes,
            ] {
                evaluate_metric_transition(
                    &mut guard.subscriptions,
                    metric,
                    previous_metrics.get(metric),
                    new_metrics.get(metric),
                    tick,
                    &world_id,
                    &branch_id,
                    epoch,
                );
            }
        } else {
            let mut cell_deltas: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
            for event in &events {
                match &event.payload {
                    SimEventPayloadV1::CellBorn(_) => {
                        cell_deltas.entry(event.tick).or_default().0 += 1;
                    }
                    SimEventPayloadV1::CellDied(_) => {
                        cell_deltas.entry(event.tick).or_default().1 += 1;
                    }
                    _ => {}
                }
            }
            let mut current_cells = previous_metrics.cells;
            for (event_tick, (births, deaths)) in cell_deltas {
                let next_cells = current_cells.saturating_add(births).saturating_sub(deaths);
                if next_cells != current_cells {
                    evaluate_metric_transition(
                        &mut guard.subscriptions,
                        ThresholdMetric::Cells,
                        current_cells,
                        next_cells,
                        event_tick,
                        &world_id,
                        &branch_id,
                        epoch,
                    );
                }
                current_cells = next_cells;
            }
            if summary.cell_count != current_cells {
                evaluate_metric_transition(
                    &mut guard.subscriptions,
                    ThresholdMetric::Cells,
                    current_cells,
                    summary.cell_count,
                    tick,
                    &world_id,
                    &branch_id,
                    epoch,
                );
            }
            if new_metrics.bonds != previous_metrics.bonds {
                evaluate_metric_transition(
                    &mut guard.subscriptions,
                    ThresholdMetric::Bonds,
                    previous_metrics.bonds,
                    new_metrics.bonds,
                    tick,
                    &world_id,
                    &branch_id,
                    epoch,
                );
            }
            if new_metrics.genomes != previous_metrics.genomes {
                evaluate_metric_transition(
                    &mut guard.subscriptions,
                    ThresholdMetric::Genomes,
                    previous_metrics.genomes,
                    new_metrics.genomes,
                    tick,
                    &world_id,
                    &branch_id,
                    epoch,
                );
            }
        }

        for sub in guard.subscriptions.values_mut() {
            sub.last_sync_tick = tick;
            sub.world_epoch = epoch;
        }
        guard.last_metrics = Some(new_metrics);
        guard.last_tick = tick;
        guard.last_lost_total = lost_total;
    }
}

#[derive(Debug)]
struct CollectedBatch {
    events: Vec<Value>,
    has_more: bool,
    after_sequence: u64,
    next_cursor: u64,
    next_sequence: u64,
    oldest_sequence: u64,
    dropped_events: u64,
    queued_count: usize,
    total_delivered: u64,
}

fn collect_batch(
    sub: &mut Subscription,
    after_sequence: u64,
    limit: usize,
) -> Result<CollectedBatch, AdapterError> {
    let next_sequence = sub.next_sequence;
    let oldest_sequence = sub.oldest_sequence();
    if after_sequence.saturating_add(1) < oldest_sequence {
        return Err(AdapterError::stale_snapshot(format!(
            "event cursor {after_sequence} is older than the oldest retained sequence {oldest_sequence} ({} events dropped)",
            sub.dropped_events
        ))
        .with_hint(format!(
            "Use after_sequence={} to resume from the oldest retained event, or after_sequence={} to skip to live events.",
            oldest_sequence.saturating_sub(1),
            next_sequence.saturating_sub(1)
        ))
        .with_extra(json!({
            "subscription_id": sub.id,
            "oldest_sequence": oldest_sequence,
            "next_sequence": next_sequence,
            "dropped_events": sub.dropped_events,
            "retry_after_sequence": oldest_sequence.saturating_sub(1),
        })));
    }
    let mut events = Vec::new();
    let mut last_sequence = after_sequence;
    let mut has_more = false;
    for item in &sub.queue {
        if item.sequence <= after_sequence {
            continue;
        }
        if events.len() >= limit {
            has_more = true;
            break;
        }
        events.push(item.event.clone());
        last_sequence = item.sequence;
    }
    let returned = events.len() as u64;
    sub.total_delivered = sub.total_delivered.saturating_add(returned);
    let next_cursor = if returned > 0 {
        last_sequence
    } else {
        after_sequence
    };
    Ok(CollectedBatch {
        events,
        has_more,
        after_sequence,
        next_cursor,
        next_sequence,
        oldest_sequence,
        dropped_events: sub.dropped_events,
        queued_count: sub.queue.len(),
        total_delivered: sub.total_delivered,
    })
}

fn batch_json(batch: &CollectedBatch, sub_id: u64) -> Value {
    json!({
        "subscription_id": sub_id,
        "events": batch.events,
        "returned": batch.events.len(),
        "has_more": batch.has_more,
        "after_sequence": batch.after_sequence,
        "next_cursor": batch.next_cursor,
        "next_sequence": batch.next_sequence,
        "oldest_sequence": batch.oldest_sequence,
        "dropped_events": batch.dropped_events,
        "queued_count": batch.queued_count,
        "total_delivered": batch.total_delivered,
    })
}

fn parse_u64_value(value: &Value, label: &str) -> Result<u64, AdapterError> {
    value.as_u64().ok_or_else(|| {
        AdapterError::invalid_argument(format!("{label} must be an unsigned 64-bit integer"))
    })
}

fn parse_u32_bounded_value(
    value: &Value,
    label: &str,
    min: u32,
    max: u32,
) -> Result<u32, AdapterError> {
    let raw = parse_u64_value(value, label)?;
    let parsed = u32::try_from(raw).map_err(|_| {
        AdapterError::invalid_argument(format!(
            "{label} is outside the unsigned 32-bit integer range"
        ))
    })?;
    if !(min..=max).contains(&parsed) {
        return Err(AdapterError::invalid_argument(format!(
            "{label} value {parsed} is outside {min}..={max}"
        )));
    }
    Ok(parsed)
}

fn parse_optional_u32_arg(
    args: &Map<String, Value>,
    key: &str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, AdapterError> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => parse_u32_bounded_value(value, &format!("argument `{key}`"), min, max),
    }
}

fn parse_optional_string_arg(
    args: &Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<Option<String>, AdapterError> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => {
            if text.is_empty() || text.len() > max_len {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` must be 1..={max_len} bytes"
                )));
            }
            Ok(Some(text.clone()))
        }
        Some(_) => Err(AdapterError::invalid_argument(format!(
            "argument `{key}` must be a string"
        ))),
    }
}

fn parse_mutation_kind_name(raw: &str) -> Result<MutationKindV2, AdapterError> {
    let normalized: String = raw
        .chars()
        .filter(|character| *character != '_' && *character != '-' && !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    for kind in MutationKindV2::ALL {
        let candidate: String = kind
            .name()
            .chars()
            .filter(|character| *character != '_' && *character != '-')
            .flat_map(char::to_lowercase)
            .collect();
        if candidate == normalized {
            return Ok(kind);
        }
    }
    Err(AdapterError::invalid_argument(format!(
        "unknown mutation_kind `{raw}`; expected one of {MUTATION_KIND_VALUES:?} or numeric tag 1..=15"
    )))
}

fn parse_mutation_kind(value: &Value) -> Result<MutationKindV2, AdapterError> {
    match value {
        Value::String(text) => parse_mutation_kind_name(text),
        Value::Number(number) => {
            let raw = number.as_u64().ok_or_else(|| {
                AdapterError::invalid_argument(
                    "mutation_kinds numeric tags must be integers in 1..=15".to_owned(),
                )
            })?;
            let tag = u16::try_from(raw).ok();
            tag.and_then(|tag| MutationKindV2::from_u16(tag).ok())
                .ok_or_else(|| {
                    AdapterError::invalid_argument(format!(
                        "unknown mutation_kind numeric tag {raw}; expected 1..=15"
                    ))
                })
        }
        _ => Err(AdapterError::invalid_argument(
            "each mutation_kinds item must be a string name or numeric tag".to_owned(),
        )),
    }
}

fn parse_mutation_kinds(args: &Map<String, Value>) -> Result<Vec<MutationKindV2>, AdapterError> {
    let Some(value) = args.get("mutation_kinds") else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(AdapterError::invalid_argument(
            "argument `mutation_kinds` must be an array".to_owned(),
        ));
    };
    if items.len() > MutationKindV2::ALL.len() {
        return Err(AdapterError::invalid_argument(format!(
            "argument `mutation_kinds` accepts at most {} entries",
            MutationKindV2::ALL.len()
        )));
    }
    let mut kinds = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let kind = parse_mutation_kind(item)?;
        if !seen.insert(kind.as_u16()) {
            return Err(AdapterError::invalid_argument(format!(
                "duplicate mutation_kind `{}`",
                kind.name()
            )));
        }
        kinds.push(kind);
    }
    Ok(kinds)
}

fn parse_threshold_object(
    value: &Value,
    label: &str,
    fixed_op: Option<ThresholdOp>,
    default_metric: ThresholdMetric,
) -> Result<ThresholdSpec, AdapterError> {
    let Value::Object(map) = value else {
        return Err(AdapterError::invalid_argument(format!(
            "{label} must be an object"
        )));
    };
    if let Some(op) = fixed_op {
        reject_unknown(map, &["threshold", "metric", "cooldown_ticks"])?;
        let _ = op;
    } else {
        reject_unknown(map, &["metric", "op", "threshold", "cooldown_ticks"])?;
    }
    let metric = match map.get("metric") {
        None => default_metric,
        Some(Value::String(raw)) => ThresholdMetric::parse(raw).ok_or_else(|| {
            AdapterError::invalid_argument(format!(
                "unknown threshold metric `{raw}`; expected cells, bonds or genomes"
            ))
        })?,
        Some(_) => {
            return Err(AdapterError::invalid_argument(
                "threshold `metric` must be a string".to_owned(),
            ));
        }
    };
    let op = match fixed_op {
        Some(op) => op,
        None => match map.get("op") {
            Some(Value::String(raw)) => ThresholdOp::parse(raw).ok_or_else(|| {
                AdapterError::invalid_argument(format!(
                    "unknown threshold op `{raw}`; expected >, >=, < or <="
                ))
            })?,
            Some(_) => {
                return Err(AdapterError::invalid_argument(
                    "threshold `op` must be a string".to_owned(),
                ));
            }
            None => {
                return Err(AdapterError::invalid_argument(
                    "threshold requires `op`".to_owned(),
                ));
            }
        },
    };
    let threshold = map.get("threshold").ok_or_else(|| {
        AdapterError::invalid_argument("threshold requires `threshold`".to_owned())
    })?;
    let threshold = parse_u64_value(threshold, "threshold `threshold`")?;
    let cooldown_ticks = match map.get("cooldown_ticks") {
        None => 0,
        Some(value) => parse_u32_bounded_value(value, "threshold `cooldown_ticks`", 0, u32::MAX)?,
    };
    Ok(ThresholdSpec {
        metric,
        op,
        threshold,
        cooldown_ticks,
    })
}

fn parse_thresholds(args: &Map<String, Value>) -> Result<Vec<ThresholdSpec>, AdapterError> {
    let mut specs = Vec::new();
    if let Some(value) = args.get("thresholds") {
        let Value::Array(items) = value else {
            return Err(AdapterError::invalid_argument(
                "argument `thresholds` must be an array".to_owned(),
            ));
        };
        if items.len() > MAX_EVENT_THRESHOLDS {
            return Err(AdapterError::invalid_argument(format!(
                "argument `thresholds` accepts at most {MAX_EVENT_THRESHOLDS} entries"
            )));
        }
        for item in items {
            specs.push(parse_threshold_object(
                item,
                "each thresholds item",
                None,
                ThresholdMetric::Cells,
            )?);
        }
    }
    for (key, op) in [
        ("population_above", ThresholdOp::Gt),
        ("population_below", ThresholdOp::Lt),
    ] {
        let Some(value) = args.get(key) else {
            continue;
        };
        let spec = match value {
            Value::Object(_) => parse_threshold_object(
                value,
                &format!("argument `{key}`"),
                Some(op),
                ThresholdMetric::Cells,
            )?,
            _ => {
                let threshold = parse_u64_value(value, &format!("argument `{key}`"))?;
                ThresholdSpec {
                    metric: ThresholdMetric::Cells,
                    op,
                    threshold,
                    cooldown_ticks: 0,
                }
            }
        };
        specs.push(spec);
    }
    if specs.len() > MAX_EVENT_THRESHOLDS {
        return Err(AdapterError::invalid_argument(format!(
            "a subscription accepts at most {MAX_EVENT_THRESHOLDS} thresholds"
        )));
    }
    let mut seen = BTreeSet::new();
    for spec in &specs {
        if !seen.insert((spec.metric, spec.op, spec.threshold)) {
            return Err(AdapterError::invalid_argument(format!(
                "duplicate threshold {} {} {}",
                spec.metric.as_str(),
                spec.op.as_str(),
                spec.threshold
            )));
        }
    }
    Ok(specs)
}

fn parse_events_filter(
    args: &Map<String, Value>,
    has_thresholds: bool,
) -> Result<Vec<String>, AdapterError> {
    let Some(value) = args.get("events") else {
        return if has_thresholds {
            Ok(Vec::new())
        } else {
            Ok(vec!["all".to_owned()])
        };
    };
    let Value::Array(items) = value else {
        return Err(AdapterError::invalid_argument(
            "argument `events` must be an array".to_owned(),
        ));
    };
    if items.len() > EVENT_FILTER_VALUES.len() {
        return Err(AdapterError::invalid_argument(format!(
            "argument `events` accepts at most {} entries",
            EVENT_FILTER_VALUES.len()
        )));
    }
    let mut filters = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let Value::String(raw) = item else {
            return Err(AdapterError::invalid_argument(
                "each events item must be a string".to_owned(),
            ));
        };
        if !EVENT_FILTER_VALUES.contains(&raw.as_str()) {
            return Err(AdapterError::invalid_argument(format!(
                "unknown event filter `{raw}`; expected one of {EVENT_FILTER_VALUES:?}"
            )));
        }
        if !seen.insert(raw.clone()) {
            return Err(AdapterError::invalid_argument(format!(
                "duplicate event filter `{raw}`"
            )));
        }
        filters.push(raw.clone());
    }
    if filters.is_empty() && !has_thresholds {
        return Err(AdapterError::invalid_argument(
            "argument `events` must not be empty when no thresholds are configured".to_owned(),
        ));
    }
    Ok(filters)
}

fn parse_subscription_config(
    args: &Map<String, Value>,
) -> Result<SubscriptionConfig, AdapterError> {
    let name = parse_optional_string_arg(args, "name", 120)?;
    let thresholds = parse_thresholds(args)?;
    let events = parse_events_filter(args, !thresholds.is_empty())?;
    let mutation_kinds = parse_mutation_kinds(args)?;
    let max_queue = parse_optional_u32_arg(
        args,
        "max_queue",
        DEFAULT_EVENT_MAX_QUEUE,
        1,
        MAX_EVENT_MAX_QUEUE,
    )? as usize;
    let emit_initial = optional_bool(args, "emit_initial")?.unwrap_or(false);
    let notifications = optional_bool(args, "notifications")?.unwrap_or(true);
    Ok(SubscriptionConfig {
        name,
        events,
        mutation_kinds,
        thresholds,
        max_queue,
        emit_initial,
        notifications,
    })
}

/// Capability advertisement for session-scoped event subscriptions.
pub fn events_capabilities_json() -> Value {
    json!({
        "enabled": true,
        "session_scoped": true,
        "durable_history": false,
        "tools": [
            "subscribe_events",
            "list_event_subscriptions",
            "unsubscribe_events",
            "poll_events",
            "wait_events"
        ],
        "event_filters": EVENT_FILTER_VALUES,
        "host_event_kinds": HOST_EVENT_KINDS,
        "synthetic_event_kinds": SYNTHETIC_EVENT_KINDS,
        "mutation_kinds": MUTATION_KIND_VALUES,
        "threshold_metrics": ["cells", "bonds", "genomes"],
        "threshold_ops": [">", ">=", "<", "<="],
        "limits": {
            "max_subscriptions": MAX_EVENT_SUBSCRIPTIONS,
            "default_max_queue": DEFAULT_EVENT_MAX_QUEUE,
            "max_queue": MAX_EVENT_MAX_QUEUE,
            "max_thresholds": MAX_EVENT_THRESHOLDS,
            "default_poll_limit": DEFAULT_EVENT_POLL_LIMIT,
            "max_poll_limit": MAX_EVENT_POLL_LIMIT,
            "default_wait_timeout_ms": DEFAULT_EVENT_WAIT_TIMEOUT_MS,
            "max_wait_timeout_ms": MAX_EVENT_WAIT_TIMEOUT_MS,
            "notification_burst_per_tick": MAX_EVENT_NOTIFICATION_BURST,
            "notification_interval_ms": crate::limits::EVENT_NOTIFICATION_INTERVAL_MS,
        },
        "notifications": {
            "method": EVENT_NOTIFICATION_METHOD,
            "params_shape": {
                "event": "event envelope (same shape as poll_events events)",
                "data_classification": CLASS_UNTRUSTED_WORLD,
                "notice": UNTRUSTED_NOTICE,
            },
            "delivery": "best-effort push via MCP server custom notifications; poll_events/wait_events are authoritative and use independent cursors",
        },
        "threshold_semantics": "Edge-triggered on false->true using authoritative summary metrics and per-tick cells reconstructed from drained CellBorn/CellDied events when no host events were lost; cooldown_ticks suppresses re-fires until tick >= last_fired_tick + cooldown_ticks; thresholds fire even when not listed in events.",
        "event_sources": {
            "host": "SimHost::drain_events() (mutation, birth/division, death, state_changed, error, frame_gap, breakpoint_hit, trace_dropped, checkpoint_*, ephemeral VFX events)",
            "threshold": "population_above / population_below evaluated from WorldSummaryV1 metrics and reconstructed cell counts",
            "synthetic": "extinction (cells >0 -> 0), world_change (world_id/branch_id/world_epoch change), event_gap (host lost_event_count increased)"
        },
        "untrusted_notice": UNTRUSTED_NOTICE,
    })
}

impl Adapter {
    fn sync_events_under_lock(&self) -> Result<ObservedSnapshot, AdapterError> {
        let gateway: std::sync::Arc<WorldGateway> = self.gw();
        let observed = gateway.observe_snapshot()?;
        let summary = gateway.get_world_summary(&observed)?;
        let events = gateway.drain_events();
        let lost_total = gateway.lost_event_count();
        self.events
            .apply_sync(&observed.snapshot, &summary, events, lost_total);
        Ok(observed)
    }

    /// Serialized observational sync: drains host events and updates
    /// subscriptions/thresholds. Never called while holding the adapter's
    /// world lock.
    pub(crate) fn sync_events(&self) -> Result<ObservedSnapshot, AdapterError> {
        let _guard = self
            .events
            .sync_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.sync_events_under_lock()
    }

    pub(crate) fn sync_events_best_effort(&self) {
        if self.control.is_some() {
            let _ = self.sync_events();
        }
    }

    pub(crate) fn set_pending_world_change_reason(&self, reason: &str) {
        let mut guard = self
            .events
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.pending_world_change_reason = Some(reason.to_owned());
    }

    pub(crate) fn clear_pending_world_change_reason(&self) {
        let mut guard = self
            .events
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.pending_world_change_reason = None;
    }

    /// Background notification sync entry point (safe to call from blocking
    /// worker threads; read-only mode is a no-op).
    pub fn sync_event_subscriptions(&self) -> Result<(), AdapterError> {
        if self.control.is_none() {
            return Ok(());
        }
        self.sync_events().map(|_| ())
    }

    /// Removes up to `max` pending push notifications across all
    /// notification-enabled subscriptions using independent notification
    /// cursors (polling does not suppress push and vice versa).
    pub fn collect_pending_notifications(&self, max: usize) -> Vec<Value> {
        self.events.collect_pending_notifications(max)
    }

    /// True when at least one active subscription has push notifications
    /// enabled (the background notifier skips gateway sync otherwise).
    pub fn has_notification_subscriptions(&self) -> bool {
        self.events.has_notification_subscriptions()
    }

    pub(crate) fn tool_subscribe_events(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "name",
                "events",
                "mutation_kinds",
                "thresholds",
                "population_above",
                "population_below",
                "max_queue",
                "emit_initial",
                "notifications",
            ],
        )?;
        let config = parse_subscription_config(&args)?;
        let _guard = self
            .events
            .sync_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let observed = self.sync_events_under_lock()?;
        let descriptor = {
            let mut guard = self
                .events
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.subscriptions.len() >= MAX_EVENT_SUBSCRIPTIONS {
                return Err(AdapterError::quota_exceeded(
                    format!(
                        "event subscription quota exceeded: max {MAX_EVENT_SUBSCRIPTIONS} active subscriptions"
                    ),
                    false,
                )
                .with_hint("Unsubscribe an existing subscription with unsubscribe_events and retry.")
                .with_extra(json!({
                    "scope": "event_subscriptions",
                    "limit": MAX_EVENT_SUBSCRIPTIONS,
                    "active": guard.subscriptions.len(),
                })));
            }
            let identity = guard.last_identity.clone().ok_or_else(|| {
                AdapterError::internal("event subscription baseline identity is unavailable")
            })?;
            let metrics = guard.last_metrics.ok_or_else(|| {
                AdapterError::internal("event subscription baseline metrics are unavailable")
            })?;
            let tick = guard.last_tick;
            let id = guard.next_subscription_id;
            guard.next_subscription_id = guard.next_subscription_id.saturating_add(1);
            let sub = Subscription::new(id, config, tick, &identity, metrics);
            let descriptor = subscription_json(&sub);
            guard.subscriptions.insert(id, sub);
            descriptor
        };
        Ok(self.success_envelope(&observed.snapshot, descriptor))
    }

    pub(crate) fn tool_list_event_subscriptions(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &[])?;
        let observed = self.sync_events()?;
        let data = {
            let guard = self
                .events
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let subscriptions: Vec<Value> = guard
                .subscriptions
                .values()
                .map(subscription_json)
                .collect();
            json!({
                "subscriptions": subscriptions,
                "count": subscriptions.len(),
                "max_subscriptions": MAX_EVENT_SUBSCRIPTIONS,
                "notification_method": EVENT_NOTIFICATION_METHOD,
                "durable_history": false,
            })
        };
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_unsubscribe_events(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["subscription_id"])?;
        let subscription_id = required_u64(&args, "subscription_id")?;
        let removed = {
            let mut guard = self
                .events
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.subscriptions.remove(&subscription_id)
        };
        let Some(sub) = removed else {
            return Err(AdapterError::not_found(format!(
                "event subscription {subscription_id} not found"
            )));
        };
        let observed = self.gw().observe_snapshot()?;
        let mut data = subscription_json(&sub);
        if let Value::Object(map) = &mut data {
            map.insert("removed".to_owned(), Value::Bool(true));
            map.insert(
                "remaining_subscriptions".to_owned(),
                json!(
                    self.events
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .subscriptions
                        .len()
                ),
            );
        }
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    fn parse_poll_args(
        &self,
        args: &Map<String, Value>,
        allow_timeout: bool,
    ) -> Result<(u64, u64, u32, u64), AdapterError> {
        let subscription_id = required_u64(args, "subscription_id")?;
        let after_sequence = match args.get("after_sequence") {
            None => 0,
            Some(value) => parse_u64_value(value, "argument `after_sequence`")?,
        };
        let limit = parse_optional_u32_arg(
            args,
            "limit",
            DEFAULT_EVENT_POLL_LIMIT,
            1,
            MAX_EVENT_POLL_LIMIT,
        )?;
        let timeout_ms = if allow_timeout {
            match args.get("timeout_ms") {
                None => DEFAULT_EVENT_WAIT_TIMEOUT_MS,
                Some(value) => parse_u64_value(value, "argument `timeout_ms`")?,
            }
        } else {
            0
        };
        if allow_timeout && timeout_ms > MAX_EVENT_WAIT_TIMEOUT_MS {
            return Err(AdapterError::invalid_argument(format!(
                "argument `timeout_ms` value {timeout_ms} exceeds maximum {MAX_EVENT_WAIT_TIMEOUT_MS}"
            )));
        }
        Ok((subscription_id, after_sequence, limit, timeout_ms))
    }

    fn ensure_subscription_exists(&self, subscription_id: u64) -> Result<(), AdapterError> {
        let guard = self
            .events
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.subscriptions.contains_key(&subscription_id) {
            Ok(())
        } else {
            Err(AdapterError::not_found(format!(
                "event subscription {subscription_id} not found"
            )))
        }
    }

    pub(crate) fn tool_poll_events(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["subscription_id", "after_sequence", "limit"])?;
        let (subscription_id, after_sequence, limit, _) = self.parse_poll_args(&args, false)?;
        self.ensure_subscription_exists(subscription_id)?;
        let observed = self.sync_events()?;
        let data = {
            let mut guard = self
                .events
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(sub) = guard.subscriptions.get_mut(&subscription_id) else {
                return Err(AdapterError::not_found(format!(
                    "event subscription {subscription_id} not found"
                )));
            };
            let batch = collect_batch(sub, after_sequence, limit as usize)?;
            batch_json(&batch, subscription_id)
        };
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_wait_events(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &["subscription_id", "after_sequence", "limit", "timeout_ms"],
        )?;
        let (subscription_id, after_sequence, limit, timeout_ms) =
            self.parse_poll_args(&args, true)?;
        self.ensure_subscription_exists(subscription_id)?;
        let started = Instant::now();
        let timeout = Duration::from_millis(timeout_ms);
        loop {
            let observed = self.sync_events()?;
            let batch = {
                let mut guard = self
                    .events
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let Some(sub) = guard.subscriptions.get_mut(&subscription_id) else {
                    return Err(AdapterError::not_found(format!(
                        "event subscription {subscription_id} not found"
                    )));
                };
                collect_batch(sub, after_sequence, limit as usize)?
            };
            let waited_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            if !batch.events.is_empty() {
                let mut data = batch_json(&batch, subscription_id);
                if let Value::Object(map) = &mut data {
                    map.insert("timed_out".to_owned(), Value::Bool(false));
                    map.insert("waited_ms".to_owned(), json!(waited_ms));
                    map.insert("timeout_ms".to_owned(), json!(timeout_ms));
                }
                return Ok(self.success_envelope(&observed.snapshot, data));
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                let mut data = batch_json(&batch, subscription_id);
                if let Value::Object(map) = &mut data {
                    map.insert("timed_out".to_owned(), Value::Bool(true));
                    map.insert("waited_ms".to_owned(), json!(waited_ms));
                    map.insert("timeout_ms".to_owned(), json!(timeout_ms));
                }
                return Ok(self.success_envelope(&observed.snapshot, data));
            }
            let remaining = timeout.saturating_sub(elapsed);
            let slice = remaining.min(Duration::from_millis(20));
            std::thread::sleep(slice);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/events.rs"]
mod tests;

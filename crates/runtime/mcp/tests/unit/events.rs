use super::*;
use vitagene_protocol::sim::{
    CellBornEventV1, CellDiedEventV1, GenomeRefV1, SimEventPayloadV1, StateChangedEventV1,
};
use vitagene_protocol::{BranchId, Digest, WorldId};

const WORLD_BYTES: [u8; 16] = *b"vitagene-test-01";
const BRANCH_BYTES: [u8; 16] = *b"main-branch-0001";

fn world_id() -> WorldId {
    WorldId::from_bytes(WORLD_BYTES)
}

fn branch_id() -> BranchId {
    BranchId::from_bytes(BRANCH_BYTES)
}

fn snapshot(epoch: u64, tick: u64) -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: epoch,
        branch_id: branch_id(),
        tick,
        revision: tick,
        snapshot_token: None,
    }
}

fn summary(epoch: u64, tick: u64, cells: u64, bonds: u64, genomes: u64) -> WorldSummaryV1 {
    WorldSummaryV1 {
        snapshot: snapshot(epoch, tick),
        world_id: world_id(),
        state: vitagene_protocol::sim::SimState::Paused,
        cell_count: cells,
        bond_count: bonds,
        genome_count: genomes,
        median_birth_depth_q16_16: None,
        max_birth_depth: 0,
    }
}

fn genome_ref() -> GenomeRefV1 {
    GenomeRefV1::new(1, Digest::from_bytes([7u8; 32]))
}

fn born_event(tick: u64, sequence: u64, cell_id: u64, parent_cell_id: Option<u64>) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 0,
        tick,
        sequence,
        payload: SimEventPayloadV1::CellBorn(CellBornEventV1 {
            cell_id,
            parent_cell_id,
            genome: genome_ref(),
            birth_depth: 1,
            x_q16_16: 10,
            y_q16_16: 20,
        }),
    }
}

fn died_event(tick: u64, sequence: u64, cell_id: u64) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 0,
        tick,
        sequence,
        payload: SimEventPayloadV1::CellDied(CellDiedEventV1 {
            cell_id,
            cause_code: 1,
            age_ticks: 7,
            returned_matter_raw: 1234,
        }),
    }
}

fn mutation_event(tick: u64, sequence: u64, kind: MutationKindV2) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 0,
        tick,
        sequence,
        payload: SimEventPayloadV1::Mutation(vitagene_protocol::sim::MutationEventV2 {
            lineage_event_id: 9,
            mutation_kind: kind,
            cell_id: 11,
            parent_cell_id: Some(10),
            genome: genome_ref(),
            parent_genomes: vec![GenomeRefV1::new(1, Digest::from_bytes([8u8; 32]))],
            lineage_id: 4,
            birth_depth: 2,
        }),
    }
}

fn state_event(
    tick: u64,
    sequence: u64,
    epoch: u64,
    state: vitagene_protocol::sim::SimState,
) -> SimEventV1 {
    SimEventV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: epoch,
        tick,
        sequence,
        payload: SimEventPayloadV1::StateChanged(StateChangedEventV1 {
            state,
            revision: tick,
        }),
    }
}

fn add_sub(hub: &EventHub, config: SubscriptionConfig) -> u64 {
    let mut guard = hub.state.lock().unwrap();
    let id = guard.next_subscription_id;
    guard.next_subscription_id += 1;
    let identity = guard.last_identity.clone().expect("identity baseline");
    let metrics = guard.last_metrics.expect("metrics baseline");
    let tick = guard.last_tick;
    let sub = Subscription::new(id, config, tick, &identity, metrics);
    guard.subscriptions.insert(id, sub);
    id
}

fn base_config() -> SubscriptionConfig {
    SubscriptionConfig {
        name: None,
        events: vec!["all".to_owned()],
        mutation_kinds: Vec::new(),
        thresholds: Vec::new(),
        max_queue: 256,
        emit_initial: false,
        notifications: true,
    }
}

fn threshold_sub(
    op: ThresholdOp,
    threshold: u64,
    cooldown_ticks: u32,
    emit_initial: bool,
) -> SubscriptionConfig {
    SubscriptionConfig {
        events: Vec::new(),
        thresholds: vec![ThresholdSpec {
            metric: ThresholdMetric::Cells,
            op,
            threshold,
            cooldown_ticks,
        }],
        emit_initial,
        ..base_config()
    }
}

fn events_of(hub: &EventHub, id: u64) -> Vec<Value> {
    let mut guard = hub.state.lock().unwrap();
    let sub = guard.subscriptions.get_mut(&id).unwrap();
    let batch = collect_batch(sub, 0, 256).expect("batch");
    batch.events
}

#[test]
fn threshold_edges_rearm_and_cooldown_are_deterministic() {
    let hub = EventHub::new();
    hub.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let id = add_sub(&hub, threshold_sub(ThresholdOp::Gt, 2, 2, false));

    // 2 -> 3 fires at tick 1.
    hub.apply_sync(&snapshot(0, 1), &summary(0, 1, 3, 0, 1), Vec::new(), 0);
    // Staying above does not re-fire.
    hub.apply_sync(&snapshot(0, 2), &summary(0, 2, 4, 0, 1), Vec::new(), 0);
    // Fall below re-arms; rise at tick 3 is allowed (1 + 2 <= 3).
    hub.apply_sync(&snapshot(0, 3), &summary(0, 3, 2, 0, 1), Vec::new(), 0);
    hub.apply_sync(&snapshot(0, 4), &summary(0, 4, 3, 0, 1), Vec::new(), 0);
    let events = events_of(&hub, id);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["kind"], "population_above");
    assert_eq!(events[0]["tick"], 1);
    assert_eq!(events[0]["payload"]["value"], 3);
    assert_eq!(events[0]["payload"]["previous_value"], 2);
    assert_eq!(events[0]["payload"]["trigger"], "edge");
    assert_eq!(events[0]["source"], "threshold");
    assert_eq!(events[1]["tick"], 4);

    // Cooldown suppresses an edge while it lasts and allows a later edge.
    let hub2 = EventHub::new();
    hub2.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let cooldown_id = add_sub(&hub2, threshold_sub(ThresholdOp::Gt, 2, 5, false));
    hub2.apply_sync(&snapshot(0, 1), &summary(0, 1, 3, 0, 1), Vec::new(), 0);
    hub2.apply_sync(&snapshot(0, 2), &summary(0, 2, 2, 0, 1), Vec::new(), 0);
    // Re-cross at tick 3 is suppressed by cooldown (1 + 5 = 6).
    hub2.apply_sync(&snapshot(0, 3), &summary(0, 3, 3, 0, 1), Vec::new(), 0);
    hub2.apply_sync(&snapshot(0, 4), &summary(0, 4, 2, 0, 1), Vec::new(), 0);
    // Re-cross at tick 7 is allowed.
    hub2.apply_sync(&snapshot(0, 7), &summary(0, 7, 3, 0, 1), Vec::new(), 0);
    let events = events_of(&hub2, cooldown_id);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["tick"], 1);
    assert_eq!(events[1]["tick"], 7);

    // emit_initial delivers currently-true thresholds and sets the baseline.
    let hub3 = EventHub::new();
    hub3.apply_sync(&snapshot(0, 0), &summary(0, 0, 3, 1, 2), Vec::new(), 0);
    let initial_id = add_sub(&hub3, threshold_sub(ThresholdOp::Ge, 3, 0, true));
    let events = events_of(&hub3, initial_id);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["payload"]["trigger"], "initial");
    assert_eq!(events[0]["payload"]["metric"], "cells");
    assert_eq!(events[0]["payload"]["value"], 3);
}

#[test]
fn per_tick_cell_count_reconstruction_and_extinction() {
    let hub = EventHub::new();
    hub.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let threshold_id = add_sub(&hub, threshold_sub(ThresholdOp::Gt, 2, 0, false));
    let mut life = base_config();
    life.events = vec!["death".to_owned(), "extinction".to_owned()];
    let life_id = add_sub(&hub, life);

    // Multi-tick step: births at ticks 2 and 5, death at tick 6 -> summary count 3.
    let events = vec![
        born_event(2, 1, 10, Some(1)),
        born_event(5, 2, 11, Some(1)),
        died_event(6, 3, 10),
    ];
    hub.apply_sync(&snapshot(0, 9), &summary(0, 9, 3, 0, 1), events, 0);
    let threshold_events = events_of(&hub, threshold_id);
    assert_eq!(threshold_events.len(), 1);
    // Fired at the tick of the first crossing, not at the final summary tick.
    assert_eq!(threshold_events[0]["tick"], 2);
    assert_eq!(threshold_events[0]["payload"]["value"], 3);

    // Count 3 -> 1 at tick 10 (two deaths), then 1 -> 0 at tick 11.
    hub.apply_sync(
        &snapshot(0, 11),
        &summary(0, 11, 0, 0, 1),
        vec![
            died_event(10, 4, 11),
            died_event(10, 5, 12),
            died_event(11, 6, 1),
        ],
        0,
    );
    let life_events = events_of(&hub, life_id);
    let extinction: Vec<&Value> = life_events
        .iter()
        .filter(|event| event["kind"] == "extinction")
        .collect();
    assert_eq!(extinction.len(), 1);
    assert_eq!(extinction[0]["tick"], 11);
    assert_eq!(extinction[0]["payload"]["previous_cell_count"], 1);
    assert_eq!(extinction[0]["payload"]["cell_count"], 0);
    assert_eq!(extinction[0]["source"], "synthetic");
    // Further ticks at zero do not duplicate extinction.
    hub.apply_sync(&snapshot(0, 12), &summary(0, 12, 0, 0, 1), Vec::new(), 0);
    let life_events = events_of(&hub, life_id);
    assert_eq!(
        life_events
            .iter()
            .filter(|event| event["kind"] == "extinction")
            .count(),
        1
    );
}

#[test]
fn event_gap_is_emitted_once_and_reconciles_to_summary() {
    let hub = EventHub::new();
    hub.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let mut config = base_config();
    config.events = vec!["event_gap".to_owned(), "birth".to_owned()];
    config.thresholds = vec![ThresholdSpec {
        metric: ThresholdMetric::Cells,
        op: ThresholdOp::Gt,
        threshold: 2,
        cooldown_ticks: 0,
    }];
    let id = add_sub(&hub, config);
    // Lost 4 host events; a surviving birth at tick 2 and summary count 5.
    hub.apply_sync(
        &snapshot(0, 3),
        &summary(0, 3, 5, 0, 1),
        vec![born_event(2, 10, 99, Some(1))],
        4,
    );
    let events = events_of(&hub, id);
    let gap: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "event_gap")
        .collect();
    assert_eq!(gap.len(), 1);
    assert_eq!(gap[0]["payload"]["lost_events"], 4);
    assert_eq!(gap[0]["payload"]["total_lost"], 4);
    assert_eq!(gap[0]["source"], "synthetic");
    let threshold: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "population_above")
        .collect();
    assert_eq!(threshold.len(), 1);
    assert_eq!(threshold[0]["tick"], 3);
    assert_eq!(threshold[0]["payload"]["value"], 5);
    // No new gap when lost counter is unchanged.
    hub.apply_sync(&snapshot(0, 4), &summary(0, 4, 5, 0, 1), Vec::new(), 4);
    let events = events_of(&hub, id);
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "event_gap")
            .count(),
        1
    );
}

#[test]
fn world_change_reason_keeps_old_events_and_resets_threshold_baseline() {
    let hub = EventHub::new();
    hub.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let mut config = base_config();
    config.events = vec!["world_change".to_owned(), "state_changed".to_owned()];
    config.thresholds = vec![ThresholdSpec {
        metric: ThresholdMetric::Cells,
        op: ThresholdOp::Gt,
        threshold: 2,
        cooldown_ticks: 0,
    }];
    let id = add_sub(&hub, config);
    // An old-epoch event is queued before the world changes.
    hub.apply_sync(
        &snapshot(0, 1),
        &summary(0, 1, 2, 0, 1),
        vec![state_event(
            1,
            1,
            0,
            vitagene_protocol::sim::SimState::Running,
        )],
        0,
    );
    {
        let mut guard = hub.state.lock().unwrap();
        guard.pending_world_change_reason = Some("restore_checkpoint".to_owned());
    }
    // New epoch 3 with 4 cells: threshold baseline becomes true without a
    // false->true transition event; old queued event stays epoch 0.
    hub.apply_sync(
        &snapshot(3, 0),
        &summary(3, 0, 4, 0, 1),
        vec![state_event(
            0,
            2,
            3,
            vitagene_protocol::sim::SimState::Paused,
        )],
        0,
    );
    let events = events_of(&hub, id);
    let states: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "state_changed")
        .collect();
    assert_eq!(states.len(), 2);
    assert_eq!(states[0]["world_epoch"], 0);
    assert_eq!(states[1]["world_epoch"], 3);
    let changes: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "world_change")
        .collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["world_epoch"], 3);
    assert_eq!(changes[0]["payload"]["reason"], "restore_checkpoint");
    assert_eq!(changes[0]["payload"]["old_world_epoch"], 0);
    assert_eq!(changes[0]["payload"]["new_world_epoch"], 3);
    assert!(
        events
            .iter()
            .all(|event| event["kind"] != "population_above")
    );
    let guard = hub.state.lock().unwrap();
    assert!(guard.subscriptions[&id].thresholds[0].last_condition);
    assert!(
        guard.subscriptions[&id].thresholds[0]
            .last_fired_tick
            .is_none()
    );
}

#[test]
fn host_event_payloads_filters_and_notification_cursors() {
    let hub = EventHub::new();
    hub.apply_sync(&snapshot(0, 0), &summary(0, 0, 2, 0, 1), Vec::new(), 0);
    let mut ht_config = base_config();
    ht_config.events = vec!["horizontal_transfer".to_owned()];
    let ht_id = add_sub(&hub, ht_config);
    let mut crossover_config = base_config();
    crossover_config.events = vec!["crossover".to_owned()];
    let crossover_id = add_sub(&hub, crossover_config);
    let mut point_config = base_config();
    point_config.events = vec!["mutation".to_owned()];
    point_config.mutation_kinds = vec![MutationKindV2::Point];
    let point_id = add_sub(&hub, point_config);
    let mut birth_config = base_config();
    birth_config.events = vec!["birth".to_owned()];
    let birth_id = add_sub(&hub, birth_config);
    let mut division_config = base_config();
    division_config.events = vec!["division".to_owned()];
    let division_id = add_sub(&hub, division_config);
    let mut quiet_config = base_config();
    quiet_config.notifications = false;
    let quiet_id = add_sub(&hub, quiet_config);

    let events = vec![
        mutation_event(1, 1, MutationKindV2::HorizontalTransfer),
        mutation_event(1, 2, MutationKindV2::Point),
        mutation_event(1, 3, MutationKindV2::Crossover),
        born_event(1, 4, 21, Some(1)),
        born_event(1, 5, 22, None),
    ];
    hub.apply_sync(&snapshot(0, 2), &summary(0, 2, 4, 0, 1), events, 0);

    let ht_events = events_of(&hub, ht_id);
    assert_eq!(ht_events.len(), 1);
    assert_eq!(
        ht_events[0]["payload"]["mutation_kind"],
        "HorizontalTransfer"
    );
    assert_eq!(ht_events[0]["payload"]["mutation_kind_tag"], 13);
    assert_eq!(ht_events[0]["payload"]["genome"]["isa_version"], 1);
    assert_eq!(
        ht_events[0]["payload"]["genome"]["digest"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(
        ht_events[0]["payload"]["parent_genomes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(ht_events[0]["payload"]["lineage_event_id"], 9);
    assert_eq!(events_of(&hub, crossover_id).len(), 1);
    assert_eq!(
        events_of(&hub, crossover_id)[0]["payload"]["mutation_kind"],
        "Crossover"
    );
    let point_events = events_of(&hub, point_id);
    assert_eq!(point_events.len(), 1);
    assert_eq!(point_events[0]["payload"]["mutation_kind"], "Point");
    // "birth" matches both parented and unparented CellBorn; "division" only parented.
    assert_eq!(events_of(&hub, birth_id).len(), 2);
    let division_events = events_of(&hub, division_id);
    assert_eq!(division_events.len(), 1);
    assert_eq!(division_events[0]["kind"], "division");
    let birth_only_events: Vec<Value> = events_of(&hub, birth_id)
        .into_iter()
        .filter(|event| event["kind"] == "birth")
        .collect();
    assert_eq!(birth_only_events.len(), 1);
    assert_eq!(
        birth_only_events[0]["payload"]["parent_cell_id"],
        Value::Null
    );
    assert_eq!(events_of(&hub, division_id)[0]["payload"]["cell_id"], 21);

    // Notification cursor is independent from poll cursor: polling first does
    // not suppress pending pushes; disabled notifications are excluded.
    let guard = hub.state.lock().unwrap();
    assert_eq!(guard.subscriptions[&ht_id].total_delivered, 1);
    drop(guard);
    let pending = hub.collect_pending_notifications(100);
    assert!(!pending.is_empty());
    assert!(
        pending
            .iter()
            .all(|item| item["data_classification"] == "untrusted_world_data")
    );
    assert!(pending.iter().all(|item| item["notice"].is_string()));
    assert!(
        pending
            .iter()
            .all(|item| { item["event"]["subscription_id"].as_u64() != Some(quiet_id) })
    );
    assert!(hub.collect_pending_notifications(100).is_empty());
    let guard = hub.state.lock().unwrap();
    assert_eq!(guard.subscriptions[&quiet_id].total_notified, 0);
    assert!(guard.subscriptions[&ht_id].total_notified >= 1);
}

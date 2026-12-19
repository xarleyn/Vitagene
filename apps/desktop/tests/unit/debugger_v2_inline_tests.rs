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

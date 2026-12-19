use super::tests::TestDir;
use super::*;
use vitagene_protocol::sim::{BreakpointSpecV1, SimEventPayloadV1, TraceFilterV1};

const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

fn wait_until(mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if predicate() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_query(bridge: &SimBridge, request_id: u128) -> Result<SimReplyResultV1, SimErrorV1> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        for reply in bridge.take_query_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for query {request_id}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_debug(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        for reply in bridge.take_debug_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for debug reply"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn scheduler_bridge_roundtrips_trace_breakpoints_and_events() {
    let dir = TestDir::new("trace-breakpoints");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("scheduler bridge spawns");
    assert!(wait_until(|| bridge.status().subscription.is_some()));

    let caps_id = bridge.query(SimQueryV1::GetCapabilities).unwrap();
    let caps = wait_query(&bridge, caps_id).expect("capabilities");
    match caps {
        SimReplyResultV1::Capabilities(caps) => {
            caps.validate().unwrap();
            assert!(caps.supports_trace);
            assert!(caps.supports_breakpoints);
        }
        other => panic!("unexpected capabilities: {other:?}"),
    }

    let trace_filter = TraceFilterV1 {
        cell_ids: vec![1],
        gene_ids: Vec::new(),
        opcode_mask: None,
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: true,
    };
    let sub_id = bridge.subscribe_trace(trace_filter, 128).unwrap();
    let subscription = match wait_debug(&bridge, sub_id).expect("subscribe trace") {
        Some(SimReplyResultV1::TraceSubscription(subscription)) => subscription,
        other => panic!("unexpected subscribe trace reply: {other:?}"),
    };
    assert_eq!(subscription.capacity, 128);

    bridge.step(2).unwrap();
    assert!(wait_until(|| {
        let status = bridge.status();
        status.tick == 2 && !status.pending_any()
    }));

    let trace_req = bridge
        .get_trace(subscription.subscription_id, 256, None)
        .unwrap();
    let page = match wait_query(&bridge, trace_req).expect("GetTrace") {
        SimReplyResultV1::TracePage(page) => page,
        other => panic!("unexpected GetTrace reply: {other:?}"),
    };
    assert!(!page.entries.is_empty());
    assert!(
        page.entries
            .iter()
            .all(|entry| entry.tick == 2 && entry.cell_id == 1)
    );

    let bp_req = bridge
        .set_breakpoint(BreakpointSpecV1::Ip { cell_id: 1, ip: 0 }, true)
        .unwrap();
    let bp_id = match wait_debug(&bridge, bp_req).expect("set breakpoint") {
        Some(SimReplyResultV1::Breakpoint(result)) => result.breakpoint_id,
        other => panic!("unexpected SetBreakpoint reply: {other:?}"),
    };

    // The step stops at the completed tick-4 boundary (2 of 5 ticks).
    bridge.step(5).unwrap();
    assert!(wait_until(|| {
        let status = bridge.status();
        status.tick == 4 && !status.pending_any()
    }));
    let events_deadline = Instant::now() + WAIT_TIMEOUT;
    let events = loop {
        let events = bridge.take_debug_events();
        if events
            .iter()
            .any(|event| matches!(event.payload, SimEventPayloadV1::BreakpointHit(_)))
        {
            break events;
        }
        assert!(
            Instant::now() < events_deadline,
            "timed out waiting for BreakpointHit"
        );
        thread::sleep(Duration::from_millis(2));
    };
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => Some(*hit),
            _ => None,
        })
        .expect("BreakpointHit event through bridge");
    assert_eq!(hit.breakpoint_id, bp_id);
    assert_eq!(hit.hit_tick, 4);
    assert_eq!(hit.cell_id, 1);

    let remove_req = bridge.remove_breakpoint(bp_id).unwrap();
    assert!(
        wait_debug(&bridge, remove_req)
            .expect("remove breakpoint")
            .is_none()
    );
    let unsub_req = bridge
        .unsubscribe_trace(subscription.subscription_id)
        .unwrap();
    assert!(
        wait_debug(&bridge, unsub_req)
            .expect("unsubscribe trace")
            .is_none()
    );
}

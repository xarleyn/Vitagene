//! Tests for SimHost v2.1 read-only query execution (VIT-81).

use super::*;
use vitagene_analytics::MetricRow;
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_genome::assemble;
use vitagene_protocol::dto::GenomeV1 as ProtocolGenomeV1;
use vitagene_protocol::sim::{
    GetCellQueryV1, GetWorldSummaryQueryV1, PageRequestV1, SimCommandV1, SimQueryV1,
    SimReplyBodyV1, SimReplyResultV1, SimRequestV1, StepCommandV1, SubscribeTraceCommandV1,
    TraceFilterV1, WorldSummaryV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorV1;
use vitagene_protocol::sim_v2_queries::*;
use vitagene_protocol::{BranchId, WorldId};
use vitagene_world::{FieldChannel, WorldConfig};

const STEAL_ASM: &str =
    "GENE Steal\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Steal\nEND\n";
const DONOR_ASM: &str = "GENE Borrow\n    HALT\nEND\n";
const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const SESSION: u128 = 0x5651_0001;

struct Harness {
    host: SimHost,
    tick: u64,
    revision: u64,
    session: u128,
    next_request_id: u128,
}

impl Harness {
    fn from_sim(sim: Simulation) -> Self {
        let tick = sim.tick().get();
        let host = SimHost::spawn(sim).expect("host spawns");
        Self {
            host,
            tick,
            revision: 0,
            session: SESSION,
            next_request_id: 1,
        }
    }

    fn snapshot(&self) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: self.host.world_epoch(),
            branch_id: self.host.branch_id(),
            tick: self.tick,
            revision: self.revision,
            snapshot_token: None,
        }
    }

    fn next_id(&mut self) -> u128 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        id
    }

    fn v1_command(&mut self, command: SimCommandV1) -> vitagene_protocol::sim::SimReplyV1 {
        let request = SimRequestV1::command(
            self.next_id(),
            self.session,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            command,
        );
        let reply = self.host.request(request).expect("v1 command reply");
        self.revision = reply.revision;
        reply
    }

    fn subscribe_trace(&mut self, filter: TraceFilterV1, capacity: u32) -> SubscriptionId {
        let reply = self.v1_command(SimCommandV1::SubscribeTrace(SubscribeTraceCommandV1 {
            filter,
            capacity,
        }));
        assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::TraceSubscription(sub)) => sub.subscription_id,
            other => panic!("unexpected SubscribeTrace body: {other:?}"),
        }
    }

    fn step(&mut self, count: u32) {
        let reply = self.v1_command(SimCommandV1::Step(StepCommandV1 { count }));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        self.tick = self.tick.saturating_add(u64::from(count));
        self.revision = reply.revision;
    }

    fn v1_summary(&mut self) -> WorldSummaryV1 {
        let request = SimRequestV1::query(
            self.next_id(),
            self.session,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: self.snapshot(),
            }),
        );
        let reply = self.host.request(request).expect("summary reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        match reply.body {
            SimReplyBodyV1::Result(SimReplyResultV1::WorldSummary(summary)) => summary,
            other => panic!("unexpected GetWorldSummary body: {other:?}"),
        }
    }

    fn build_request(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryRequest {
        SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
            request_id: self.next_id(),
            session_id: self.session,
            world_id: self.host.world_id(),
            branch_id: self.host.branch_id(),
            world_epoch: self.host.world_epoch(),
            revision: self.revision,
            payload,
        }
    }

    fn send_request(&self, request: SimV2QueryRequest) -> SimV2QueryReply {
        self.host
            .request_v2_query(request)
            .expect("v2 query transport")
    }

    fn send(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryReply {
        let request = self.build_request(payload);
        self.send_request(request)
    }

    fn complete(
        &mut self,
        make: impl FnOnce(SnapshotRefV1) -> SimV2QueryPayloadV1,
    ) -> SimV2QueryResultV1 {
        let snapshot = self.snapshot();
        let payload = make(snapshot);
        let reply = self.send(payload);
        expect_completed(reply)
    }
}

fn expect_completed(reply: SimV2QueryReply) -> SimV2QueryResultV1 {
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    reply.validate().expect("valid reply");
    let message = SimV2QueryMessage::Reply(Box::new(reply.clone()));
    let bytes = message.encode().expect("encode reply message");
    let decoded = SimV2QueryMessage::decode(&bytes).expect("decode reply message");
    assert_eq!(decoded, message);
    if let SimV2QueryReplyBodyV1::Result(result) = &reply.body {
        let result_bytes = result.encode().expect("encode standalone result");
        let decoded_result = SimV2QueryResultV1::decode(&result_bytes).expect("decode result");
        assert_eq!(&decoded_result, result);
    }
    match reply.body {
        SimV2QueryReplyBodyV1::Result(result) => result,
        other => panic!("expected result body, got {other:?}"),
    }
}

fn expect_rejected(reply: SimV2QueryReply, expected: SimErrorCode) -> SimV2ErrorV1 {
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    reply.validate().expect("valid rejected reply");
    match reply.body {
        SimV2QueryReplyBodyV1::Error(error) => {
            match error.code {
                vitagene_protocol::sim_v2::SimV2ErrorCode::Core(code) => assert_eq!(code, expected),
                other => panic!("expected core error {expected:?}, got {other:?}"),
            }
            error
        }
        other => panic!("expected error body, got {other:?}"),
    }
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern genome")
}

fn populated_config() -> SimConfig {
    SimConfig {
        initial_cells: 0,
        max_cells: 64,
        seed: 42,
        ..SimConfig::default()
    }
}

struct PopulatedWorld {
    sim: Simulation,
    steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
    join_b: CellId,
    donor_genome: GenomeId,
}

fn build_populated_world(config: SimConfig) -> PopulatedWorld {
    let mut sim = Simulation::from_asm(config, STEAL_ASM).expect("sim builds");
    let recipient_genome = sim.genomes().iter().next().expect("founder").0;
    let donor_genome = intern_asm(&mut sim, DONOR_ASM);
    let join_genome = intern_asm(&mut sim, JOIN_ASM);
    let steal_cell = sim
        .spawn_cell_at(
            recipient_genome,
            Vec2::new(Fx::from_int(4), Fx::from_int(4)),
        )
        .expect("spawn steal");
    let donor_cell = sim
        .spawn_cell_at(
            donor_genome,
            Vec2::new(Fx::from_raw(5 * 65_536 + 32_768), Fx::from_int(4)),
        )
        .expect("spawn donor");
    let join_a = sim
        .spawn_cell_at(join_genome, Vec2::new(Fx::from_int(12), Fx::from_int(12)))
        .expect("spawn join a");
    let join_b = sim
        .spawn_cell_at(
            join_genome,
            Vec2::new(Fx::from_raw(13 * 65_536 + 32_768), Fx::from_int(12)),
        )
        .expect("spawn join b");
    PopulatedWorld {
        sim,
        steal_cell,
        donor_cell,
        join_a,
        join_b,
        donor_genome,
    }
}

fn full_trace_filter(cell_ids: Vec<u64>) -> TraceFilterV1 {
    TraceFilterV1 {
        cell_ids,
        gene_ids: Vec::new(),
        opcode_mask: None,
        only_faults: false,
        include_registers: true,
        include_memory_writes: true,
        include_intents: true,
    }
}

fn set_snapshot(payload: &mut SimV2QueryPayloadV1, snapshot: SnapshotRefV1) {
    match payload {
        SimV2QueryPayloadV1::GetCellVm(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetField(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetOrganism(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetLineage(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetAnalytics(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetMilestones(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetBranches(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetTraceV2(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetPhenotype(query) => query.snapshot = snapshot,
        SimV2QueryPayloadV1::GetPhenotypeTable(query) => query.snapshot = snapshot,
    }
}

fn all_query_payloads(
    snapshot: SnapshotRefV1,
    subscription: SubscriptionId,
    _steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
) -> Vec<SimV2QueryPayloadV1> {
    vec![
        SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot: snapshot.clone(),
            cell_id: donor_cell.raw(),
        })),
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot: snapshot.clone(),
            range: FieldTileRangeV1 {
                field_id: 1,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 0,
                max_chunk_y: 0,
            },
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot: snapshot.clone(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 256,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot: snapshot.clone(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetAnalytics(Box::new(GetAnalyticsQueryV1 {
            snapshot: snapshot.clone(),
            from_tick: 0,
            to_tick: u64::MAX,
            max_samples: 1024,
        })),
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot: snapshot.clone(),
            include_detector_state: true,
            page: PageRequestV1 {
                limit: 1024,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
            snapshot: snapshot.clone(),
            page: PageRequestV1 {
                limit: 1024,
                cursor: None,
            },
        })),
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        })),
    ]
}

fn run_all_queries(
    harness: &mut Harness,
    subscription: SubscriptionId,
    _steal_cell: CellId,
    donor_cell: CellId,
    join_a: CellId,
) -> Vec<SimV2QueryResultV1> {
    let snapshot = harness.snapshot();
    let payloads = all_query_payloads(snapshot, subscription, _steal_cell, donor_cell, join_a);
    payloads
        .into_iter()
        .map(|payload| expect_completed(harness.send(payload)))
        .collect()
}

#[test]
fn v2_queries_return_canonical_deterministic_results_on_populated_host() {
    let setup = build_populated_world(populated_config());
    let control_setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let donor_genome = setup.donor_genome;
    let mut control = control_setup.sim;
    control.run_ticks(60).unwrap();
    assert!(control.audit().balanced);
    assert!(!control.bonds().is_empty(), "join pair forms a bond");
    assert_eq!(control.counters().hgt_integrations, 1);

    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        1024,
    );
    harness.step(60);
    let before_summary = harness.v1_summary();

    let first = run_all_queries(&mut harness, subscription, steal_cell, donor_cell, join_a);
    let second = run_all_queries(&mut harness, subscription, steal_cell, donor_cell, join_a);
    assert_eq!(
        first, second,
        "v2 queries are deterministic read-only views"
    );
    let after_summary = harness.v1_summary();
    assert_eq!(
        before_summary, after_summary,
        "v2 queries must not mutate state"
    );

    // 0: GetCellVm matches Simulation::vm_state for the live cell.
    let SimV2QueryResultV1::CellVm(cell_vm) = &first[0] else {
        panic!("expected CellVm result");
    };
    let expected_vm = control.vm_state(donor_cell).expect("control vm state");
    assert_eq!(cell_vm.snapshot, harness.snapshot());
    assert_eq!(cell_vm.cell_id, donor_cell.raw());
    assert_eq!(cell_vm.vm_tick, expected_vm.tick);
    assert_eq!(cell_vm.ip, expected_vm.ip);
    assert_eq!(cell_vm.registers, expected_vm.registers.to_vec());
    assert_eq!(cell_vm.memory, expected_vm.memory.to_vec());
    assert_eq!(cell_vm.halted, expected_vm.halted);
    assert_eq!(cell_vm.fuel_q16_16, expected_vm.fuel.max(0) as u32);
    assert_eq!(cell_vm.faults, expected_vm.faults);
    assert_eq!(cell_vm.gene_count, 1);
    assert_eq!(cell_vm.gene_states.len(), 1);
    assert_eq!(
        cell_vm.promoter_reasons,
        vec![SimV2PromoterReason::NoConditions]
    );
    assert_eq!(cell_vm.gene_states, vec![SimV2GeneState::Halted]);
    assert_eq!(cell_vm.epigenome, vec![0x01]);
    assert_eq!(cell_vm.stop_reason, None);
    assert_eq!(cell_vm.active_gene, None);
    assert_eq!(
        cell_vm.flags,
        (if expected_vm.flags.eq { 1 } else { 0 })
            | (if expected_vm.flags.lt { 2 } else { 0 })
            | (if expected_vm.flags.gt { 4 } else { 0 })
    );

    // 1: GetField returns real nutrient tiles (with zero padding outside the
    // 32x32 field grid inside the 64x64 DTO tile) and full metadata catalog.
    let SimV2QueryResultV1::FieldTiles(field) = &first[1] else {
        panic!("expected FieldTiles result");
    };
    assert_eq!(field.field_id, 1);
    assert_eq!(field.layer, 0);
    assert_eq!(field.channel, SimV2FieldChannel::Nutrients);
    assert_eq!(field.scale, SimV2FieldScale::Absolute);
    assert!(!field.derived);
    assert!(field.units.is_some());
    assert_eq!(field.tile_width, 64);
    assert_eq!(field.tile_height, 64);
    assert_eq!(field.catalog.len(), 7);
    assert_eq!(field.tiles.len(), 1);
    let tile = &field.tiles[0];
    assert_eq!((tile.chunk_x, tile.chunk_y), (0, 0));
    assert_eq!(tile.values_q16_16.len(), 4096);
    let nutrients = control.world().fields().current(FieldChannel::Nutrients);
    let width = control.world().width_cells() as usize;
    let height = control.world().height_cells() as usize;
    for ly in 0..64usize {
        for lx in 0..64usize {
            let got = tile.values_q16_16[ly * 64 + lx];
            if lx < width && ly < height {
                let expected = nutrients[ly * width + lx].raw();
                assert_eq!(got, expected, "nutrient tile cell ({lx},{ly})");
            } else {
                assert_eq!(got, 0, "outside world padding ({lx},{ly})");
            }
        }
    }

    // 2: GetOrganism derives the connected component from live bonds.
    let SimV2QueryResultV1::Organism(organism) = &first[2] else {
        panic!("expected Organism result");
    };
    assert_eq!(organism.anchor_cell_id, join_a.raw());
    assert_eq!(organism.organism_id, organism.cell_ids[0]);
    assert_eq!(
        organism.cell_ids,
        vec![
            join_a.raw().min(join_b.raw()),
            join_a.raw().max(join_b.raw())
        ]
    );
    assert_eq!(organism.component_cell_count, 2);
    assert_eq!(organism.next_cursor, None);

    // 3: GetLineage maps the real DAG records + HGT event and mutation.
    let SimV2QueryResultV1::Lineage(lineage) = &first[3] else {
        panic!("expected Lineage result");
    };
    assert_eq!(lineage.nodes.len(), control.lineage().len());
    assert!(
        lineage
            .nodes
            .windows(2)
            .all(|w| w[0].lineage_id < w[1].lineage_id)
    );
    let hgt_record = control
        .lineage()
        .iter()
        .find(|record| record.mutation_kind == vitagene_lineage::MutationKind::HorizontalTransfer)
        .expect("HGT lineage record");
    let recipient_record_id = hgt_record.event_id.raw();
    let donor_record_id = control
        .lineage()
        .record(donor_genome)
        .expect("donor record")
        .event_id
        .raw();
    let hgt_event = lineage
        .events
        .iter()
        .find_map(|event| match &event.payload {
            LineageEventPayloadV1::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                recipient_cell_id,
                genome,
            } => Some((
                *donor_lineage_id,
                *recipient_lineage_id,
                *recipient_cell_id,
                genome.clone(),
            )),
            _ => None,
        })
        .expect("horizontal transfer event");
    assert_eq!(hgt_event.0, donor_record_id);
    assert_eq!(hgt_event.1, recipient_record_id);
    assert_eq!(hgt_event.2, steal_cell.raw());
    let recipient_genome = control.cells().get(steal_cell).unwrap().genome;
    let expected_ref = control
        .genomes()
        .get_bytes(recipient_genome)
        .map(|bytes| GenomeRefV1::new(1, ProtocolGenomeV1::compute_genome_hash(1, bytes)))
        .expect("recipient genome bytes");
    assert_eq!(hgt_event.3, expected_ref);
    let hgt_node = lineage
        .nodes
        .iter()
        .find(|node| node.lineage_id == recipient_record_id)
        .expect("HGT node");
    assert_eq!(hgt_node.parent_lineage_id, Some(1));
    assert_eq!(hgt_node.birth_depth, 1);
    assert_eq!(hgt_node.mutation_count, 1);
    assert!(
        lineage
            .events
            .iter()
            .any(|event| matches!(event.payload, LineageEventPayloadV1::Birth { .. }))
    );
    assert!(
        lineage
            .events
            .iter()
            .any(|event| matches!(event.payload, LineageEventPayloadV1::Mutation { .. }))
    );

    // 4: GetAnalytics returns the real 1 Hz metric row and latest field totals.
    let SimV2QueryResultV1::Analytics(analytics) = &first[4] else {
        panic!("expected Analytics result");
    };
    let expected_row = control.metrics().last().copied().expect("metric row");
    let sample = analytics
        .samples
        .iter()
        .find(|sample| sample.tick == 60)
        .expect("tick 60 analytics sample");
    assert_eq!(sample.cell_count, expected_row.cell_count);
    assert_eq!(sample.organism_count, expected_row.organism_count);
    assert_eq!(sample.unique_genomes, expected_row.unique_genomes);
    assert_eq!(sample.max_birth_depth, expected_row.max_birth_depth);
    assert_eq!(
        sample.median_birth_depth_x2,
        expected_row.median_birth_depth_x2
    );
    assert_eq!(
        sample.mean_energy_q16_16,
        expected_row.mean_energy.map(|value| value.to_raw())
    );
    assert_eq!(sample.field_totals.len(), FieldChannel::COUNT);
    for (total, channel) in sample.field_totals.iter().zip(FieldChannel::ALL) {
        assert_eq!(total.field_id, channel.index() as u16);
        let expected = control
            .world()
            .field_total_raw(channel)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        assert_eq!(total.total_q16_16, expected);
    }
    assert!(!analytics.truncated);

    // 5: GetMilestones exposes canonical derived detector state.
    let SimV2QueryResultV1::Milestones(milestones) = &first[5] else {
        panic!("expected Milestones result");
    };
    let state = milestones
        .detector_state
        .as_ref()
        .expect("detector state requested");
    assert_eq!(state.schema_version, 1);
    assert_eq!(state.crash.samples.len(), 1);
    assert_eq!(state.crash.samples[0].tick, 60);
    assert_eq!(state.crash.samples[0].population, 4);
    assert!(state.crash.armed);
    assert!(state.extinction.seen_life);
    assert_eq!(state.extinction.last_nonzero_population, 4);
    assert_eq!(state.generation.overall_high_water_q16_16, Some(0));
    assert_eq!(state.generation.overall_high_water_x2, Some(0));
    assert_eq!(state.generation.next_generation_threshold, 100);
    // Three founding genomes, with both joiners sharing their lineage.
    assert_eq!(state.generation.per_lineage_high_water.len(), 3);
    assert_eq!(
        state.generation.per_lineage_high_water[0].high_water_q16_16,
        0
    );
    assert_eq!(
        state.generation.per_lineage_next_threshold[0].threshold,
        100
    );
    assert!(state.cooldowns.is_empty());
    assert!(state.emitted_counts.is_empty());

    // 6: GetBranches returns real world metadata and current branch view.
    let SimV2QueryResultV1::Branches(branches) = &first[6] else {
        panic!("expected Branches result");
    };
    assert_eq!(branches.world.world_id, harness.host.world_id());
    assert_eq!(branches.world.seed, 42);
    assert_eq!(branches.world.tick_rate_hz, 60);
    assert_eq!(branches.world.chunk_size, 16);
    assert_eq!(branches.world.width_chunks, control.world().chunks_x());
    assert_eq!(branches.world.height_chunks, control.world().chunks_y());
    assert_eq!(branches.world.topology, SimV2Topology::Toroidal);
    assert_eq!(branches.world.scenario_id, "default");
    assert_eq!(branches.world.isa_version, 1);
    assert_eq!(
        branches.world.ruleset_version,
        crate::Ruleset::Ecology as u32
    );
    assert!(!branches.world.determinism_profile.is_empty());
    assert_eq!(branches.current_branch_id, harness.host.branch_id());
    assert_eq!(branches.branches.len(), 1);
    assert_eq!(branches.branches[0].branch_id, harness.host.branch_id());
    assert_eq!(branches.branches[0].branch_name, "main");
    assert!(branches.branches[0].is_current);
    assert_eq!(branches.branches[0].parent_branch_id, None);

    // 7: GetTraceV2 maps captured VIT-44 data into v2 fields.
    let SimV2QueryResultV1::TraceV2(trace) = &first[7] else {
        panic!("expected TraceV2 result");
    };
    assert_eq!(trace.subscription_id, subscription);
    assert_eq!(trace.world_epoch, harness.host.world_epoch());
    assert_eq!(trace.branch_id, harness.host.branch_id());
    assert_eq!(trace.capacity, 1024);
    assert!(!trace.entries.is_empty());
    assert!(
        trace
            .entries
            .windows(2)
            .all(|w| w[0].sequence < w[1].sequence)
    );
    let load = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 0)
        .expect("STEAL LOAD trace entry");
    assert_eq!(load.ip_after, 1);
    assert_eq!(load.budget_before, 32);
    assert_eq!(load.budget_after, 31);
    assert_eq!(load.promoter_reason, SimV2PromoterReason::NoConditions);
    assert_eq!(load.intent, None);
    let exchange = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 1)
        .expect("STEAL EXCHANGE trace entry");
    assert_eq!(exchange.ip_after, 2);
    assert_eq!(exchange.budget_before, 31);
    assert_eq!(exchange.budget_after, 30);
    assert_eq!(exchange.promoter_reason, SimV2PromoterReason::NoConditions);
    assert_eq!(exchange.hit_count, 1);
    assert!(matches!(
        exchange.intent,
        Some(ActionIntentPayloadV1::Exchange { partner: 0 })
    ));
    let integrate = trace
        .entries
        .iter()
        .find(|entry| entry.cell_id == steal_cell.raw() && entry.ip_before == 2)
        .expect("INTEGRATE trace entry");
    assert_eq!(integrate.ip_after, 3);
    assert_eq!(integrate.budget_before, 30);
    assert_eq!(integrate.budget_after, 29);
    assert!(matches!(
        integrate.intent,
        Some(ActionIntentPayloadV1::Integrate { locus: 1 })
    ));
    let donor_entries: Vec<&TraceEntryV2> = trace
        .entries
        .iter()
        .filter(|entry| entry.cell_id == donor_cell.raw())
        .collect();
    assert!(donor_entries.len() >= 2);
    assert_eq!(donor_entries[0].hit_count, 1);
    assert_eq!(donor_entries[1].hit_count, 2);
    assert_eq!(
        donor_entries.last().unwrap().hit_count as usize,
        donor_entries.len()
    );
    assert_eq!(donor_entries[0].intent, None);
    assert_eq!(
        donor_entries[0].promoter_reason,
        SimV2PromoterReason::NoConditions
    );
    assert_eq!(donor_entries[0].budget_before, 32);
    assert_eq!(donor_entries[0].budget_after, 31);
    assert!(!trace.entries.iter().any(|entry| entry.fault.is_some()));
}

#[test]
fn v2_query_request_validation_limits_cursors_and_staleness_errors() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![steal_cell.raw(), donor_cell.raw()]),
        64,
    );
    harness.step(4);
    let old_snapshot = harness.snapshot();

    // Invalid request payloads (DTO validation) -> typed InvalidPayload.
    let invalid_analytics = GetAnalyticsQueryV1 {
        snapshot: harness.snapshot(),
        from_tick: 0,
        to_tick: 10,
        max_samples: 0,
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetAnalytics(Box::new(
        invalid_analytics,
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    let invalid_field = GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 16,
            max_chunk_y: 16,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: None,
        },
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(invalid_field)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    let invalid_page = GetOrganismQueryV1 {
        snapshot: harness.snapshot(),
        anchor_cell_id: join_a.raw(),
        page: PageRequestV1 {
            limit: 0,
            cursor: None,
        },
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(invalid_page)));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Domain not-found errors.
    let reply = harness.send(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: 9999,
    })));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: 9999,
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 99,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 0,
            max_chunk_y: 0,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: None,
        },
    })));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: SubscriptionId(9999),
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);

    // Malformed cursors are typed InvalidPayload.
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 16,
                cursor: Some(vec![1, 2, 3]),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 16,
                cursor: Some(vec![0; 60]),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Stale snapshot/revision/epoch and unknown world errors.
    let stale_snapshot = old_snapshot.clone();
    harness.step(2);
    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: stale_snapshot,
        cell_id: donor_cell.raw(),
    }));
    let request = harness.build_request(payload);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let mut request = harness.build_request(payload);
    request.revision = harness.revision.saturating_sub(1);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::RevisionConflict);

    let mut stale_epoch_payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let alt_branch = BranchId::from_bytes([0x5A; 16]);
    let mut alt_snapshot = harness.snapshot();
    alt_snapshot.branch_id = alt_branch;
    set_snapshot(&mut stale_epoch_payload, alt_snapshot);
    let mut stale_epoch_request = harness.build_request(stale_epoch_payload);
    stale_epoch_request.branch_id = alt_branch;
    let reply = harness.send_request(stale_epoch_request);
    expect_rejected(reply, SimErrorCode::StaleEpoch);

    let payload = SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: harness.snapshot(),
        cell_id: donor_cell.raw(),
    }));
    let mut request = harness.build_request(payload);
    request.world_id = WorldId::from_bytes([0xAB; 16]);
    let reply = harness.send_request(request);
    expect_rejected(reply, SimErrorCode::NotFound);

    // Token-bearing snapshots are not issued by this host -> stale.
    let token_snapshot = SnapshotRefV1 {
        snapshot_token: Some(vec![1, 2, 3]),
        ..harness.snapshot()
    };
    let reply = harness.send(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
        snapshot: token_snapshot,
        cell_id: donor_cell.raw(),
    })));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Organism paging (limit 1), cursor filter/staleness and tamper checks.
    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot,
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Organism(page1) = page1 else {
        panic!("expected Organism page");
    };
    assert_eq!(page1.cell_ids, vec![join_a.raw().min(join_b.raw())]);
    let cursor = page1.next_cursor.expect("more component cells");
    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetOrganism(Box::new(GetOrganismQueryV1 {
            snapshot,
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::Organism(page2) = page2 else {
        panic!("expected Organism page2");
    };
    assert_eq!(page2.cell_ids, vec![join_a.raw().max(join_b.raw())]);
    assert_eq!(page2.next_cursor, None);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_b.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
    let mut tampered = cursor.clone();
    tampered[0] ^= 0xFF;
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(tampered),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let old_cursor = cursor.clone();
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetOrganism(Box::new(
        GetOrganismQueryV1 {
            snapshot: harness.snapshot(),
            anchor_cell_id: join_a.raw(),
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(old_cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Same request_id with different payload after a cached success.
    let payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
        snapshot: harness.snapshot(),
        page: PageRequestV1 {
            limit: 16,
            cursor: None,
        },
    }));
    let request = harness.build_request(payload);
    let reply = harness.send_request(request.clone());
    expect_completed(reply);
    let mut conflicting = request.clone();
    conflicting.payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
        snapshot: harness.snapshot(),
        page: PageRequestV1 {
            limit: 4,
            cursor: None,
        },
    }));
    let reply = harness.send_request(conflicting);
    expect_rejected(reply, SimErrorCode::RequestIdConflict);
}

#[test]
fn field_pagination_uses_documented_tile_mapping_and_stale_cursors() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 4,
        seed: 7,
        world: WorldConfig::new(128, 128, Fx::ONE).with_chunk_size(64),
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).expect("big sim");
    let mut harness = Harness::from_sim(sim);

    let mut collected = Vec::new();
    let mut cursor = None;
    loop {
        let page = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
                snapshot,
                range: FieldTileRangeV1 {
                    field_id: 0,
                    layer: 0,
                    min_chunk_x: 0,
                    min_chunk_y: 0,
                    max_chunk_x: 1,
                    max_chunk_y: 1,
                },
                page: PageRequestV1 {
                    limit: 1,
                    cursor: cursor.clone(),
                },
            }))
        });
        let SimV2QueryResultV1::FieldTiles(page) = page else {
            panic!("expected FieldTiles");
        };
        assert_eq!(page.tiles.len(), 1);
        let tile = &page.tiles[0];
        assert_eq!(tile.values_q16_16.len(), 4096);
        // Uniform default light is 65536 raw everywhere inside the 128x128 grid.
        assert!(tile.values_q16_16.iter().all(|value| *value == 65_536));
        assert_eq!(page.range_min_q16_16, 65_536);
        assert_eq!(page.range_max_q16_16, 65_536);
        collected.push((tile.chunk_x, tile.chunk_y));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(collected, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);

    // All four tiles in one page are canonically sorted by (chunk_x, chunk_y).
    let all = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 10,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(all) = all else {
        panic!("expected FieldTiles");
    };
    let coords: Vec<(i32, i32)> = all
        .tiles
        .iter()
        .map(|tile| (tile.chunk_x, tile.chunk_y))
        .collect();
    assert_eq!(coords, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);

    // Cursor bound to its field range; truncated/tampered cursor invalid.
    let first_page = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 0,
                min_chunk_y: 0,
                max_chunk_x: 1,
                max_chunk_y: 1,
            },
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(first_page) = first_page else {
        panic!("expected FieldTiles");
    };
    let valid_cursor = first_page.next_cursor.expect("cursor");
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 0,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor.clone()),
        },
    })));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 1,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor[..20].to_vec()),
        },
    })));
    expect_rejected(reply, SimErrorCode::InvalidPayload);

    // Out-of-world range is honest empty (no tiles, no next cursor).
    let empty = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range: FieldTileRangeV1 {
                field_id: 0,
                layer: 0,
                min_chunk_x: 5,
                min_chunk_y: 5,
                max_chunk_x: 5,
                max_chunk_y: 5,
            },
            page: PageRequestV1 {
                limit: 4,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::FieldTiles(empty) = empty else {
        panic!("expected FieldTiles");
    };
    assert!(empty.tiles.is_empty());
    assert!(empty.catalog.len() == 7);

    // Stale cursor against a newer snapshot -> StaleSnapshot.
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
        snapshot: harness.snapshot(),
        range: FieldTileRangeV1 {
            field_id: 0,
            layer: 0,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: 1,
            max_chunk_y: 1,
        },
        page: PageRequestV1 {
            limit: 1,
            cursor: Some(valid_cursor),
        },
    })));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
}

#[test]
fn lineage_pagination_and_filter_are_deterministic() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let _subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        256,
    );
    harness.step(4);

    let full = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(full) = full else {
        panic!("expected Lineage");
    };
    assert!(full.nodes.len() >= 4);
    assert!(!full.events.is_empty());

    let mut nodes = Vec::new();
    let mut events = Vec::new();
    let mut cursor = None;
    loop {
        let page = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
                snapshot,
                start_lineage_id: None,
                include_events: true,
                page: PageRequestV1 {
                    limit: 1,
                    cursor: cursor.clone(),
                },
            }))
        });
        let SimV2QueryResultV1::Lineage(page) = page else {
            panic!("expected Lineage page");
        };
        nodes.extend(page.nodes);
        events.extend(page.events);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(nodes, full.nodes);
    assert_eq!(events, full.events);

    let first_node_id = full.nodes[0].lineage_id;
    let filtered = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: Some(first_node_id + 1),
            include_events: false,
            page: PageRequestV1 {
                limit: 4096,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(filtered) = filtered else {
        panic!("expected filtered Lineage");
    };
    assert!(filtered.events.is_empty());
    assert!(
        filtered
            .nodes
            .iter()
            .all(|node| node.lineage_id > first_node_id)
    );

    // Tampered cursor -> InvalidPayload; cursor after step -> StaleSnapshot.
    let first_page = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot,
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Lineage(first_page) = first_page else {
        panic!("expected Lineage");
    };
    let cursor = first_page.next_cursor.expect("more lineage entries");
    let mut bad_cursor = cursor.clone();
    bad_cursor.push(0);
    let reply = harness.send(SimV2QueryPayloadV1::GetLineage(Box::new(
        GetLineageQueryV1 {
            snapshot: harness.snapshot(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(bad_cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetLineage(Box::new(
        GetLineageQueryV1 {
            snapshot: harness.snapshot(),
            start_lineage_id: None,
            include_events: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
}

#[test]
fn milestones_map_events_and_canonical_detector_state_with_pagination() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            max_cells: 4,
            seed: 42,
            ..SimConfig::default()
        },
        G0_PHOTOTROPH_ASM,
    )
    .expect("sim");
    sim.tick = Tick(3660);
    sim.metrics.clear();
    for sample in 1..=60u64 {
        let mut row = MetricRow {
            tick: Tick(sample * 60),
            cell_count: 20,
            organism_count: 1,
            unique_genomes: 1,
            ..Default::default()
        };
        if sample == 1 {
            row.median_birth_depth = Some(Fx::from_int(150));
            row.median_birth_depth_x2 = Some(300);
            row.max_birth_depth = Some(150);
        }
        sim.metrics.push_row(row);
    }
    let extinct_row = MetricRow {
        tick: Tick(3660),
        ..Default::default()
    };
    sim.metrics.push_row(extinct_row);

    let mut harness = Harness::from_sim(sim);
    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot,
            include_detector_state: true,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::Milestones(page1) = page1 else {
        panic!("expected Milestones");
    };
    assert_eq!(page1.events.len(), 1);
    assert_eq!(page1.events[0].tick, 60);
    assert_eq!(page1.events[0].sequence, 1);
    assert!(matches!(
        page1.events[0].reasons.as_slice(),
        [MilestoneReasonV1::GenerationThreshold {
            threshold: 100,
            median_birth_depth_q16_16,
            lineage_id: None,
        }] if *median_birth_depth_q16_16 == Fx::from_int(150).to_raw()
    ));
    assert_eq!(page1.events[0].metrics.population, 20);
    assert_eq!(page1.events[0].metrics.generation_threshold, Some(100));
    let cursor = page1.next_cursor.expect("second milestone page");
    let state = page1.detector_state.as_ref().expect("state");
    assert_eq!(state.crash.samples.len(), 60);
    assert!(!state.crash.armed);
    assert_eq!(state.crash.saved_baseline, Some(20));
    assert_eq!(state.crash.last_trigger_tick, Some(3660));
    assert_eq!(state.crash.cooldown_until_tick, Some(7260));
    assert_eq!(state.crash.highest_population, 20);
    assert!(state.extinction.seen_life);
    assert!(state.extinction.emitted);
    assert_eq!(state.extinction.last_nonzero_population, 20);
    assert!(!state.extinction.previous_positive);
    assert_eq!(state.generation.highest_threshold_emitted, 100);
    assert_eq!(state.generation.overall_high_water_x2, Some(300));
    assert_eq!(state.cooldowns.len(), 3);
    assert_eq!(state.emitted_counts.len(), 3);

    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetMilestones(Box::new(GetMilestonesQueryV1 {
            snapshot,
            include_detector_state: false,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::Milestones(page2) = page2 else {
        panic!("expected Milestones page2");
    };
    assert_eq!(page2.events.len(), 1);
    assert_eq!(page2.events[0].tick, 3660);
    assert_eq!(page2.events[0].sequence, 2);
    assert_eq!(page2.events[0].reasons.len(), 2);
    assert!(matches!(
        page2.events[0].reasons[0],
        MilestoneReasonV1::PopulationCrash {
            baseline: 20,
            population: 0,
            drop_percent: 100,
        }
    ));
    assert!(matches!(
        page2.events[0].reasons[1],
        MilestoneReasonV1::Extinction {
            last_population: 20
        }
    ));
    assert_eq!(page2.next_cursor, None);
    assert!(page2.detector_state.is_none());

    let reply = harness.send(SimV2QueryPayloadV1::GetMilestones(Box::new(
        GetMilestonesQueryV1 {
            snapshot: harness.snapshot(),
            include_detector_state: false,
            page: PageRequestV1 {
                limit: 1,
                cursor: Some(cursor[..10].to_vec()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
}

#[test]
fn trace_v2_pagination_dropped_count_and_honest_gaps() {
    let setup = build_populated_world(populated_config());
    let steal_cell = setup.steal_cell;
    let donor_cell = setup.donor_cell;
    let join_a = setup.join_a;
    let join_b = setup.join_b;
    let mut harness = Harness::from_sim(setup.sim);
    let subscription = harness.subscribe_trace(
        full_trace_filter(vec![
            steal_cell.raw(),
            donor_cell.raw(),
            join_a.raw(),
            join_b.raw(),
        ]),
        8,
    );
    harness.step(60);

    let page1 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(page1) = page1 else {
        panic!("expected TraceV2");
    };
    assert_eq!(page1.entries.len(), 2);
    assert!(page1.capacity == 8);
    assert!(page1.dropped_count > 0);
    let cursor = page1.next_cursor.expect("more trace entries");
    let page2 = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor.clone()),
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(page2) = page2 else {
        panic!("expected TraceV2 page2");
    };
    assert_eq!(page2.entries.len(), 2);
    assert!(page2.entries[0].sequence > page1.entries[1].sequence);
    assert_eq!(page2.dropped_count, page1.dropped_count);

    let mut tampered = cursor.clone();
    tampered[0] = 0;
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(tampered),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::InvalidPayload);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: SubscriptionId(subscription.as_u64() + 1),
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor.clone()),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    harness.step(1);
    let reply = harness.send(SimV2QueryPayloadV1::GetTraceV2(Box::new(
        GetTraceV2QueryV1 {
            snapshot: harness.snapshot(),
            subscription_id: subscription,
            page: PageRequestV1 {
                limit: 2,
                cursor: Some(cursor),
            },
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // Filter with include_intents=false: v2 entry keeps genuine capture fields
    // but reports intent=None instead of inventing payloads.
    let filtered_sub = harness.subscribe_trace(
        TraceFilterV1 {
            cell_ids: vec![donor_cell.raw()],
            gene_ids: Vec::new(),
            opcode_mask: None,
            only_faults: false,
            include_registers: false,
            include_memory_writes: false,
            include_intents: false,
        },
        16,
    );
    harness.step(2);
    let trace = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetTraceV2(Box::new(GetTraceV2QueryV1 {
            snapshot,
            subscription_id: filtered_sub,
            page: PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        }))
    });
    let SimV2QueryResultV1::TraceV2(trace) = trace else {
        panic!("expected TraceV2");
    };
    assert!(!trace.entries.is_empty());
    assert!(trace.entries.iter().all(|entry| entry.intent.is_none()));
    assert!(
        trace
            .entries
            .iter()
            .all(|entry| entry.register_deltas.is_empty())
    );
    assert!(
        trace
            .entries
            .iter()
            .all(|entry| entry.memory_deltas.is_empty())
    );
    assert!(
        trace
            .entries
            .iter()
            .any(|entry| entry.budget_before == 32 && entry.budget_after == 31)
    );
}

#[test]
fn v2_query_message_and_byte_dispatch_reject_malformed_and_reply_inputs() {
    let setup = build_populated_world(populated_config());
    let donor_cell = setup.donor_cell;
    let mut harness = Harness::from_sim(setup.sim);
    let snapshot = harness.snapshot();
    let request =
        harness.build_request(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot,
            cell_id: donor_cell.raw(),
        })));
    let message = SimV2QueryMessage::Request(Box::new(request));
    let bytes = message.encode().expect("encode request");
    let reply_bytes = harness
        .host
        .request_v2_query_bytes(&bytes)
        .expect("valid frame reply");
    let reply_message = SimV2QueryMessage::decode(&reply_bytes).expect("decode reply frame");
    let SimV2QueryMessage::Reply(reply) = reply_message else {
        panic!("expected reply message");
    };
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    reply.validate().expect("valid reply");
    let _ = expect_completed(*reply);

    // Passing a Reply back as a request is rejected as a typed argument error.
    let reply_frame = SimV2QueryMessage::Reply(Box::new(harness.v2_query_reply_for_test()));
    let error = harness
        .host
        .request_v2_query_message(reply_frame)
        .expect_err("reply input rejected");
    assert_eq!(error.code, SimErrorCode::InvalidArgument);

    // Malformed/truncated bytes and unknown query IDs are typed codec errors
    // surfaced as InvalidPayload by the host byte helper.
    let truncated = &bytes[..bytes.len() - 1];
    let error = harness
        .host
        .request_v2_query_bytes(truncated)
        .expect_err("truncated frame rejected");
    assert_eq!(error.code, SimErrorCode::InvalidPayload);
    // Build a frame with a reserved/unknown query_id (0x400B).
    let mut unknown_query = Vec::new();
    unknown_query.extend_from_slice(&0x0203u16.to_le_bytes());
    unknown_query.extend_from_slice(&1u16.to_le_bytes());
    // Valid fixed request prefix with query_id 0x400B (reserved/unknown).
    unknown_query.extend_from_slice(&2u16.to_le_bytes());
    unknown_query.extend_from_slice(&1u16.to_le_bytes());
    unknown_query.extend_from_slice(&[0u8; 32]); // request/session ids
    unknown_query.extend_from_slice(harness.host.world_id().as_bytes());
    unknown_query.extend_from_slice(harness.host.branch_id().as_bytes());
    unknown_query.extend_from_slice(&harness.host.world_epoch().to_le_bytes());
    unknown_query.extend_from_slice(&harness.revision.to_le_bytes());
    unknown_query.extend_from_slice(&0x400Bu16.to_le_bytes());
    let error = harness
        .host
        .request_v2_query_bytes(&unknown_query)
        .expect_err("unknown query id rejected");
    assert_eq!(error.code, SimErrorCode::InvalidPayload);
}

fn asm_with_phenotype_cassette(
    phenotype: &vitagene_genome::PhenotypeV1,
    gene_name: &str,
) -> String {
    let cassette = phenotype.encode_cassette();
    let mut hex = String::with_capacity(cassette.len() * 2);
    for byte in cassette {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("NONCODING {hex}\nGENE {gene_name}\n    HALT\nEND\n")
}

fn genome_ref_for_id(sim: &Simulation, id: GenomeId) -> GenomeRefV1 {
    let bytes = sim.genomes().get_bytes(id).expect("genome bytes");
    GenomeRefV1::new(1, ProtocolGenomeV1::compute_genome_hash(1, bytes))
}

#[test]
fn v2_phenotype_queries_cover_genome_cell_table_frame_and_errors() {
    let custom = vitagene_genome::PhenotypeV1 {
        pigment_warm: 42_000,
        pigment_cool: 12_345,
        pigment_dark: 5_000,
        pigment_sat: 50_000,
        wall_thickness: 32_768,
        wall_waviness: 12_000,
        shape_class: 2,
        shape_param: 21_845,
    };
    let mut sim = Simulation::from_asm(
        populated_config(),
        &asm_with_phenotype_cassette(&custom, "Pigment"),
    )
    .expect("sim builds");
    let founder = sim.genomes().iter().next().expect("founder").0;
    let neutral_id = intern_asm(&mut sim, "GENE Neutral\n    HALT\nEND\n");
    let pig_cell = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(4), Fx::from_int(4)))
        .expect("spawn pigment 1");
    let pig_cell2 = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(8), Fx::from_int(4)))
        .expect("spawn pigment 2");
    let neutral_cell = sim
        .spawn_cell_at(neutral_id, Vec2::new(Fx::from_int(4), Fx::from_int(10)))
        .expect("spawn neutral");
    let founder_ref = genome_ref_for_id(&sim, founder);
    let neutral_ref = genome_ref_for_id(&sim, neutral_id);
    let frame = sim
        .snapshot_frame(
            1,
            crate::host::HOST_WORLD_ID,
            crate::host::HOST_BRANCH_ID,
            0,
        )
        .expect("frame");
    let expected_custom = crate::visual_phenotype(&custom);
    let expected_neutral = crate::visual_phenotype(&vitagene_genome::PhenotypeV1::default());

    let mut harness = Harness::from_sim(sim);
    let hash_before = harness.host.state_hash().unwrap();
    let summary_before = harness.v1_summary();

    // GetPhenotype by GenomeRefV1 (valid PHN1).
    let by_genome = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
            snapshot,
            target: PhenotypeTargetV1::Genome(founder_ref.clone()),
        }))
    });
    let SimV2QueryResultV1::Phenotype(view) = by_genome else {
        panic!("expected Phenotype result");
    };
    assert_eq!(view.snapshot, harness.snapshot());
    assert_eq!(view.genome, founder_ref);
    assert_eq!(view.cell_id, None);
    assert!(view.cassette_present);
    assert_eq!(view.phenotype, expected_custom);
    assert_eq!(view.phenotype.palette_version, 1);
    assert_eq!(view.phenotype.wall_thickness_q16, 32_768);
    assert_eq!(view.phenotype.wall_waviness_q16, 12_000);
    assert_eq!(view.phenotype.shape_class, 2);
    assert_eq!(view.phenotype.shape_param_q16, 21_845);
    assert_eq!(view.phenotype.phenotype_digest, custom.phenotype_digest());

    // Genome without PHN1: neutral default, honestly flagged.
    let neutral = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
            snapshot,
            target: PhenotypeTargetV1::Genome(neutral_ref.clone()),
        }))
    });
    let SimV2QueryResultV1::Phenotype(neutral_view) = neutral else {
        panic!("expected Phenotype result");
    };
    assert_eq!(neutral_view.genome, neutral_ref);
    assert!(!neutral_view.cassette_present);
    assert_eq!(neutral_view.phenotype, expected_neutral);
    assert_eq!(
        neutral_view.phenotype.phenotype_digest,
        vitagene_genome::PhenotypeV1::default().phenotype_digest()
    );

    // Legacy v1 GetCell field stays layout-compatible: phenotype_q16_16 is
    // the derived PHN1 wall_thickness locus (0 for the neutral default).
    for (cell_id, expected_scalar) in [
        (pig_cell.raw(), expected_custom.wall_thickness_q16),
        (neutral_cell.raw(), 0),
    ] {
        let request = SimRequestV1::query(
            harness.next_id(),
            harness.session,
            harness.host.world_id(),
            harness.host.branch_id(),
            harness.host.world_epoch(),
            harness.revision,
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: harness.snapshot(),
                cell_id,
            }),
        );
        let reply = harness.host.request(request).expect("GetCell reply");
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        let SimReplyBodyV1::Result(SimReplyResultV1::Cell(details)) = reply.body else {
            panic!("expected Cell details");
        };
        assert_eq!(details.phenotype_q16_16, expected_scalar);
    }

    // GetPhenotype by live cell resolves its genome and phenotype.
    for (cell_id, genome, cassette_present, expected) in [
        (pig_cell, &founder_ref, true, expected_custom),
        (pig_cell2, &founder_ref, true, expected_custom),
        (neutral_cell, &neutral_ref, false, expected_neutral),
    ] {
        let by_cell = harness.complete(|snapshot| {
            SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 {
                snapshot,
                target: PhenotypeTargetV1::Cell {
                    cell_id: cell_id.raw(),
                },
            }))
        });
        let SimV2QueryResultV1::Phenotype(view) = by_cell else {
            panic!("expected Phenotype result");
        };
        assert_eq!(view.cell_id, Some(cell_id.raw()));
        assert_eq!(&view.genome, genome);
        assert_eq!(view.cassette_present, cassette_present);
        assert_eq!(view.phenotype, expected);
    }

    // Unknown genome / cell and stale snapshot are typed errors.
    let unknown_genome = GenomeRefV1::new(1, vitagene_protocol::Digest::from_bytes([0xEE; 32]));
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: harness.snapshot(),
            target: PhenotypeTargetV1::Genome(unknown_genome),
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: harness.snapshot(),
            target: PhenotypeTargetV1::Cell { cell_id: 999_999 },
        },
    )));
    expect_rejected(reply, SimErrorCode::NotFound);
    let mut stale = harness.snapshot();
    stale.tick += 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotype(Box::new(
        GetPhenotypeQueryV1 {
            snapshot: stale,
            target: PhenotypeTargetV1::Genome(founder_ref.clone()),
        },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);
    let mut stale = harness.snapshot();
    stale.revision += 1;
    let reply = harness.send(SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(
        GetPhenotypeTableQueryV1 { snapshot: stale },
    )));
    expect_rejected(reply, SimErrorCode::StaleSnapshot);

    // GetPhenotypeTable covers every live cell with compact dense slots and
    // matches the v1 frame's phenotype_color_index for each cell.
    let table_result = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot }))
    });
    let SimV2QueryResultV1::PhenotypeTable(table) = table_result else {
        panic!("expected PhenotypeTable result");
    };
    table.validate().expect("valid table");
    assert_eq!(table.snapshot, harness.snapshot());
    assert_eq!(table.schema_version, 1);
    assert_eq!(table.palette_version, 1);
    assert_eq!(table.genomes.len(), 2);
    assert_eq!(table.palette.len(), 2);
    assert_eq!(table.cells.len(), frame.cells.len());
    let frame_ids: Vec<u64> = frame.cells.iter().map(|cell| cell.cell_id).collect();
    let table_ids: Vec<u64> = table.cells.iter().map(|cell| cell.cell_id).collect();
    assert_eq!(table_ids, frame_ids);
    assert!(
        table.palette.windows(2).all(|pair| {
            pair[0].phenotype.phenotype_digest < pair[1].phenotype.phenotype_digest
        })
    );
    assert!(table.genomes.windows(2).all(|pair| (
        pair[0].genome.isa_version,
        pair[0].genome.digest
    ) < (
        pair[1].genome.isa_version,
        pair[1].genome.digest
    )));
    for (cell_slot, frame_cell) in table.cells.iter().zip(&frame.cells) {
        assert_eq!(cell_slot.cell_id, frame_cell.cell_id);
        let genome_slot = &table.genomes[cell_slot.genome_slot as usize];
        let palette_slot = &table.palette[cell_slot.phenotype_slot as usize];
        assert_eq!(palette_slot.slot, cell_slot.phenotype_slot);
        assert_eq!(frame_cell.phenotype_color_index, palette_slot.color_index);
        assert_eq!(
            palette_slot.color_index,
            visual_phenotype_color_index(palette_slot.phenotype.rgb8)
        );
        assert_eq!(
            palette_slot.phenotype.color_index(),
            palette_slot.color_index
        );
        let is_pigment =
            cell_slot.cell_id == pig_cell.raw() || cell_slot.cell_id == pig_cell2.raw();
        let expected_genome = if is_pigment {
            &founder_ref
        } else {
            &neutral_ref
        };
        let expected_phenotype = if is_pigment {
            expected_custom
        } else {
            expected_neutral
        };
        assert_eq!(&genome_slot.genome, expected_genome);
        assert_eq!(palette_slot.phenotype, expected_phenotype);
    }

    // Deterministic repeat and zero world mutation.
    let table_again = harness.complete(|snapshot| {
        SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot }))
    });
    let SimV2QueryResultV1::PhenotypeTable(table_again) = table_again else {
        panic!("expected PhenotypeTable result");
    };
    assert_eq!(table_again, table);
    assert_eq!(harness.v1_summary(), summary_before);
    assert_eq!(harness.host.state_hash().unwrap(), hash_before);
}

#[test]
fn v2_phenotype_queries_respect_query_work_budget() {
    let sim = crate::host::default_genesis_simulation().expect("sim builds");
    let limits = crate::host::HostLimits {
        query_work_budget: 1,
        ..crate::host::HostLimits::default()
    };
    let host = SimHost::spawn_with_limits(
        sim,
        crate::host::HOST_WORLD_ID,
        crate::host::HOST_BRANCH_ID,
        crate::host::HOST_WORLD_EPOCH,
        limits,
    )
    .expect("host spawns");
    let snapshot = SnapshotRefV1 {
        world_epoch: host.world_epoch(),
        branch_id: host.branch_id(),
        tick: 0,
        revision: 0,
        snapshot_token: None,
    };
    let request = SimV2QueryRequest {
        protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
        request_id: 1,
        session_id: SESSION,
        world_id: host.world_id(),
        branch_id: host.branch_id(),
        world_epoch: host.world_epoch(),
        revision: 0,
        payload: SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 {
            snapshot,
        })),
    };
    let reply = host.request_v2_query(request).expect("reply");
    expect_rejected(reply, SimErrorCode::QuotaExceeded);
}

impl Harness {
    fn v2_query_reply_for_test(&mut self) -> SimV2QueryReply {
        let snapshot = self.snapshot();
        let payload = SimV2QueryPayloadV1::GetBranches(Box::new(GetBranchesQueryV1 {
            snapshot,
            page: PageRequestV1 {
                limit: 1,
                cursor: None,
            },
        }));
        let request = self.build_request(payload);
        let reply = self.send_request(request);
        assert_eq!(reply.status, SimStatus::Completed);
        reply
    }
}

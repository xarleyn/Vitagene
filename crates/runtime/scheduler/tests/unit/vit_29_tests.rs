//! VIT-29 host support tests: v2.3 energy ledger query, schema-v2 mutation
//! event emission and additive MemoryWrite breakpoint watchpoint.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::LifecycleState;
use vitagene_core::Tick;
use vitagene_evolution::OffspringConfig;
use vitagene_genome::{MutationKind, MutatorLocus, assemble};
use vitagene_protocol::sim::{
    BreakpointSpecV1, MutationEventV2, MutationKindV2, SIM_EVENT_SCHEMA_VERSION_V2,
    SetBreakpointCommandV1, SimCommandV1, SimErrorCode, SimEventPayloadV1, SimReplyBodyV1,
    SimReplyResultV1, SimReplyV1, SimRequestV1, SimStatus, SnapshotRefV1, StepCommandV1,
    StepResultV1, StepStopReasonV1,
};
use vitagene_protocol::sim_v2_queries::*;

const SESSION: u128 = 0x5651_0029;
const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";
const WRITE_ASM: &str =
    "GENE Write\n    LOAD R0, #1\n    LOAD R1, #0\n    STORE R0, [R1 + 5]\n    HALT\nEND\n";

struct HostState {
    host: SimHost,
    tick: u64,
    revision: u64,
    next_id: u128,
}

impl HostState {
    fn spawn(sim: Simulation) -> Self {
        let tick = sim.tick().get();
        let host = SimHost::spawn(sim).expect("host spawns");
        Self {
            host,
            tick,
            revision: 0,
            next_id: 1,
        }
    }

    fn next_id(&mut self) -> u128 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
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

    fn command(&mut self, command: SimCommandV1) -> SimReplyV1 {
        let id = self.next_id();
        let request = SimRequestV1::command(
            id,
            SESSION,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            command,
        );
        let reply = self.host.request(request).expect("command reply");
        self.revision = reply.revision;
        reply
    }

    fn step(&mut self, count: u32) -> StepResultV1 {
        let reply = self.command(SimCommandV1::Step(StepCommandV1 { count }));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        let SimReplyBodyV1::Result(SimReplyResultV1::Step(result)) = reply.body else {
            panic!("expected Step result, got {:?}", reply.body);
        };
        self.tick = result.tick;
        self.revision = reply.revision;
        result
    }

    fn send_v2_query(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryReply {
        let id = self.next_id();
        let request = SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: payload.query_id().protocol_minor(),
            request_id: id,
            session_id: SESSION,
            world_id: self.host.world_id(),
            branch_id: self.host.branch_id(),
            world_epoch: self.host.world_epoch(),
            revision: self.revision,
            payload,
        };
        self.host
            .request_v2_query(request)
            .expect("v2 query transport")
    }

    fn v2_result(&mut self, payload: SimV2QueryPayloadV1) -> SimV2QueryResultV1 {
        let reply = self.send_v2_query(payload);
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        reply.validate().expect("valid v2 query reply");
        match reply.body {
            SimV2QueryReplyBodyV1::Result(result) => result,
            other => panic!("expected result body, got {other:?}"),
        }
    }
}

fn idle_sim(config: SimConfig) -> Simulation {
    let mut config = config;
    if config.initial_cells == 0 {
        config.initial_cells = 1;
    }
    Simulation::from_asm(config, IDLE_ASM).expect("idle simulation builds")
}

#[test]
fn host_energy_ledger_query_is_read_only_and_matches_conservation_audit() {
    let config = SimConfig {
        initial_cells: 2,
        max_cells: 16,
        seed: 42,
        ..SimConfig::default()
    };
    let mut state = HostState::spawn(idle_sim(config));
    state.step(6);
    let before_revision = state.revision;
    let before_tick = state.tick;

    let first_payload = SimV2QueryPayloadV1::GetEnergyLedger(Box::new(GetEnergyLedgerQueryV1 {
        snapshot: state.snapshot(),
    }));
    let first = state.v2_result(first_payload);
    let second_payload = SimV2QueryPayloadV1::GetEnergyLedger(Box::new(GetEnergyLedgerQueryV1 {
        snapshot: state.snapshot(),
    }));
    let second = state.v2_result(second_payload);
    assert_eq!(
        first, second,
        "repeated energy ledger query is deterministic"
    );
    assert_eq!(state.revision, before_revision);
    assert_eq!(state.tick, before_tick);

    let SimV2QueryResultV1::EnergyLedger(view) = first else {
        panic!("expected EnergyLedger result");
    };
    assert_eq!(view.snapshot.tick, before_tick);
    assert_eq!(view.snapshot.revision, before_revision);
    assert_eq!(view.live_cells, 2);
    assert!(view.balanced);
    assert_eq!(view.matter_residual_raw, 0);
    assert_eq!(view.energy_residual_raw, 0);
    assert_eq!(view.matter_by_resource.len(), 6);
    for (index, resource) in view.matter_by_resource.iter().enumerate() {
        assert_eq!(resource.resource_id, index as u8);
    }
    let vm_fuel = view
        .spend_by_category
        .iter()
        .find(|entry| entry.category == SimV2EnergyCostCategory::VmFuel)
        .expect("VM fuel spent after running ticks");
    assert!(vm_fuel.spent_raw > 0);
    assert!(view.heat_raw >= vm_fuel.spent_raw);
    assert_eq!(
        view.energy_pool_raw,
        view.cell_free_energy_raw + view.potential_raw
    );

    // Stale snapshot is rejected as a domain error without mutating the host.
    let stale = state.send_v2_query(SimV2QueryPayloadV1::GetEnergyLedger(Box::new(
        GetEnergyLedgerQueryV1 {
            snapshot: SnapshotRefV1 {
                tick: before_tick.saturating_add(1),
                ..state.snapshot()
            },
        },
    )));
    assert_eq!(stale.status, SimStatus::Rejected);
    match stale.body {
        SimV2QueryReplyBodyV1::Error(error) => match error.code {
            vitagene_protocol::sim_v2::SimV2ErrorCode::Core(code) => {
                assert_eq!(code, SimErrorCode::StaleSnapshot);
            }
            other => panic!("unexpected error code {other:?}"),
        },
        other => panic!("expected error body, got {other:?}"),
    }
    assert_eq!(state.revision, before_revision);
    assert_eq!(state.tick, before_tick);
}

#[test]
fn host_emits_versioned_mutation_event_from_committed_lineage_record() {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        seed: 42,
        ..SimConfig::default()
    };
    config.cell = vitagene_cell::CellConfig {
        initial_energy_raw: 2_000 * 256,
        initial_biomass_raw: 16 * 65_536,
        initial_membrane_raw: 8 * 65_536,
        ..vitagene_cell::CellConfig::default()
    };
    config.offspring = OffspringConfig {
        mutation_enabled: true,
        mutation_rate_ppm: 1_000_000,
        fidelity_cost_per_full_raw: 0,
        ..OffspringConfig::default()
    };
    let mut weights = [0u16; 9];
    weights[MutationKind::Point.index()] = 100;
    let genome = assemble("GENE Hold\n    LOAD R0, #0\n    HALT\nEND\n")
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0));
    let mut sim = Simulation::new(config, &genome).unwrap();
    let parent_id = sim.cells().iter().next().expect("founder cell").id;
    let cell = sim.cells.get_mut(parent_id).unwrap();
    cell.lifecycle = LifecycleState::ReadyToDivide {
        started_tick: Tick(0),
        ready_tick: Tick(0),
        expires_tick: Tick(100_000),
        genome_len_instructions: 2,
        duration_ticks: 1,
        reserved_b_raw: 8 * 65_536,
        reserved_m_raw: 4 * 65_536,
    };
    sim.divide_requests.insert(parent_id);

    let mut state = HostState::spawn(sim);
    let _ = state.host.drain_events();
    let result = state.step(6);
    assert!(result.completed_count > 0);
    let events = state.host.drain_events();
    let mutation: MutationEventV2 = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::Mutation(mutation) => Some(mutation.clone()),
            _ => None,
        })
        .expect("committed mutation emitted as event");
    assert_eq!(mutation.mutation_kind, MutationKindV2::Point);
    assert_eq!(mutation.genome.isa_version, 1);
    assert!(!mutation.parent_genomes.is_empty());
    assert!(mutation.parent_genomes.len() <= 4);
    assert!(mutation.parent_genomes.iter().all(|g| g.isa_version == 1));
    assert!(mutation.lineage_event_id > 0);
    assert!(mutation.birth_depth >= 1);
    assert_ne!(mutation.parent_cell_id, Some(mutation.cell_id));
    assert_eq!(mutation.parent_cell_id, Some(parent_id.raw()));
    assert!(mutation.lineage_id > 0);

    // The emitted event encodes with event schema version 2 and roundtrips.
    let event = events
        .iter()
        .find(|event| matches!(event.payload, SimEventPayloadV1::Mutation(_)))
        .unwrap();
    assert_eq!(
        event.event_type(),
        vitagene_protocol::sim::EventType::Mutation
    );
    let batch = vitagene_protocol::sim::SimEventBatchV1 {
        events: vec![event.clone()],
    };
    let bytes = batch.encode().unwrap();
    assert_eq!(&bytes[4..6], &0x2003u16.to_le_bytes());
    assert_eq!(&bytes[6..8], &SIM_EVENT_SCHEMA_VERSION_V2.to_le_bytes());
    assert_eq!(
        vitagene_protocol::sim::SimEventBatchV1::decode(&bytes).unwrap(),
        batch
    );
}

#[test]
fn host_mutation_parent_matches_each_division_when_children_share_one_genome() {
    let mut config = SimConfig {
        initial_cells: 2,
        initial_spacing: vitagene_core::Fx::from_int(8),
        max_cells: 4,
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = 2_000 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = vitagene_evolution::MUTATION_RATE_SCALE;
    // Whole-genome duplication always yields the same interned child genome.
    let mut weights = [0u16; 9];
    weights[MutationKind::GenomeDuplication.index()] = 1;
    let genome = assemble(IDLE_ASM)
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0));
    let build = || {
        let mut sim = Simulation::new(config.clone(), &genome).unwrap();
        for id in sim.cells.ids().collect::<Vec<_>>() {
            sim.cells.get_mut(id).unwrap().lifecycle = LifecycleState::ReadyToDivide {
                started_tick: Tick(0),
                ready_tick: Tick(0),
                expires_tick: Tick(100),
                genome_len_instructions: 1,
                duration_ticks: 1,
                reserved_b_raw: 8 * 65_536,
                reserved_m_raw: 4 * 65_536,
            };
            sim.divide_requests.insert(id);
        }
        sim
    };
    let mut control = build();
    control.run_ticks(2).unwrap();
    let divisions = &control.tick_capture().divisions;
    assert_eq!(divisions.len(), 2);
    assert_eq!(divisions[0].child_genome_id, divisions[1].child_genome_id);
    assert_ne!(divisions[0].parent_cell_id, divisions[1].parent_cell_id);
    let mut state = HostState::spawn(build());
    state.step(2);
    assert_eq!(
        state.host.state_hash().unwrap().as_bytes(),
        &control.state_hash()
    );
    let events = state.host.drain_events();
    let mutations: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.payload {
            SimEventPayloadV1::Mutation(mutation) => Some(mutation),
            _ => None,
        })
        .collect();
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[0].genome, mutations[1].genome);
    assert_ne!(mutations[0].lineage_event_id, mutations[1].lineage_event_id);
    for division in divisions {
        let event = mutations
            .iter()
            .find(|m| m.cell_id == division.child_cell_id)
            .unwrap();
        assert_eq!(event.mutation_kind, MutationKindV2::GenomeDuplication);
        assert_eq!(
            event.parent_cell_id,
            Some(division.parent_cell_id),
            "wrong parent for child {}",
            division.child_cell_id
        );
    }
}

#[test]
fn get_lineage_keeps_convergent_divisions_with_their_own_mutation_when_filtered() {
    let mut config = SimConfig {
        initial_cells: 2,
        initial_spacing: vitagene_core::Fx::from_int(8),
        max_cells: 4,
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = 2_000 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = vitagene_evolution::MUTATION_RATE_SCALE;
    let mut weights = [0u16; 9];
    weights[MutationKind::GenomeDuplication.index()] = 1;
    let genome = assemble(IDLE_ASM)
        .unwrap()
        .with_mutator_locus(MutatorLocus::weighted(0, weights, 0));
    let mut sim = Simulation::new(config, &genome).unwrap();
    for id in sim.cells.ids().collect::<Vec<_>>() {
        sim.cells.get_mut(id).unwrap().lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100),
            genome_len_instructions: 1,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
        sim.divide_requests.insert(id);
    }
    let mut state = HostState::spawn(sim);
    state.step(2);
    let events = state.host.drain_events();
    let mut mutations: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.payload {
            SimEventPayloadV1::Mutation(mutation) => Some(mutation),
            _ => None,
        })
        .collect();
    mutations.sort_by_key(|m| m.lineage_event_id);
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[0].genome, mutations[1].genome);
    assert_ne!(mutations[0].cell_id, mutations[1].cell_id);
    assert_ne!(mutations[0].lineage_event_id, mutations[1].lineage_event_id);

    let last_id = mutations[1].lineage_event_id;
    for (start_lineage_id, expected) in [(Some(last_id), &mutations[1..]), (None, &mutations[..])] {
        let query = SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
            snapshot: state.snapshot(),
            start_lineage_id,
            include_events: true,
            page: vitagene_protocol::sim::PageRequestV1 {
                limit: 16,
                cursor: None,
            },
        }));
        let SimV2QueryResultV1::Lineage(view) = state.v2_result(query) else {
            panic!("expected Lineage");
        };
        if start_lineage_id.is_some() {
            assert_eq!(view.nodes.len(), 1);
            assert_eq!(view.nodes[0].lineage_id, last_id);
            assert_eq!(view.events.len(), 2);
        }
        for include_events in [true, false] {
            let mut nodes = Vec::new();
            let mut events = Vec::new();
            let mut cursor = None;
            for _ in 0..=view.nodes.len().max(view.events.len()) {
                let page = SimV2QueryPayloadV1::GetLineage(Box::new(GetLineageQueryV1 {
                    snapshot: state.snapshot(),
                    start_lineage_id,
                    include_events,
                    page: vitagene_protocol::sim::PageRequestV1 { limit: 1, cursor },
                }));
                let SimV2QueryResultV1::Lineage(page) = state.v2_result(page) else {
                    panic!("expected lineage page");
                };
                assert!(page.nodes.len() <= 1 && page.events.len() <= usize::from(include_events));
                nodes.extend(page.nodes);
                events.extend(page.events);
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            assert!(cursor.is_none());
            assert_eq!(nodes, view.nodes);
            if include_events {
                assert_eq!(events, view.events);
            } else {
                assert!(events.is_empty());
            }
        }
        for mutation in expected {
            assert!(view.events.iter().any(|event| matches!(
                &event.payload,
                LineageEventPayloadV1::Mutation { lineage_id, cell_id, .. }
                    if *lineage_id == mutation.lineage_event_id && *cell_id == mutation.cell_id
            )));
            assert!(view.events.iter().any(|event| matches!(
                &event.payload,
                LineageEventPayloadV1::Division {
                    parent_cell_id, child_cell_id, child_lineage_id, ..
                } if *child_lineage_id == mutation.lineage_event_id
                    && *child_cell_id == mutation.cell_id
                    && Some(*parent_cell_id) == mutation.parent_cell_id
            )));
        }
    }
}

#[test]
fn host_mutation_parent_is_absent_for_unrelated_transfer_of_the_same_genome() {
    use vitagene_core::{Fx, Vec2};
    let mut config = SimConfig {
        initial_cells: 3,
        max_cells: 4,
        world: vitagene_world::WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8),
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = 2_000 * 256;
    config.cell.initial_biomass_raw = 16 * 65_536;
    config.cell.initial_membrane_raw = 8 * 65_536;
    config.offspring.mutation_enabled = false;
    let recipient = assemble(
        "GENE Receive\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Receive\nEND\n",
    ).unwrap();
    let donor = assemble(IDLE_ASM).unwrap();
    let integrated = vitagene_genome::integrate_donor_gene(&recipient, &donor, 1).unwrap();
    let founders = [recipient, donor, integrated];
    // The first two cells exchange a gene. The isolated third cell carries
    // the result from genesis and divides unchanged on the same tick.
    let positions = [
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(5), Fx::from_int(2)),
        Vec2::new(Fx::from_int(18), Fx::from_int(18)),
    ];
    let build = || {
        let mut sim =
            Simulation::new_with_founders_at(config.clone(), &founders, Some(&positions)).unwrap();
        let parent = sim.cells.ids().last().unwrap();
        sim.cells.get_mut(parent).unwrap().lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100),
            genome_len_instructions: 5,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
        sim.divide_requests.insert(parent);
        sim
    };
    let mut control = build();
    let recipient = control.cells.ids().next().unwrap();
    control.run_ticks(2).unwrap();
    assert_eq!(control.counters().hgt_integrations, 1);
    let [division] = control.tick_capture().divisions.as_slice() else {
        panic!("expected one unrelated division on the transfer tick");
    };
    assert_ne!(division.child_cell_id, recipient.raw());
    assert_ne!(division.parent_cell_id, recipient.raw());
    assert_eq!(
        division.child_genome_id,
        control.cells.get(recipient).unwrap().genome
    );
    let mut state = HostState::spawn(build());
    state.step(2);
    assert_eq!(
        state.host.state_hash().unwrap().as_bytes(),
        &control.state_hash()
    );
    let events = state.host.drain_events();
    let transfer = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::Mutation(m)
                if m.mutation_kind == MutationKindV2::HorizontalTransfer =>
            {
                Some(m)
            }
            _ => None,
        })
        .expect("transfer event");
    assert_eq!(transfer.cell_id, recipient.raw());
    assert_eq!(transfer.parent_cell_id, None);
}

#[test]
fn host_memory_write_breakpoint_watchpoint_pauses_at_completed_tick() {
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 4,
        seed: 42,
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, WRITE_ASM).expect("write simulation builds");
    let cell_id = sim.cells().iter().next().expect("founder").id.raw();
    let mut state = HostState::spawn(sim);
    let _ = state.host.drain_events();

    let reply = state.command(SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 {
        spec: BreakpointSpecV1::MemoryWrite {
            cell_id,
            address: 5,
        },
        enabled: true,
    }));
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let breakpoint_id = match reply.body {
        SimReplyBodyV1::Result(SimReplyResultV1::Breakpoint(result)) => result.breakpoint_id,
        other => panic!("unexpected SetBreakpoint body: {other:?}"),
    };

    let result = state.step(5);
    assert_eq!(result.stop_reason, StepStopReasonV1::Breakpoint);
    assert_eq!(result.completed_count, 2);
    assert_eq!(result.tick, 2);
    let events = state.host.drain_events();
    let hit = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::BreakpointHit(hit) => Some(*hit),
            _ => None,
        })
        .expect("MemoryWrite BreakpointHit event");
    assert_eq!(hit.breakpoint_id, breakpoint_id);
    assert_eq!(hit.cell_id, cell_id);
    assert_eq!(hit.gene_index, 0);
    assert_eq!(hit.ip, 2, "STORE instruction wrote memory word 5");
    assert_eq!(hit.hit_tick, 2);
}

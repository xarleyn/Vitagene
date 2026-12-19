//! Shared deterministic golden-vector builders for `StateRootHash` v2.

use vitagene_protocol::career::{CareerCounters, CareerSnapshotV1, CellCareerSummary};
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::snapshot_v2::*;
use vitagene_protocol::state_root_v2::*;
use vitagene_protocol::{Digest, LogicalKeyV2};

pub struct GoldenCollection {
    pub kind: u16,
    pub name: &'static str,
    pub schema_version: u16,
    pub leaf_count: u32,
    pub digest: String,
}

pub struct GoldenVector {
    pub id: &'static str,
    pub description: &'static str,
    pub root: String,
    pub legacy_v2_section_state_hash: Option<String>,
    pub collections: Vec<GoldenCollection>,
}

fn from_root(root: &StateRootV2, legacy: Option<String>) -> GoldenVector {
    GoldenVector {
        id: "",
        description: "",
        root: root.root_hex(),
        legacy_v2_section_state_hash: legacy,
        collections: root
            .collections()
            .iter()
            .map(|collection| GoldenCollection {
                kind: collection.kind.as_u16(),
                name: collection.kind.name(),
                schema_version: collection.schema_version,
                leaf_count: collection.leaf_count,
                digest: collection.digest.to_hex(),
            })
            .collect(),
    }
}

fn vector(
    id: &'static str,
    description: &'static str,
    root: &StateRootV2,
    legacy: Option<String>,
) -> GoldenVector {
    let mut value = from_root(root, legacy);
    value.id = id;
    value.description = description;
    value
}

fn minimal_snapshot() -> WorldSnapshotV2 {
    WorldSnapshotV2::fixture_v2()
}

fn cell(id: u64, genome: u64, age: u64, lifecycle: CellLifecycleV2) -> CellStateV2 {
    CellStateV2 {
        id,
        genome,
        position_x_raw: id as i32 * 10,
        position_y_raw: id as i32 * 20,
        velocity_x_raw: 0,
        velocity_y_raw: 0,
        radius_raw: 65_536,
        energy_raw: 100,
        n_raw: 0,
        f_raw: 0,
        b_raw: 1,
        m_raw: 1,
        d_raw: 0,
        x_raw: 0,
        age_ticks: age,
        birth_tick: 0,
        birth_depth: (id - 1) as u32,
        membrane_integrity_raw: 65_536,
        damage_raw: 0,
        light_accumulator_raw: 0,
        alive: !matches!(lifecycle, CellLifecycleV2::Dead { .. }),
        lifecycle,
        bond_slots: vec![None; V2_CELL_BOND_SLOTS],
    }
}

fn with_cells(cells: Vec<CellStateV2>) -> WorldSnapshotV2 {
    let mut snapshot = minimal_snapshot();
    let max = cells.iter().map(|c| c.id).max().unwrap_or(0);
    snapshot.cells.next_cell_id = max + 1;
    snapshot.cells.cells = cells;
    snapshot.genomes.next_id = 2;
    snapshot.genomes.entries = vec![GenomeEntryV2 {
        id: 1,
        digest: [0x44; 32],
        bytes: vec![0x56, 0x47, 0x45, 0x4e, 0x01, 0x00, 0x00, 0x00],
    }];
    snapshot
}

pub fn computed_vectors() -> Vec<GoldenVector> {
    let mut vectors = Vec::new();

    // SRH2-00: minimal fixture, full domain separation and frozen v2 section hash.
    let minimal = minimal_snapshot();
    let minimal_root = minimal.state_root_v2().unwrap();
    vectors.push(vector(
        "SRH2-00",
        "minimal v2 fixture: domain separation and frozen legacy v2 section hash",
        &minimal_root,
        Some(minimal.state_hash().unwrap().to_hex()),
    ));

    // SRH2-01: canonical primitives through low-level builder.
    let mut builder = StateRootV2Builder::new();
    builder
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(0), vec![0])
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::Cell,
            LogicalKeyV2::Id(1),
            vec![1, 2, 3],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::Cell,
            LogicalKeyV2::Id(u64::from(u32::MAX)),
            vec![0xff; 4],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::Cell,
            LogicalKeyV2::Id(u64::MAX),
            vec![],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::FieldBlock,
            LogicalKeyV2::FieldBlock {
                layer: 0,
                block_y: -1,
                block_x: -1,
            },
            vec![0x80],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::FieldBlock,
            LogicalKeyV2::FieldBlock {
                layer: 1,
                block_y: 1,
                block_x: 2,
            },
            vec![0x00],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::Allocator,
            LogicalKeyV2::Id(1),
            u64::MAX.to_le_bytes().to_vec(),
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::CareerState,
            LogicalKeyV2::Singleton,
            vec![1],
        )
        .unwrap();
    builder
        .add_leaf(
            StateRootCollectionKind::InstructionCounter,
            LogicalKeyV2::Pair(0, 0),
            u128::MAX.to_le_bytes().to_vec(),
        )
        .unwrap();
    vectors.push(vector(
        "SRH2-01",
        "canonical primitives: u64/u128 boundaries, empty values, signed block keys",
        &builder.build().unwrap(),
        None,
    ));

    // SRH2-03: different runtime chunk_size yields identical logical root.
    let mut chunked = minimal_snapshot();
    chunked.world_config.geometry.chunk_size = 4096;
    assert_eq!(chunked.state_root_v2().unwrap().root(), minimal_root.root());
    vectors.push(vector(
        "SRH2-03",
        "placement independence: runtime chunk_size changed, same logical root",
        &chunked.state_root_v2().unwrap(),
        Some(chunked.state_hash().unwrap().to_hex()),
    ));

    // SRH2-04: multi-block dense field grid with fixed 64x64 logical blocks.
    let mut fields = minimal_snapshot();
    fields.world_config.geometry.width_cells = 70;
    fields.world_config.geometry.height_cells = 66;
    fields.fields.width = 70;
    fields.fields.height = 66;
    let field_cells = 70 * 66;
    for (index, channel) in fields.fields.channels.iter_mut().enumerate() {
        channel.current_raw = vec![0; field_cells];
        channel.next_raw = vec![0; field_cells];
        if index == 0 {
            channel.current_raw[65 * 70 + 69] = 123;
        }
    }
    fields.fields.flow = vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; field_cells];
    fields.fields.organic_fuel = vec![0; field_cells];
    fields.fields.organic_detritus = vec![0; field_cells];
    vectors.push(vector(
        "SRH2-04",
        "fields: 70x66 grid clipped into fixed 64x64 logical blocks, all layers",
        &fields.state_root_v2().unwrap(),
        Some(fields.state_hash().unwrap().to_hex()),
    ));

    // SRH2-05: cell age u64 boundaries and all lifecycle variants.
    let cells = with_cells(vec![
        cell(1, 1, 0, CellLifecycleV2::Active),
        cell(2, 1, u64::from(u32::MAX), CellLifecycleV2::Active),
        cell(
            3,
            1,
            u64::from(u32::MAX) + 1,
            CellLifecycleV2::Replicating {
                started_tick: 1,
                genome_len_instructions: 4,
                duration_ticks: 2,
                elapsed_ticks: 1,
                reserved_b_raw: 10,
                reserved_m_raw: 5,
            },
        ),
        cell(
            4,
            1,
            u64::MAX,
            CellLifecycleV2::ReadyToDivide {
                started_tick: 1,
                ready_tick: 2,
                expires_tick: 3,
                genome_len_instructions: 4,
                duration_ticks: 2,
                reserved_b_raw: 10,
                reserved_m_raw: 5,
            },
        ),
        cell(5, 1, 7, CellLifecycleV2::Dead { cause: 2 }),
    ]);
    vectors.push(vector(
        "SRH2-05",
        "cells: age u64 boundaries (0, u32::MAX, +1, u64::MAX) and lifecycle variants",
        &cells.state_root_v2().unwrap(),
        Some(cells.state_hash().unwrap().to_hex()),
    ));

    // SRH2-07: physical bond ownership vs scheduler transmission junction state.
    let mut bonded = with_cells(vec![
        cell(1, 1, 3, CellLifecycleV2::Active),
        cell(2, 1, 4, CellLifecycleV2::Active),
    ]);
    bonded.cells.cells[0].bond_slots[0] = Some(1);
    bonded.cells.cells[1].bond_slots[0] = Some(1);
    bonded.bonds.next_bond_id = 2;
    bonded.bonds.bonds = vec![BondStateV2 {
        bond_id: 1,
        cell_a: 1,
        cell_b: 2,
        slot_a: 0,
        slot_b: 0,
        rest_length_raw: 65_536,
        stiffness_raw: 10_000,
        damping_raw: 200,
        strain_ticks: 2,
    }];
    bonded.scheduler.transmission = Some(SchedulerTransmissionV2 {
        transmission_emits: 1,
        transmission_impulses_queued: 1,
        transmission_impulses_delivered: 0,
        transmission_impulses_dropped: 0,
        transmission_fires: 0,
        transmission_plasticity_updates: 0,
        transmission_plasticity_strengthened: 0,
        transmission_plasticity_weakened: 0,
        transmission_rejections: 0,
        transmission_energy_spent_raw: 1,
        transmission_maintenance_charged: 0,
        transmission_maintenance_energy_spent_raw: 0,
        transmission_plasticity_energy_spent_raw: 0,
        junctions: vec![JunctionStateV2 {
            bond_id: 1,
            weight_raw: 512,
            threshold_raw: 512,
            delay_ticks: 1,
            decay_rate_raw: 0,
            a_to_b: TransmissionDirectionV2 {
                potential_raw: 10,
                pending: vec![TransmissionImpulseV2 {
                    due_tick: 5,
                    amplitude_raw: 20,
                }],
            },
            b_to_a: TransmissionDirectionV2 {
                potential_raw: 0,
                pending: vec![],
            },
        }],
    });
    vectors.push(vector(
        "SRH2-07",
        "bonds/physics/signaling: physical bond plus scheduler-owned junction",
        &bonded.state_root_v2().unwrap(),
        Some(bonded.state_hash().unwrap().to_hex()),
    ));

    // SRH2-08/09: RNG, repeated lineage events, allocators, u128 counters,
    // external matter ledger and careers.
    let mut rich = with_cells(vec![
        cell(1, 1, 5, CellLifecycleV2::Active),
        cell(2, 1, 2, CellLifecycleV2::Dead { cause: 1 }),
    ]);
    rich.scheduler.tick = 10;
    rich.scheduler.sim_time_q32_32 = 10 * 65_536 / 60;
    rich.scheduler.counters.vm_instructions = 4;
    rich.rng.streams = vec![
        RngStreamStateV2 {
            stream_id: 0,
            state: 0x1111,
            increment: 3,
        },
        RngStreamStateV2 {
            stream_id: 3,
            state: 0x2222,
            increment: 7,
        },
    ];
    rich.genomes.next_id = 2;
    rich.lineage.next_event_id = 3;
    rich.lineage.records = vec![
        LineageRecordV2 {
            event_id: 1,
            genome_id: 1,
            parent_genome_ids: vec![1, 1],
            edges: vec![
                LineageEdgeV2 {
                    parent_genome_id: 1,
                    child_genome_id: 1,
                    edge_kind: 1,
                },
                LineageEdgeV2 {
                    parent_genome_id: 1,
                    child_genome_id: 1,
                    edge_kind: 2,
                },
            ],
            mutation_kind: "crossover".to_owned(),
            tick: 0,
            cell_id: 1,
            lineage_id: 1,
            birth_depth: 0,
            fate: 1,
            genome_digest: Some([0x44; 32]),
        },
        LineageRecordV2 {
            event_id: 2,
            genome_id: 1,
            parent_genome_ids: vec![1],
            edges: vec![LineageEdgeV2 {
                parent_genome_id: 1,
                child_genome_id: 1,
                edge_kind: 0,
            }],
            mutation_kind: "point".to_owned(),
            tick: 5,
            cell_id: 2,
            lineage_id: 1,
            birth_depth: 1,
            fate: 2,
            genome_digest: None,
        },
    ];
    rich.scheduler.action_state = Some(SchedulerActionStateV2 {
        phase: 1,
        next_tick: 11,
        next_reservation_id: 4,
        settled_reservations: 2,
        released_reservations: 1,
        reservations: vec![],
    });
    rich.scheduler.careers = Some(CareerSnapshotV1 {
        capacity: 4,
        evicted: 2,
        live: vec![CellCareerSummary {
            cell_id: 1,
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x44; 32])),
            lineage_id: 1,
            parent: None,
            birth_depth: 0,
            birth_tick: 0,
            observed_from: 0,
            age_ticks: 10,
            death: None,
            counts: CareerCounters {
                offspring: 1,
                ..CareerCounters::default()
            },
        }],
        archived: vec![CellCareerSummary {
            cell_id: 2,
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x44; 32])),
            lineage_id: 1,
            parent: Some(1),
            birth_depth: 1,
            birth_tick: 0,
            observed_from: 0,
            age_ticks: 8,
            death: Some((8, 1)),
            counts: CareerCounters::default(),
        }],
    });
    rich.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 99,
        vm_instructions_u128: u128::from(u64::MAX) + 1,
        cell_instructions: vec![
            CellInstructionCounterV2 {
                cell_id: 1,
                instructions: u128::from(u64::MAX) + 10,
            },
            CellInstructionCounterV2 {
                cell_id: 2,
                instructions: 5,
            },
        ],
    });
    vectors.push(vector(
        "SRH2-08",
        "RNG streams, repeated lineage/crossover events, allocators, u128 counters, ledger, careers",
        &rich.state_root_v2().unwrap(),
        Some(rich.state_hash().unwrap().to_hex()),
    ));

    vectors
}

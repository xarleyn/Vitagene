//! VIT-34 `StateRootHash` v2: placement independence, completeness, mutation
//! sensitivity, first-divergence reports, typed errors and golden vectors.

use vitagene_protocol::career::{CareerCounters, CareerSnapshotV1, CellCareerSummary};
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::snapshot_v2::*;
use vitagene_protocol::state_root_v2::*;
use vitagene_protocol::{Digest, LogicalKeyV2, StateRootV2Error};

fn base_snapshot() -> WorldSnapshotV2 {
    populated_snapshot()
}

fn populated_snapshot() -> WorldSnapshotV2 {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.world_config.geometry.width_cells = 2;
    snapshot.world_config.geometry.height_cells = 2;
    snapshot.world_config.geometry.chunk_size = 16;
    snapshot.scheduler.tick = 100;
    snapshot.scheduler.sim_time_q32_32 = 100 * 65_536 / 60;
    snapshot.scheduler.sim_state_hash = Digest::from_bytes([0x33; 32]);
    snapshot.scheduler.counters.vm_instructions = 7;
    snapshot.scheduler.counters.vm_ticks = 2;
    snapshot.scheduler.initial_matter_raw = 1000;
    snapshot.scheduler.initial_energy_pool_raw = 2000;
    snapshot.scheduler.heat_raw = 5;
    snapshot.scheduler.external_energy_input_raw = 10;
    snapshot.scheduler.matter_decay_sink_raw = 1;

    // Genomes
    snapshot.genomes.next_id = 2;
    snapshot.genomes.entries = vec![GenomeEntryV2 {
        id: 1,
        digest: [0x44; 32],
        bytes: vec![0x56, 0x47, 0x45, 0x4e, 1, 2, 3, 4],
    }];

    // Cells with full lifecycle for cell 2.
    snapshot.cells.next_cell_id = 3;
    snapshot.cells.cells = vec![
        CellStateV2 {
            id: 1,
            genome: 1,
            position_x_raw: 10,
            position_y_raw: 20,
            velocity_x_raw: 30,
            velocity_y_raw: 40,
            radius_raw: 65_536,
            energy_raw: 500,
            n_raw: 1,
            f_raw: 2,
            b_raw: 3,
            m_raw: 4,
            d_raw: 5,
            x_raw: 6,
            age_ticks: u64::from(u32::MAX) + 5,
            birth_tick: 1,
            birth_depth: 0,
            membrane_integrity_raw: 60_000,
            damage_raw: 7,
            light_accumulator_raw: 8,
            alive: true,
            lifecycle: CellLifecycleV2::Replicating {
                started_tick: 90,
                genome_len_instructions: 4,
                duration_ticks: 2,
                elapsed_ticks: 1,
                reserved_b_raw: 100,
                reserved_m_raw: 50,
            },
            bond_slots: vec![Some(1), None, None, None, None, None],
        },
        CellStateV2 {
            id: 2,
            genome: 1,
            position_x_raw: 25,
            position_y_raw: 35,
            velocity_x_raw: 0,
            velocity_y_raw: 0,
            radius_raw: 65_536,
            energy_raw: 400,
            n_raw: 0,
            f_raw: 0,
            b_raw: 3,
            m_raw: 4,
            d_raw: 0,
            x_raw: 0,
            age_ticks: u64::MAX,
            birth_tick: 2,
            birth_depth: 1,
            membrane_integrity_raw: 60_000,
            damage_raw: 0,
            light_accumulator_raw: 0,
            alive: false,
            lifecycle: CellLifecycleV2::ReadyToDivide {
                started_tick: 80,
                ready_tick: 90,
                expires_tick: 200,
                genome_len_instructions: 4,
                duration_ticks: 2,
                reserved_b_raw: 100,
                reserved_m_raw: 50,
            },
            bond_slots: vec![Some(1), None, None, None, None, None],
        },
    ];

    // VM states.
    snapshot.vm.states = vec![
        VmStateV2 {
            cell_id: 1,
            registers: (0..V2_VM_REGISTER_COUNT as i32).collect(),
            memory: vec![7; V2_VM_MEMORY_BYTES],
            ip: 2,
            active_gene: 0,
            fuel: 123,
            flags: CmpFlagsV2 {
                eq: true,
                lt: false,
                gt: true,
            },
            faults: 1,
            last_fault: Some(2),
            halted: false,
            epigenome: vec![true, false, true],
            tick: 100,
        },
        VmStateV2 {
            cell_id: 2,
            registers: vec![0; V2_VM_REGISTER_COUNT],
            memory: vec![0; V2_VM_MEMORY_BYTES],
            ip: 0,
            active_gene: u16::MAX,
            fuel: 10,
            flags: CmpFlagsV2 {
                eq: false,
                lt: false,
                gt: false,
            },
            faults: 0,
            last_fault: None,
            halted: true,
            epigenome: vec![false],
            tick: 99,
        },
    ];

    // Physical bond.
    snapshot.bonds.next_bond_id = 2;
    snapshot.bonds.bonds = vec![BondStateV2 {
        bond_id: 1,
        cell_a: 1,
        cell_b: 2,
        slot_a: 0,
        slot_b: 0,
        rest_length_raw: 65_536,
        stiffness_raw: 10_000,
        damping_raw: 200,
        strain_ticks: 3,
    }];

    // Fields.
    for (index, channel) in snapshot.fields.channels.iter_mut().enumerate() {
        channel.current_raw = vec![10 + index as i32, 20, 30, 40];
        channel.next_raw = vec![11 + index as i32, 21, 31, 41];
    }
    snapshot.fields.flow = vec![
        Vec2RawV2 { x_raw: 1, y_raw: 2 },
        Vec2RawV2 { x_raw: 3, y_raw: 4 },
        Vec2RawV2 { x_raw: 5, y_raw: 6 },
        Vec2RawV2 { x_raw: 7, y_raw: 8 },
    ];
    snapshot.fields.organic_fuel = vec![1, 2, 3, 4];
    snapshot.fields.organic_detritus = vec![5, 6, 7, 8];
    snapshot.fields.chemistry_cumulative_sinks_raw = vec![0, 1, 2, 3, 4, 5, 6];

    // RNG streams.
    snapshot.rng.streams = vec![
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

    // Lineage with repeated genome id and a crossover edge (VIT-112).
    snapshot.lineage.next_event_id = 3;
    snapshot.lineage.records = vec![
        LineageRecordV2 {
            event_id: 1,
            genome_id: 1,
            parent_genome_ids: vec![],
            edges: vec![LineageEdgeV2 {
                parent_genome_id: 1,
                child_genome_id: 1,
                edge_kind: 0,
            }],
            mutation_kind: "none".to_owned(),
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
            parent_genome_ids: vec![1, 1],
            edges: vec![
                LineageEdgeV2 {
                    parent_genome_id: 1,
                    child_genome_id: 1,
                    edge_kind: 2,
                },
                LineageEdgeV2 {
                    parent_genome_id: 1,
                    child_genome_id: 1,
                    edge_kind: 1,
                },
            ],
            mutation_kind: "crossover".to_owned(),
            tick: 50,
            cell_id: 2,
            lineage_id: 1,
            birth_depth: 1,
            fate: 2,
            genome_digest: None,
        },
    ];

    // Physics body with remainders.
    snapshot.physics.bodies = vec![PhysicsBodyV2 {
        id: 1,
        pos_x_raw: 10,
        pos_y_raw: 20,
        vel_x_raw: 30,
        vel_y_raw: 40,
        radius_raw: 65_536,
        mass_raw: 12 * 65_536,
        alive: true,
        remainders: PhysicsRemaindersV2 {
            pos_x: 1,
            pos_y: 2,
            vel_x: 3,
            vel_y: 4,
        },
    }];

    // Organisms.
    snapshot.organisms.next_organism_id = 2;
    snapshot.organisms.components = vec![OrganismComponentV2 {
        id: 1,
        cells: vec![1, 2],
        creation_tick: 5,
        predecessors: vec![],
    }];
    snapshot.organisms.edges = vec![OrganismEdgeV2 {
        cell_a: 1,
        cell_b: 2,
    }];

    // Scheduler queues/reservations/extensions.
    snapshot.scheduler.pending_metabolic = vec![PendingActionsV2 {
        cell_id: 1,
        envelopes: vec![
            ActionEnvelopeV2 {
                tick: 100,
                phase: 0,
                source_cell: 1,
                source_gene_reference: Some(2),
                source_instruction_address: Some(3),
                action_ordinal: 0,
                intent: ActionIntentV2::Absorb {
                    channel: 1,
                    amount: 100,
                },
                reservation_ref: Some(1),
            },
            ActionEnvelopeV2 {
                tick: 100,
                phase: 0,
                source_cell: 1,
                source_gene_reference: None,
                source_instruction_address: None,
                action_ordinal: 1,
                intent: ActionIntentV2::Repair { amount: 50 },
                reservation_ref: None,
            },
        ],
    }];
    snapshot.scheduler.divide_requests = vec![2];
    snapshot.scheduler.headings = vec![
        HeadingV2 {
            cell_id: 1,
            heading_raw: 0,
        },
        HeadingV2 {
            cell_id: 2,
            heading_raw: 32_768,
        },
    ];
    snapshot.scheduler.pending_attach = vec![PendingAttachV2 {
        cell_id: 1,
        partner_cell_id: 2,
        tick: 99,
    }];
    snapshot.scheduler.pending_hgt = vec![PendingHgtV2 {
        cell_id: 1,
        donor_genome_id: 1,
        donor_cell_id: 2,
        tick: 99,
    }];
    snapshot.scheduler.combat = Some(SchedulerCombatV2 {
        punctures: 0,
        digests: 0,
        reinforces: 1,
        toxin_excretions: 0,
        toxin_excreted_raw: 0,
        toxin_damage_raw: 0,
        damage_mitigated_raw: 0,
        puncture_energy_spent_raw: 0,
        digest_energy_spent_raw: 0,
        reinforce_energy_spent_raw: 5,
        toxin_excretion_energy_spent_raw: 0,
        tissue: Vec::new(),
        reinforcements: vec![ReinforcementV2 {
            cell_id: 1,
            amount_raw: 100,
            expires_tick: 120,
        }],
    });
    snapshot.scheduler.surface = Some(SchedulerSurfaceV2 {
        surface_compatibility_rejections: 2,
        attach_surface_rejections: 1,
        exchange_surface_rejections: 0,
        immune_rejections: 0,
        markers: vec![SurfaceMarkerV2 {
            cell_id: 1,
            identity_hash: Digest::from_bytes([0x55; 32]),
        }],
    });
    snapshot.scheduler.transmission = Some(SchedulerTransmissionV2 {
        transmission_emits: 1,
        transmission_impulses_queued: 2,
        transmission_impulses_delivered: 1,
        transmission_impulses_dropped: 0,
        transmission_fires: 1,
        transmission_plasticity_updates: 1,
        transmission_plasticity_strengthened: 1,
        transmission_plasticity_weakened: 0,
        transmission_rejections: 0,
        transmission_energy_spent_raw: 3,
        transmission_maintenance_charged: 1,
        transmission_maintenance_energy_spent_raw: 2,
        transmission_plasticity_energy_spent_raw: 1,
        junctions: vec![JunctionStateV2 {
            bond_id: 1,
            weight_raw: 1000,
            threshold_raw: 1000,
            delay_ticks: 2,
            decay_rate_raw: 0,
            a_to_b: TransmissionDirectionV2 {
                potential_raw: 500,
                pending: vec![TransmissionImpulseV2 {
                    due_tick: 101,
                    amplitude_raw: 700,
                }],
            },
            b_to_a: TransmissionDirectionV2 {
                potential_raw: 0,
                pending: vec![],
            },
        }],
    });
    snapshot.scheduler.abiotic = Some(SchedulerAbioticV2 {
        decomposition_processed_raw: 1,
        thermal_damage_raw: 2,
        metabolic_temperature_deferred: 3,
    });
    snapshot.scheduler.mutation = Some(SchedulerMutationV2 {
        mutation_kind_counts: [1, 0, 0, 0, 0, 0, 0, 0, 0],
        crossover_mutations: 1,
        fidelity_energy_spent_raw: 2,
    });
    snapshot.scheduler.conjugation = Some(SchedulerConjugationV2 {
        conjugation_crossovers: 1,
        conjugation_energy_spent_raw: 2,
    });
    snapshot.scheduler.differentiation = Some(SchedulerDifferentiationV2 {
        epigenome_inheritance_events: 1,
        epigenome_inheritance_marks: 2,
        epigenome_inheritance_energy_spent_raw: 3,
        oriented_divisions: 4,
    });
    snapshot.scheduler.action_state = Some(SchedulerActionStateV2 {
        phase: 1,
        next_tick: 101,
        next_reservation_id: 2,
        settled_reservations: 1,
        released_reservations: 0,
        reservations: vec![ReservationV2 {
            id: 1,
            tick: 100,
            phase: 1,
            source_cell: 1,
            action_ordinal: 0,
            kind: 0,
            target_cell: None,
            channel: None,
            amount_raw: 10,
        }],
    });
    snapshot.scheduler.phenotype = Some(SchedulerPhenotypeV2 {
        envelope_build_energy_spent_raw: 1,
        envelope_maint_paid_raw: 1,
        envelope_maint_unpaid_ticks: 0,
        envelope_thickness_degraded_q16: 0,
        envelope_repair_energy_spent_raw: 0,
        cells: vec![CellEnvelopeStateV2 {
            cell_id: 1,
            envelope_q16: 1000,
            envelope_integrity_q16: 5000,
            phenotype_maintained: true,
        }],
        pigment_maint_paid_raw: 0,
        pigment_maint_unpaid_ticks: 0,
        photodamage_applied_raw: 0,
        toxin_damage_applied_raw: 0,
        puncture_attempts: 0,
        puncture_damage_applied_raw: 0,
        digest_damage_applied_raw: 0,
    });
    snapshot.scheduler.careers = Some(CareerSnapshotV1 {
        capacity: 4,
        evicted: 1,
        live: vec![CellCareerSummary {
            cell_id: 1,
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x44; 32])),
            lineage_id: 1,
            parent: None,
            birth_depth: 0,
            birth_tick: 1,
            observed_from: 1,
            age_ticks: 99,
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
            birth_tick: 2,
            observed_from: 2,
            age_ticks: 88,
            death: Some((90, 1)),
            counts: CareerCounters::default(),
        }],
    });
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 42,
        vm_instructions_u128: u128::from(u64::MAX) + 5,
        cell_instructions: vec![
            CellInstructionCounterV2 {
                cell_id: 1,
                instructions: u128::from(u64::MAX) + 10,
            },
            CellInstructionCounterV2 {
                cell_id: 2,
                instructions: 3,
            },
        ],
    });
    snapshot
}

fn diff_collection(left: &WorldSnapshotV2, right: &WorldSnapshotV2) -> &'static str {
    let report = diff_state_root_v2(left, right).unwrap();
    assert!(!report.equal);
    report
        .first_leaf_divergence
        .as_ref()
        .expect("leaf divergence present")
        .collection_name
}

#[test]
fn v2_root_is_placement_and_layout_independent() {
    let base = base_snapshot();
    let base_root = base.state_root_v2().unwrap();
    let base_section_hash = base.state_hash().unwrap();

    // Different runtime chunk_size: v1 state_hash changes (config payload
    // includes chunk_size) but the logical v2 root is identical.
    let mut chunked = base.clone();
    chunked.world_config.geometry.chunk_size = 64;
    assert_eq!(chunked.state_root_v2().unwrap().root(), base_root.root());
    assert_ne!(chunked.state_hash().unwrap(), base_section_hash);

    // Optional journal/replay changes do not enter the logical root, while
    // the legacy v1 section descriptor hash changes.
    let mut replayed = base.clone();
    replayed.replay.active_records.push(ReplayInputRecordV2 {
        seq: 1,
        tick: 100,
        phase: 0,
        kind_code: 0,
        kind_other_tag: None,
        payload: vec![1, 2, 3],
    });
    assert_eq!(replayed.state_root_v2().unwrap().root(), base_root.root());
    assert_ne!(replayed.state_hash().unwrap(), base_section_hash);

    // Derived legacy sim_state_hash and derived surface markers are outside
    // the logical root as well.
    let mut derived = base.clone();
    derived.scheduler.sim_state_hash = Digest::from_bytes([0x99; 32]);
    derived.scheduler.surface.as_mut().unwrap().markers[0].identity_hash =
        Digest::from_bytes([0x66; 32]);
    assert_eq!(derived.state_root_v2().unwrap().root(), base_root.root());

    // Different insertion orders / capacities produce the same canonical root.
    let mut shuffled = base.clone();
    shuffled.cells.cells.reverse();
    shuffled.vm.states.reverse();
    shuffled.lineage.records.reverse();
    shuffled.rng.streams.reverse();
    shuffled.scheduler.headings.reverse();
    shuffled
        .scheduler
        .phenotype
        .as_mut()
        .unwrap()
        .cells
        .reverse();
    shuffled.fields.channels.reverse();
    shuffled.organisms.components[0].cells.reverse();
    shuffled.lineage.records[0].parent_genome_ids.reverse();
    assert_eq!(shuffled.state_root_v2().unwrap().root(), base_root.root());
    assert_eq!(
        shuffled
            .state_root_v2()
            .unwrap()
            .collections()
            .iter()
            .map(|c| c.digest)
            .collect::<Vec<_>>(),
        base_root
            .collections()
            .iter()
            .map(|c| c.digest)
            .collect::<Vec<_>>()
    );
}

#[test]
fn v2_root_changes_for_every_authoritative_field_family() {
    let base = base_snapshot();
    let base_root = base.state_root_v2().unwrap().root();

    type SnapshotMutation<'a> = (&'a str, Box<dyn Fn(&mut WorldSnapshotV2)>);
    let mutations: Vec<SnapshotMutation<'_>> = vec![
        ("world config seed", Box::new(|s| s.world_config.seed += 1)),
        (
            "scheduler tick",
            Box::new(|s| {
                s.scheduler.tick += 1;
                s.scheduler.action_state.as_mut().unwrap().next_tick += 1;
            }),
        ),
        (
            "scheduler counters",
            Box::new(|s| s.scheduler.counters.births += 1),
        ),
        (
            "audit ledger external matter",
            Box::new(|s| {
                s.scheduler
                    .long_state
                    .as_mut()
                    .unwrap()
                    .external_matter_input_raw += 1
            }),
        ),
        ("allocator", Box::new(|s| s.cells.next_cell_id += 1)),
        (
            "cell age u64 > u32::MAX",
            Box::new(|s| s.cells.cells[0].age_ticks += 1),
        ),
        (
            "cell replication reservation timer",
            Box::new(|s| {
                if let CellLifecycleV2::Replicating { elapsed_ticks, .. } =
                    &mut s.cells.cells[0].lifecycle
                {
                    *elapsed_ticks += 1;
                }
            }),
        ),
        (
            "cell envelope state",
            Box::new(|s| s.scheduler.phenotype.as_mut().unwrap().cells[0].envelope_q16 += 1),
        ),
        (
            "vm register",
            Box::new(|s| s.vm.states[0].registers[0] += 1),
        ),
        (
            "vm epigenome",
            Box::new(|s| s.vm.states[0].epigenome[0] = !s.vm.states[0].epigenome[0]),
        ),
        (
            "physical bond damping",
            Box::new(|s| s.bonds.bonds[0].damping_raw += 1),
        ),
        (
            "bond transmission junction state",
            Box::new(|s| {
                s.scheduler.transmission.as_mut().unwrap().junctions[0]
                    .a_to_b
                    .potential_raw += 1
            }),
        ),
        (
            "genome bytes",
            Box::new(|s| s.genomes.entries[0].bytes[0] ^= 0xff),
        ),
        (
            "lineage repeated event",
            Box::new(|s| s.lineage.records[1].tick += 1),
        ),
        (
            "rng stream state",
            Box::new(|s| s.rng.streams[0].state += 1),
        ),
        (
            "physics remainder",
            Box::new(|s| s.physics.bodies[0].remainders.pos_x += 1),
        ),
        (
            "field channel value",
            Box::new(|s| s.fields.channels[0].current_raw[0] += 1),
        ),
        ("flow grid value", Box::new(|s| s.fields.flow[0].x_raw += 1)),
        (
            "organic fuel grid",
            Box::new(|s| s.fields.organic_fuel[0] += 1),
        ),
        (
            "pending action envelope",
            Box::new(|s| s.scheduler.pending_metabolic[0].envelopes[0].action_ordinal = 1),
        ),
        (
            "divide request",
            Box::new(|s| s.scheduler.divide_requests.push(1)),
        ),
        (
            "heading",
            Box::new(|s| s.scheduler.headings[0].heading_raw += 1),
        ),
        (
            "pending attach timer",
            Box::new(|s| s.scheduler.pending_attach[0].tick -= 1),
        ),
        (
            "pending hgt",
            Box::new(|s| s.scheduler.pending_hgt[0].donor_cell_id = 1),
        ),
        (
            "reinforcement timer",
            Box::new(|s| s.scheduler.combat.as_mut().unwrap().reinforcements[0].expires_tick += 1),
        ),
        (
            "reservation ledger",
            Box::new(|s| {
                s.scheduler.action_state.as_mut().unwrap().reservations[0].amount_raw += 1
            }),
        ),
        (
            "organism component",
            Box::new(|s| s.organisms.components[0].creation_tick += 1),
        ),
        ("organism edge", Box::new(|s| s.organisms.edges.clear())),
        (
            "career record",
            Box::new(|s| {
                s.scheduler.careers.as_mut().unwrap().live[0]
                    .counts
                    .offspring += 1
            }),
        ),
        (
            "career state evicted",
            Box::new(|s| s.scheduler.careers.as_mut().unwrap().evicted += 1),
        ),
        (
            "scoped instruction counter u128",
            Box::new(|s| {
                s.scheduler.long_state.as_mut().unwrap().cell_instructions[0].instructions += 1
            }),
        ),
        (
            "global instruction counter u128",
            Box::new(|s| {
                s.scheduler
                    .long_state
                    .as_mut()
                    .unwrap()
                    .vm_instructions_u128 += 1
            }),
        ),
        (
            "extension counter",
            Box::new(|s| s.scheduler.combat.as_mut().unwrap().punctures += 1),
        ),
    ];

    for (name, mutate) in mutations {
        let mut changed = base.clone();
        mutate(&mut changed);
        let root = changed
            .state_root_v2()
            .unwrap_or_else(|error| panic!("{name}: root failed: {error}"));
        assert_ne!(root.root(), base_root, "mutation `{name}` must change root");
        let report = diff_state_root_v2(&base, &changed).unwrap();
        assert!(!report.equal, "{name}");
        assert!(report.first_leaf_divergence.is_some(), "{name}");
    }

    // Specific first-divergence collection checks.
    let mut age = base.clone();
    age.cells.cells[0].age_ticks += 1;
    assert_eq!(diff_collection(&base, &age), "Cell");

    let mut pending = base.clone();
    pending.scheduler.pending_metabolic[0].envelopes[0].intent =
        ActionIntentV2::Repair { amount: 999 };
    assert_eq!(diff_collection(&base, &pending), "PendingAction");

    let mut reservation = base.clone();
    reservation
        .scheduler
        .action_state
        .as_mut()
        .unwrap()
        .reservations[0]
        .amount_raw += 1;
    assert_eq!(diff_collection(&base, &reservation), "Reservation");

    let mut junction = base.clone();
    junction.scheduler.transmission.as_mut().unwrap().junctions[0].weight_raw += 1;
    assert_eq!(diff_collection(&base, &junction), "TransmissionJunction");

    let mut career = base.clone();
    career.scheduler.careers.as_mut().unwrap().live[0]
        .counts
        .offspring += 1;
    assert_eq!(diff_collection(&base, &career), "CareerRecord");

    // FIFO pending action order is logical: swapping envelopes changes root.
    let mut fifo = base.clone();
    fifo.scheduler.pending_metabolic[0].envelopes.reverse();
    assert_ne!(fifo.state_root_v2().unwrap().root(), base_root);

    let mut counter = base.clone();
    counter
        .scheduler
        .long_state
        .as_mut()
        .unwrap()
        .vm_instructions_u128 += 1;
    assert_eq!(diff_collection(&base, &counter), "InstructionCounter");
}

#[test]
fn v2_root_golden_primitives_and_typed_errors() {
    // Domain separation from v1 descriptors and sim-state hashes.
    let snapshot = WorldSnapshotV2::fixture_v2();
    let root = snapshot.state_root_v2().unwrap();
    assert_eq!(root.algorithm_version(), STATE_ROOT_V2_ALGORITHM_VERSION);
    assert_eq!(STATE_ROOT_V2_ALGORITHM_VERSION, 2);
    assert_eq!(root.algorithm_version(), 2);
    assert_eq!(STATE_ROOT_V2_DOMAIN, b"vitagene-state-root-v2");
    assert_eq!(STATE_ROOT_V2_LEAF_DOMAIN, b"vitagene-state-root-v2/leaf");
    assert_eq!(
        STATE_ROOT_V2_COLLECTION_DOMAIN,
        b"vitagene-state-root-v2/collection"
    );
    assert_ne!(root.root(), snapshot.state_hash().unwrap());
    assert_eq!(root.collections().len(), StateRootCollectionKind::ALL.len());
    for (descriptor, kind) in root.collections().iter().zip(StateRootCollectionKind::ALL) {
        assert_eq!(descriptor.kind, kind);
        assert_eq!(descriptor.schema_version, 1);
    }
    assert_eq!(
        StateRootCollectionKind::from_u16(28),
        Some(StateRootCollectionKind::InstructionCounter)
    );
    assert_eq!(StateRootCollectionKind::from_u16(29), None);
    assert!(StateRootV2::verify_algorithm_version(2).is_ok());
    assert_eq!(
        StateRootV2::verify_algorithm_version(3),
        Err(StateRootV2Error::UnsupportedAlgorithmVersion(3))
    );

    // Builder canonicalizes insertion order; duplicate/typed errors are exact.
    let mut first = StateRootV2Builder::new();
    first
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(2), vec![9])
        .unwrap();
    first
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(1), vec![8])
        .unwrap();
    first
        .add_leaf(
            StateRootCollectionKind::FieldBlock,
            LogicalKeyV2::FieldBlock {
                layer: 0,
                block_y: -1,
                block_x: 0,
            },
            vec![1],
        )
        .unwrap();
    let mut second = StateRootV2Builder::new();
    second
        .add_leaf(
            StateRootCollectionKind::FieldBlock,
            LogicalKeyV2::FieldBlock {
                layer: 0,
                block_y: -1,
                block_x: 0,
            },
            vec![1],
        )
        .unwrap();
    second
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(1), vec![8])
        .unwrap();
    second
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(2), vec![9])
        .unwrap();
    let first_root = first.build().unwrap();
    let second_root = second.build().unwrap();
    assert_eq!(first_root.root(), second_root.root());

    let mut duplicate = StateRootV2Builder::new();
    duplicate
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(1), vec![1])
        .unwrap();
    let err = duplicate
        .add_leaf(StateRootCollectionKind::Cell, LogicalKeyV2::Id(1), vec![2])
        .unwrap_err();
    assert!(matches!(err, StateRootV2Error::DuplicateKey { .. }));

    let mut wrong_key = StateRootV2Builder::new();
    let err = wrong_key
        .add_leaf(
            StateRootCollectionKind::Cell,
            LogicalKeyV2::Singleton,
            vec![1],
        )
        .unwrap_err();
    assert!(matches!(err, StateRootV2Error::NonCanonicalKey { .. }));

    let missing = compute_state_root_v2_from_collections(2, &[]).unwrap_err();
    assert!(matches!(missing, StateRootV2Error::MissingCollection(_)));
    let mut inputs: Vec<StateRootCollectionInputV2> = StateRootCollectionKind::ALL
        .iter()
        .map(|kind| StateRootCollectionInputV2 {
            kind: *kind,
            schema_version: 1,
            leaves: Vec::new(),
        })
        .collect();
    inputs.push(inputs[0].clone());
    let duplicate_collection = compute_state_root_v2_from_collections(2, &inputs).unwrap_err();
    assert!(matches!(
        duplicate_collection,
        StateRootV2Error::DuplicateCollection(_)
    ));
    let mut bad_schema = StateRootCollectionKind::ALL
        .iter()
        .map(|kind| StateRootCollectionInputV2 {
            kind: *kind,
            schema_version: 1,
            leaves: Vec::new(),
        })
        .collect::<Vec<_>>();
    bad_schema[0].schema_version = 2;
    let err = compute_state_root_v2_from_collections(2, &bad_schema).unwrap_err();
    assert!(matches!(
        err,
        StateRootV2Error::UnsupportedCollectionSchemaVersion { .. }
    ));

    // Invalid snapshots fail with typed errors (duplicate cell id, dangling
    // phenotype reference, unsupported scheduler extension version).
    let mut duplicate_cell = fixture_with_cells();
    let dup = duplicate_cell.cells.cells[0].clone();
    duplicate_cell.cells.cells.push(dup);
    assert!(matches!(
        duplicate_cell.state_root_v2(),
        Err(StateRootV2Error::Protocol(_))
    ));
    let mut dangling = fixture_with_cells();
    dangling.scheduler.phenotype = Some(SchedulerPhenotypeV2 {
        envelope_build_energy_spent_raw: 0,
        envelope_maint_paid_raw: 0,
        envelope_maint_unpaid_ticks: 0,
        envelope_thickness_degraded_q16: 0,
        envelope_repair_energy_spent_raw: 0,
        cells: vec![CellEnvelopeStateV2 {
            cell_id: 99,
            envelope_q16: 0,
            envelope_integrity_q16: 65_536,
            phenotype_maintained: false,
        }],
        pigment_maint_paid_raw: 0,
        pigment_maint_unpaid_ticks: 0,
        photodamage_applied_raw: 0,
        toxin_damage_applied_raw: 0,
        puncture_attempts: 0,
        puncture_damage_applied_raw: 0,
        digest_damage_applied_raw: 0,
    });
    assert!(matches!(
        dangling.state_root_v2(),
        Err(StateRootV2Error::InvalidLogicalState(_))
    ));

    let mut scheduler = WorldSnapshotV2::fixture_v2().scheduler;
    scheduler.tick = 5;
    let header_len = scheduler.encode_payload().unwrap().len();
    scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 1,
        vm_instructions_u128: 2,
        cell_instructions: vec![],
    });
    let mut payload = scheduler.encode_payload().unwrap();
    assert_eq!(payload[header_len], 12);
    payload[header_len] = 99;
    let err = SchedulerStateV2::decode_payload(&payload).unwrap_err();
    assert!(matches!(
        err,
        vitagene_protocol::ProtocolError::InvalidPayload(_)
    ));
}

fn fixture_with_cells() -> WorldSnapshotV2 {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.cells.next_cell_id = 2;
    snapshot.cells.cells = vec![CellStateV2 {
        id: 1,
        genome: 1,
        position_x_raw: 0,
        position_y_raw: 0,
        velocity_x_raw: 0,
        velocity_y_raw: 0,
        radius_raw: 65_536,
        energy_raw: 1,
        n_raw: 0,
        f_raw: 0,
        b_raw: 1,
        m_raw: 1,
        d_raw: 0,
        x_raw: 0,
        age_ticks: 0,
        birth_tick: 0,
        birth_depth: 0,
        membrane_integrity_raw: 65_536,
        damage_raw: 0,
        light_accumulator_raw: 0,
        alive: true,
        lifecycle: CellLifecycleV2::Active,
        bond_slots: vec![None; V2_CELL_BOND_SLOTS],
    }];
    snapshot.genomes.next_id = 2;
    snapshot.genomes.entries = vec![GenomeEntryV2 {
        id: 1,
        digest: [0x44; 32],
        bytes: vec![1, 2, 3],
    }];
    snapshot
}

#[test]
fn v2_root_covers_age_u64_boundaries_and_first_divergence_report() {
    let mut snapshot = fixture_with_cells();
    snapshot.cells.cells[0].age_ticks = 0;
    let r0 = snapshot.state_root_v2().unwrap();
    snapshot.cells.cells[0].age_ticks = u64::from(u32::MAX);
    let r_max_u32 = snapshot.state_root_v2().unwrap();
    snapshot.cells.cells[0].age_ticks = u64::from(u32::MAX) + 1;
    let r_above = snapshot.state_root_v2().unwrap();
    snapshot.cells.cells[0].age_ticks = u64::MAX;
    let r_max = snapshot.state_root_v2().unwrap();
    assert_ne!(r0.root(), r_max_u32.root());
    assert_ne!(r_max_u32.root(), r_above.root());
    assert_ne!(r_above.root(), r_max.root());

    let mut left = fixture_with_cells();
    let mut right = fixture_with_cells();
    right.cells.cells[0].age_ticks = 5;
    left.cells.cells[0].age_ticks = 0;
    let report = diff_state_root_v2(&left, &right).unwrap();
    assert!(!report.equal);
    assert_eq!(
        report
            .first_collection_divergence
            .as_ref()
            .unwrap()
            .collection_name,
        "Cell"
    );
    let leaf = report.first_leaf_divergence.as_ref().unwrap();
    assert_eq!(leaf.collection_name, "Cell");
    assert_eq!(leaf.key, LogicalKeyV2::Id(1));
    assert_eq!(leaf.key_hex, "0100000000000000");
    assert_eq!(leaf.divergence, "value_changed");
    assert!(leaf.left_leaf_digest.is_some());
    assert!(leaf.right_leaf_digest.is_some());
    assert_eq!(report.honesty_caveat, STATE_ROOT_V2_DIFF_HONESTY_CAVEAT);
    let json = report.to_json_pretty();
    assert!(json.contains("\"collection\": \"Cell\""));
    assert!(json.contains("\"schema\": \"vitagene.state-root-v2.diff\""));
    let text = report.to_text();
    assert!(text.contains("first_leaf_divergence"));
    let equal_report = diff_state_root_v2(&left, &left).unwrap();
    assert!(equal_report.equal);
    assert!(equal_report.first_leaf_divergence.is_none());
    assert!(equal_report.first_collection_divergence.is_none());

    // Missing/extra leaf reporting.
    let mut extra = fixture_with_cells();
    extra.scheduler.divide_requests.push(1);
    let report = diff_state_root_v2(&left, &extra).unwrap();
    assert_eq!(
        report.first_leaf_divergence.as_ref().unwrap().divergence,
        "missing_in_left"
    );
    let report = diff_state_root_v2(&extra, &left).unwrap();
    assert_eq!(
        report.first_leaf_divergence.as_ref().unwrap().divergence,
        "missing_in_right"
    );
}

#[test]
fn v2_section_roundtrip_preserves_age_u64_and_long_state_and_root() {
    let mut snapshot = fixture_with_cells();
    snapshot.cells.cells[0].age_ticks = u64::from(u32::MAX) + 7;
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 5,
        vm_instructions_u128: u128::from(u64::MAX) + 9,
        cell_instructions: vec![CellInstructionCounterV2 {
            cell_id: 1,
            instructions: u128::MAX,
        }],
    });
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(vitagene_protocol::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let decoded = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(decoded, snapshot);
    assert_eq!(decoded.cells.cells[0].age_ticks, u64::from(u32::MAX) + 7);
    assert_eq!(
        decoded
            .scheduler
            .long_state
            .as_ref()
            .unwrap()
            .vm_instructions_u128,
        u128::from(u64::MAX) + 9
    );
    let root = snapshot.state_root_v2().unwrap();
    let decoded_root = decoded.state_root_v2().unwrap();
    assert_eq!(decoded_root.root(), root.root());
    assert_eq!(decoded_root.collections(), root.collections());
    // Legacy VGSTATE1 descriptor hash changes with the new section payload,
    // while the logical root remains deterministic.
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    manifest.verify_state_hash().unwrap();
}

#[test]
fn v2_root_field_blocks_are_dense_fixed_64x64_and_signed_sorted() {
    let mut snapshot = fixture_with_cells();
    snapshot.world_config.geometry.width_cells = 130;
    snapshot.world_config.geometry.height_cells = 66;
    snapshot.fields.width = 130;
    snapshot.fields.height = 66;
    let cells = 130 * 66;
    for (index, channel) in snapshot.fields.channels.iter_mut().enumerate() {
        channel.current_raw = vec![index as i32; cells];
        channel.next_raw = vec![0; cells];
    }
    snapshot.fields.flow = vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; cells];
    snapshot.fields.organic_fuel = vec![0; cells];
    snapshot.fields.organic_detritus = vec![0; cells];
    // 7 channels * 2 buffers + flow + 2 organic = 17 layers; 3 x-blocks * 2 y-blocks.
    snapshot.fields.channels[0].current_raw[129 * 64 + 129] = 777;
    let root = snapshot.state_root_v2().unwrap();
    let blocks = root
        .collection(StateRootCollectionKind::FieldBlock)
        .unwrap();
    assert_eq!(blocks.leaf_count, 17 * 3 * 2);
    // Changing config chunk_size (runtime layout) keeps the root identical.
    let mut other_layout = snapshot.clone();
    other_layout.world_config.geometry.chunk_size = 130;
    assert_eq!(other_layout.state_root_v2().unwrap().root(), root.root());
    // Mutating one deep cell in the last block changes the root.
    let mut mutated = snapshot.clone();
    mutated.fields.channels[0].current_raw[129 * 64 + 129] += 1;
    assert_ne!(mutated.state_root_v2().unwrap().root(), root.root());

    // Low-level builder: signed block coordinates sort numerically (-2 < -1 < 1).
    let mut builder = StateRootV2Builder::new();
    for x in [1i64, -2, 0, -1] {
        builder
            .add_leaf(
                StateRootCollectionKind::FieldBlock,
                LogicalKeyV2::FieldBlock {
                    layer: 1,
                    block_y: 1,
                    block_x: x,
                },
                x.to_le_bytes().to_vec(),
            )
            .unwrap();
    }
    let built = builder.build().unwrap();
    let expected_key = LogicalKeyV2::FieldBlock {
        layer: 1,
        block_y: 1,
        block_x: -2,
    };
    assert_eq!(
        expected_key.encode(),
        [
            1u16.to_le_bytes().as_slice(),
            1i64.to_le_bytes().as_slice(),
            (-2i64).to_le_bytes().as_slice()
        ]
        .concat()
    );
    assert_eq!(
        built
            .collection(StateRootCollectionKind::FieldBlock)
            .unwrap()
            .leaf_count,
        4
    );
}

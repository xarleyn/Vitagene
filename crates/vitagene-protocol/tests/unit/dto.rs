use super::*;

fn sample_cell_page() -> CellPageV1 {
    CellPageV1 {
        schema_version: 1,
        start_id: 0,
        ids: vec![1, 2],
        pos_x_q16_16: vec![10, 20],
        pos_y_q16_16: vec![30, 40],
        vel_x_q16_16: vec![0, 1],
        vel_y_q16_16: vec![0, -1],
        orientation_q16_16: vec![0, 65536],
        age_ticks: vec![5, 6],
        integrity_q16_16: vec![65536, 65536],
        energy_q16_16: vec![100, 200],
        resources_q16_16: vec![7, 8],
        phenotype_q16_16: vec![9, 10],
        genome_digests: vec![Digest([1; 32]), Digest([2; 32])],
    }
}

#[test]
fn cell_page_roundtrip_and_rejections() {
    let page = sample_cell_page();
    let bytes = page.encode_payload().unwrap();
    assert_eq!(CellPageV1::decode_payload(&bytes).unwrap(), page);

    let mut unsorted = page.clone();
    unsorted.ids = vec![2, 1];
    assert_eq!(
        unsorted.encode_payload().unwrap_err(),
        ProtocolError::NonCanonicalOrdering("page ids")
    );

    let mut dup = page.clone();
    dup.ids = vec![1, 1];
    assert_eq!(
        dup.encode_payload().unwrap_err(),
        ProtocolError::DuplicateEntry("page ids")
    );

    let mut bad_range = page.clone();
    bad_range.start_id = 1;
    assert!(matches!(
        bad_range.encode_payload().unwrap_err(),
        ProtocolError::InvalidPayload(_)
    ));
    bad_range.start_id = 0;
    bad_range.ids = vec![1, 4096];
    assert!(matches!(
        bad_range.encode_payload().unwrap_err(),
        ProtocolError::InvalidPayload(_)
    ));

    let mut bad_col = page.clone();
    bad_col.energy_q16_16.pop();
    assert!(matches!(
        bad_col.encode_payload().unwrap_err(),
        ProtocolError::InvalidPayload(_)
    ));

    let empty = CellPageV1::empty(4096);
    let empty_bytes = empty.encode_payload().unwrap();
    assert_eq!(CellPageV1::decode_payload(&empty_bytes).unwrap(), empty);
    assert_eq!(empty.logical_key(), 4096u64.to_le_bytes());
}

#[test]
fn vm_bond_field_genome_roundtrip() {
    let vm = VmPageV1 {
        schema_version: 1,
        start_id: 0,
        ids: vec![1],
        ip: vec![4],
        active_gene: vec![2],
        exec_state: vec![0],
        fuel_q16_16: vec![123],
        timers: vec![9],
        memory: vec![vec![1, 2, 3]],
        epigenome: vec![vec![4, 5]],
    };
    let bytes = vm.encode_payload().unwrap();
    assert_eq!(VmPageV1::decode_payload(&bytes).unwrap(), vm);

    let bond = BondPageV1 {
        schema_version: 1,
        start_id: 0,
        ids: vec![3],
        cell_a: vec![1],
        cell_b: vec![2],
        rest_length_q16_16: vec![65536],
        stiffness_q16_16: vec![32768],
        transport_state: vec![1],
        pending_signals: vec![2],
        flags: vec![0],
    };
    let bytes = bond.encode_payload().unwrap();
    assert_eq!(BondPageV1::decode_payload(&bytes).unwrap(), bond);

    let mut bad_bond = bond.clone();
    bad_bond.cell_a = vec![2];
    bad_bond.cell_b = vec![1];
    assert!(matches!(
        bad_bond.encode_payload().unwrap_err(),
        ProtocolError::InvalidPayload(_)
    ));

    let mut tile = FieldTileV1::zeros(1, 2, -3, 4);
    tile.values_q16_16[0] = 65536;
    tile.values_q16_16[FIELD_TILE_VALUES - 1] = -1;
    let bytes = tile.encode_payload().unwrap();
    assert_eq!(bytes.len(), 14 + FIELD_TILE_VALUES * 4);
    assert_eq!(FieldTileV1::decode_payload(&bytes).unwrap(), tile);
    assert_eq!(tile.logical_key().len(), 12);
    let mut bad_tile = tile.clone();
    bad_tile.values_q16_16.pop();
    assert!(matches!(
        bad_tile.encode_payload().unwrap_err(),
        ProtocolError::InvalidPayload(_)
    ));

    let genome = GenomeV1::new(1, vec![0xde, 0xad, 0xbe, 0xef]);
    let bytes = genome.encode_payload().unwrap();
    assert_eq!(GenomeV1::decode_payload(&bytes).unwrap(), genome);
    assert_eq!(genome.logical_key().len(), 36);
    assert_ne!(
        genome.logical_key(),
        GenomeV1::new(2, genome.genome_bytes.clone()).logical_key()
    );
}

#[test]
fn rng_scheduler_physics_evolution_canonicalize_maps() {
    let rng = RngStateV1 {
        schema_version: 1,
        algorithm_id: 1,
        algorithm_version: 1,
        streams: vec![
            RngStreamV1 {
                stream_id: 2,
                state: [2; 4],
                counter: 20,
            },
            RngStreamV1 {
                stream_id: 1,
                state: [1; 4],
                counter: 10,
            },
        ],
    };
    let mut rng_sorted = rng.clone();
    rng_sorted.streams.reverse();
    let b1 = rng.encode_payload().unwrap();
    assert_eq!(b1, rng_sorted.encode_payload().unwrap());
    let decoded = RngStateV1::decode_payload(&b1).unwrap();
    assert_eq!(decoded.streams[0].stream_id, 1);
    assert_eq!(decoded.streams[1].stream_id, 2);

    let sched = SchedulerStateV1 {
        schema_version: 1,
        tick: 10,
        sim_time_q32_32: 10 * (1 << 32),
        phase: 0,
        accumulators: vec![
            PhaseAccumulatorV1 {
                subsystem: 2,
                value: 5,
            },
            PhaseAccumulatorV1 {
                subsystem: 1,
                value: 7,
            },
        ],
        scheduled_events: vec![
            ScheduledEventV1 {
                due_tick: 12,
                sequence: 2,
                subsystem: 1,
                payload: vec![2],
            },
            ScheduledEventV1 {
                due_tick: 12,
                sequence: 1,
                subsystem: 1,
                payload: vec![1],
            },
        ],
        next_cell_id: 100,
        next_bond_id: 200,
        next_organism_id: 300,
        next_lineage_id: 400,
        next_event_seq: 3,
    };
    let mut sched_sorted = sched.clone();
    sched_sorted.accumulators.reverse();
    sched_sorted.scheduled_events.reverse();
    let b1 = sched.encode_payload().unwrap();
    assert_eq!(b1, sched_sorted.encode_payload().unwrap());
    let decoded = SchedulerStateV1::decode_payload(&b1).unwrap();
    assert_eq!(decoded.accumulators[0].subsystem, 1);
    assert_eq!(decoded.scheduled_events[0].sequence, 1);

    let physics = PhysicsStateV1 {
        schema_version: 1,
        solver_version: 1,
        warm_start_impulses: vec![
            PhysicsImpulseV1 {
                bond_id: 2,
                normal_impulse_q16_16: 1,
                tangent_impulse_q16_16: 2,
            },
            PhysicsImpulseV1 {
                bond_id: 1,
                normal_impulse_q16_16: 3,
                tangent_impulse_q16_16: 4,
            },
        ],
    };
    let mut physics_sorted = physics.clone();
    physics_sorted.warm_start_impulses.reverse();
    let bytes = physics.encode_payload().unwrap();
    assert_eq!(bytes, physics_sorted.encode_payload().unwrap());
    let decoded = PhysicsStateV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded.warm_start_impulses[0].bond_id, 1);

    let evolution = EvolutionStateV1 {
        schema_version: 1,
        median_depth_high_water_q16_16: Some(4 * 65536),
        max_depth_high_water: 9,
        detectors: vec![
            MilestoneDetectorV1 {
                detector_id: 2,
                armed: true,
                last_fired_tick: Some(50),
                observed_peak_q16_16: Some(100),
                cooldown_until_tick: 1050,
            },
            MilestoneDetectorV1 {
                detector_id: 1,
                armed: false,
                last_fired_tick: None,
                observed_peak_q16_16: None,
                cooldown_until_tick: 0,
            },
        ],
    };
    let mut evolution_sorted = evolution.clone();
    evolution_sorted.detectors.reverse();
    let bytes = evolution.encode_payload().unwrap();
    assert_eq!(bytes, evolution_sorted.encode_payload().unwrap());
    let decoded = EvolutionStateV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded.detectors[0].detector_id, 1);

    // Duplicate map keys are rejected, not silently collapsed.
    let mut bad_rng = rng.clone();
    bad_rng.streams.push(RngStreamV1 {
        stream_id: 1,
        state: [0; 4],
        counter: 0,
    });
    assert_eq!(
        bad_rng.encode_payload().unwrap_err(),
        ProtocolError::DuplicateEntry("rng streams")
    );
}

#[test]
fn segments_roundtrip() {
    let lineage = LineageSegmentV1 {
        schema_version: 1,
        segment_id: 5,
        sealed: true,
        records: vec![
            LineageRecordV1 {
                lineage_id: 2,
                parent_lineage_id: Some(1),
                birth_tick: 10,
                birth_depth: 1,
                genome_digest: Digest([7; 32]),
                mutation_count: 3,
            },
            LineageRecordV1 {
                lineage_id: 1,
                parent_lineage_id: None,
                birth_tick: 0,
                birth_depth: 0,
                genome_digest: Digest([6; 32]),
                mutation_count: 0,
            },
        ],
    };
    let bytes = lineage.encode_payload().unwrap();
    let decoded = LineageSegmentV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded.records[0].lineage_id, 1);

    let journal = JournalSegmentV1 {
        schema_version: 1,
        segment_id: 9,
        sealed: true,
        first_sequence: 1,
        records: vec![
            JournalRecordV1 {
                tick: 10,
                phase: 1,
                sequence: 2,
                kind: 3,
                payload: vec![9, 8],
            },
            JournalRecordV1 {
                tick: 5,
                phase: 0,
                sequence: 1,
                kind: 1,
                payload: vec![],
            },
        ],
    };
    let bytes = journal.encode_payload().unwrap();
    let decoded = JournalSegmentV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded.records[0].sequence, 1);

    let analytics = AnalyticsSegmentV1 {
        schema_version: 1,
        segment_id: 4,
        payload: vec![1, 2, 3, 4],
    };
    let bytes = analytics.encode_payload().unwrap();
    assert_eq!(
        AnalyticsSegmentV1::decode_payload(&bytes).unwrap(),
        analytics
    );
}

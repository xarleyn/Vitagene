use super::*;

#[test]
fn fixture_v2_roundtrips_through_manifest_and_payloads() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 12);
    assert!(sections.iter().all(|s| s.schema_version == 2));
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    manifest.verify_state_hash().unwrap();
    let bytes = manifest.encode_payload().unwrap();
    let decoded = ManifestV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, manifest);

    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&decoded, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(
        restored.state_hash().unwrap(),
        snapshot.state_hash().unwrap()
    );
}

#[test]
fn v2_payloads_reject_truncation_trailing_bytes_and_wrong_version() {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().unwrap();
    for section in &sections {
        let payload = &section.canonical_payload;
        for cut in [0, 1, payload.len() / 2, payload.len() - 1] {
            if cut >= payload.len() {
                continue;
            }
            let result = match section.kind {
                ObjectKind::WorldConfig => {
                    WorldConfigV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::SchedulerState => {
                    SchedulerStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::CellPage => CellPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::VmPage => VmPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::BondPage => BondPageV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::FieldTile => FieldStateV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::Genome => GenomeStoreV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::RngState => RngStateV2::decode_payload(&payload[..cut]).map(|_| ()),
                ObjectKind::LineageSegment => {
                    LineageStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::PhysicsState => {
                    PhysicsStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::EvolutionState => {
                    OrganismStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                ObjectKind::JournalSegment => {
                    ReplayStateV2::decode_payload(&payload[..cut]).map(|_| ())
                }
                other => panic!("unexpected fixture section kind {other}"),
            };
            assert!(result.is_err(), "truncated v2 payload should fail");
        }
        let mut extended = payload.clone();
        extended.push(0);
        let result = match section.kind {
            ObjectKind::WorldConfig => WorldConfigV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::SchedulerState => SchedulerStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::CellPage => CellPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::VmPage => VmPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::BondPage => BondPageV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::FieldTile => FieldStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::Genome => GenomeStoreV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::RngState => RngStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::LineageSegment => LineageStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::PhysicsState => PhysicsStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::EvolutionState => OrganismStateV2::decode_payload(&extended).map(|_| ()),
            ObjectKind::JournalSegment => ReplayStateV2::decode_payload(&extended).map(|_| ()),
            other => panic!("unexpected fixture section kind {other}"),
        };
        assert_eq!(result.unwrap_err(), ProtocolError::TrailingBytes(1));

        let mut bad_version = payload.clone();
        bad_version[0..2].copy_from_slice(&1u16.to_le_bytes());
        assert!(matches!(
            WorldConfigV2::decode_payload(&bad_version),
            Err(ProtocolError::UnsupportedSnapshotSchemaVersion(1))
        ));
    }
}

#[test]
fn v2_state_hash_changes_with_state_and_is_order_independent() {
    let base = WorldSnapshotV2::fixture_v2();
    let hash = base.state_hash().unwrap();
    let mut changed = base.clone();
    changed.scheduler.tick = 7;
    changed.scheduler.sim_state_hash = Digest::from_bytes([0x99; 32]);
    assert_ne!(hash, changed.state_hash().unwrap());

    let mut sections = base.encode_sections().unwrap();
    sections.reverse();
    let params = fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None);
    let m1 = base
        .build_manifest(&base.encode_sections().unwrap(), params.clone())
        .unwrap();
    let m2 = base.build_manifest(&sections, params).unwrap();
    assert_eq!(m1, m2);
}

#[test]
fn signaling_extension_and_extra_field_layers_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    // Default fixture omits the additive signaling extension.
    assert!(snapshot.world_config.signaling.is_none());
    let mut emit_routes = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    emit_routes[0] = 0;
    emit_routes[1] = 1;
    let mut receive_slots = vec![V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    receive_slots[0] = 1;
    receive_slots[1] = 0;
    snapshot.world_config.signaling = Some(SignalingConfigV2 {
        channel_count: 2,
        channel_rates: vec![
            None,
            Some(SignalChannelRateV2 {
                diffusion_rate_raw: 16_384,
                decay_rate_raw: 32_768,
            }),
        ],
        emit_routes,
        receive_slots,
    });
    snapshot.fields.channels.push(FieldChannelBufferV2 {
        channel_index: V2_FIELD_CHANNEL_COUNT as u8,
        current_raw: vec![1, 2, 3, 4],
        next_raw: vec![5, 6, 7, 8],
    });
    snapshot.fields.chemistry_cumulative_sinks_raw.push(99);

    let sections = snapshot.encode_sections().unwrap();
    assert_eq!(sections.len(), 12);
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);
    // Unknown extension version is rejected explicitly; legacy encoding is
    // exactly the prefix of the extended encoding plus the marker byte.
    let mut payload = snapshot.world_config.encode_payload().unwrap();
    let mut legacy = snapshot.world_config.clone();
    legacy.signaling = None;
    let legacy_payload = legacy.encode_payload().unwrap();
    let marker_offset = legacy_payload.len();
    assert_eq!(payload[marker_offset], 1);
    payload[marker_offset] = 9;
    assert!(WorldConfigV2::decode_payload(&payload).is_err());
    assert!(
        WorldConfigV2::decode_payload(&legacy.encode_payload().unwrap())
            .unwrap()
            .signaling
            .is_none()
    );
}

#[test]
fn combat_config_and_scheduler_combat_extensions_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.world_config.combat.is_none());
    assert!(snapshot.scheduler.combat.is_none());
    let base_config_payload = snapshot.world_config.encode_payload().unwrap();

    snapshot.world_config.combat = Some(CombatConfigV2 {
        puncture_cost_raw: 2048,
        puncture_damage_raw: 32_768,
        digest_cost_raw: 1024,
        digest_max_dose_raw: 65_536,
        digest_damage_raw: 16_384,
        digest_energy_raw: 49_152,
        digest_heat_divisor: 4,
        digest_biomass_ratio: 2,
        reinforce_base_cost_raw: 512,
        reinforce_per_amount_cost_raw: 512,
        reinforce_max_amount_raw: 65_536,
        reinforce_duration_ticks: 90,
        toxin_excretion_base_cost_raw: 256,
        toxin_excretion_per_q_cost_raw: 512,
        toxin_excretion_max_raw: 65_536,
        toxin_damage_per_q_tick_raw: 1024,
    });
    snapshot.scheduler.combat = Some(SchedulerCombatV2 {
        punctures: 3,
        digests: 2,
        reinforces: 1,
        toxin_excretions: 4,
        toxin_excreted_raw: 131_072,
        toxin_damage_raw: 4_096,
        damage_mitigated_raw: 512,
        puncture_energy_spent_raw: 6_144,
        digest_energy_spent_raw: 2_048,
        reinforce_energy_spent_raw: 768,
        toxin_excretion_energy_spent_raw: 1_024,
        tissue: Vec::new(),
        reinforcements: vec![
            ReinforcementV2 {
                cell_id: 1,
                amount_raw: 16_384,
                expires_tick: 120,
            },
            ReinforcementV2 {
                cell_id: 4,
                amount_raw: 32_768,
                expires_tick: 180,
            },
        ],
    });
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);

    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        &config_payload[..base_config_payload.len()],
        &base_config_payload[..]
    );
    assert_eq!(config_payload[base_config_payload.len()], 2);
    let decoded = WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded.combat, snapshot.world_config.combat);

    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    let decoded_scheduler = SchedulerStateV2::decode_payload(&scheduler_payload).unwrap();
    assert_eq!(decoded_scheduler.combat, snapshot.scheduler.combat);

    // Unsorted or zero-amount reinforcements are rejected on encode.
    let mut bad = snapshot.scheduler.combat.clone().unwrap();
    bad.reinforcements.reverse();
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
    let mut bad = snapshot.scheduler.combat.clone().unwrap();
    bad.reinforcements[0].amount_raw = 0;
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
}

#[test]
fn surface_config_and_scheduler_surface_extensions_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.world_config.surface.is_none());
    assert!(snapshot.scheduler.surface.is_none());
    let base_config_payload = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    snapshot.world_config.surface = Some(SurfaceConfigV2 {
        surface_sensor_radius_raw: 5 * 65_536,
        compatibility_enabled: true,
        attach_min_similarity_raw: 32_768,
        exchange_min_similarity_raw: 32_768,
        puncture_min_similarity_raw: 49_152,
        digest_min_similarity_raw: 16_384,
    });
    snapshot.scheduler.surface = Some(SchedulerSurfaceV2 {
        surface_compatibility_rejections: 3,
        attach_surface_rejections: 1,
        exchange_surface_rejections: 1,
        immune_rejections: 1,
        markers: vec![
            SurfaceMarkerV2 {
                cell_id: 1,
                identity_hash: Digest::from_bytes([0xAA; 32]),
            },
            SurfaceMarkerV2 {
                cell_id: 2,
                identity_hash: Digest::from_bytes([0xBB; 32]),
            },
        ],
    });
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);
    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        &config_payload[..base_config_payload.len()],
        &base_config_payload[..]
    );
    assert_eq!(config_payload[base_config_payload.len()], 3);
    let decoded = WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded.surface, snapshot.world_config.surface);
    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        &scheduler_payload[..base_scheduler_payload.len()],
        &base_scheduler_payload[..]
    );
    assert_eq!(scheduler_payload[base_scheduler_payload.len()], 2);
    let decoded_scheduler = SchedulerStateV2::decode_payload(&scheduler_payload).unwrap();
    assert_eq!(decoded_scheduler.surface, snapshot.scheduler.surface);
    // Invalid surface config and unsorted markers are rejected.
    let mut bad = snapshot.world_config.clone();
    if let Some(surface) = &mut bad.surface {
        surface.surface_sensor_radius_raw = 0;
    }
    assert!(bad.encode_payload().is_err());
    let mut bad = snapshot.scheduler.surface.clone().unwrap();
    bad.markers.reverse();
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
}

#[test]
fn abiotic_config_and_scheduler_extensions_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.world_config.abiotic.is_none());
    assert!(snapshot.scheduler.abiotic.is_none());
    let base_config_payload = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    snapshot.world_config.abiotic = Some(AbioticConfigV2 {
        decomposition_rate_raw: 512,
        oxygen_uniform_raw: 65_536,
        carbon_dioxide_uniform_raw: 32_768,
        toxin_patches: Some(FieldPatchPatternV2 {
            seed: 7,
            count: 2,
            radius: 3,
            inside_raw: 65_536,
            outside_raw: 0,
        }),
        temperature_patches: None,
        temperature_cycle: Some(TemperatureCycleV2 {
            period_ticks: 24,
            high_ticks: 12,
            high_level_raw: 32_768,
            low_level_raw: -32_768,
        }),
        temperature_reference_raw: 0,
        temperature_safe_min_raw: -65_536,
        temperature_safe_max_raw: 65_536,
        temperature_reaction_min_factor_raw: 32_768,
        temperature_maintenance_slope_raw: 32_768,
        temperature_damage_per_span_raw: 512,
    });
    snapshot.scheduler.abiotic = Some(SchedulerAbioticV2 {
        decomposition_processed_raw: 1_048_576,
        thermal_damage_raw: 4_096,
        metabolic_temperature_deferred: 3,
    });
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);

    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        &config_payload[..base_config_payload.len()],
        &base_config_payload[..]
    );
    assert_eq!(config_payload[base_config_payload.len()], 5);
    let decoded = WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded.abiotic, snapshot.world_config.abiotic);
    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        &scheduler_payload[..base_scheduler_payload.len()],
        &base_scheduler_payload[..]
    );
    assert_eq!(scheduler_payload[base_scheduler_payload.len()], 4);
    let decoded_scheduler = SchedulerStateV2::decode_payload(&scheduler_payload).unwrap();
    assert_eq!(decoded_scheduler.abiotic, snapshot.scheduler.abiotic);

    let mut bad_config = snapshot.world_config.clone();
    if let Some(abiotic) = &mut bad_config.abiotic {
        abiotic.decomposition_rate_raw = 65_537;
    }
    assert!(bad_config.encode_payload().is_err());
    let mut bad_scheduler = snapshot.scheduler.clone();
    if let Some(abiotic) = &mut bad_scheduler.abiotic {
        abiotic.decomposition_processed_raw = -1;
    }
    assert!(bad_scheduler.encode_payload().is_err());
}

#[test]
fn transmission_config_and_scheduler_extensions_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    assert!(snapshot.world_config.transmission.is_none());
    assert!(snapshot.scheduler.transmission.is_none());
    let base_config_payload = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    snapshot.world_config.transmission = Some(TransmissionConfigV2 {
        enabled: true,
        emit_channel: 1,
        receive_slot: 2,
        default_weight_raw: 65_536,
        min_weight_raw: -131_072,
        max_weight_raw: 131_072,
        threshold_raw: 65_536,
        delay_ticks: 3,
        max_delay_ticks: 16,
        decay_rate_raw: 8_192,
        potential_cap_raw: 262_144,
        max_impulse_strength_raw: 262_144,
        maintenance_cost_per_side_raw: 8,
        transmit_cost_raw: 64,
        plasticity_rate_raw: 4_096,
        plasticity_cost_raw: 32,
        max_pending_impulses: 8,
    });
    snapshot.scheduler.transmission = Some(SchedulerTransmissionV2 {
        transmission_emits: 2,
        transmission_impulses_queued: 3,
        transmission_impulses_delivered: 2,
        transmission_impulses_dropped: 0,
        transmission_fires: 1,
        transmission_plasticity_updates: 2,
        transmission_plasticity_strengthened: 1,
        transmission_plasticity_weakened: 1,
        transmission_rejections: 1,
        transmission_energy_spent_raw: 128,
        transmission_maintenance_charged: 4,
        transmission_maintenance_energy_spent_raw: 32,
        transmission_plasticity_energy_spent_raw: 64,
        junctions: vec![JunctionStateV2 {
            bond_id: 1,
            weight_raw: 69_632,
            threshold_raw: 65_536,
            delay_ticks: 3,
            decay_rate_raw: 8_192,
            a_to_b: TransmissionDirectionV2 {
                potential_raw: 32_768,
                pending: vec![
                    TransmissionImpulseV2 {
                        due_tick: 7,
                        amplitude_raw: 65_536,
                    },
                    TransmissionImpulseV2 {
                        due_tick: 9,
                        amplitude_raw: 69_632,
                    },
                ],
            },
            b_to_a: TransmissionDirectionV2 {
                potential_raw: -16_384,
                pending: Vec::new(),
            },
        }],
    });
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.state_hash().unwrap(), manifest.state_hash);

    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        &config_payload[..base_config_payload.len()],
        &base_config_payload[..]
    );
    assert_eq!(config_payload[base_config_payload.len()], 4);
    let decoded = WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded.transmission, snapshot.world_config.transmission);
    assert!(decoded.signaling.is_none());
    assert!(decoded.combat.is_none());
    assert!(decoded.surface.is_none());

    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        &scheduler_payload[..base_scheduler_payload.len()],
        &base_scheduler_payload[..]
    );
    assert_eq!(scheduler_payload[base_scheduler_payload.len()], 3);
    let decoded_scheduler = SchedulerStateV2::decode_payload(&scheduler_payload).unwrap();
    assert_eq!(
        decoded_scheduler.transmission,
        snapshot.scheduler.transmission
    );

    // Invalid config bounds and non-canonical/overflowing junction queues reject.
    let mut bad = snapshot.world_config.clone();
    if let Some(tx) = &mut bad.transmission {
        tx.min_weight_raw = tx.max_weight_raw + 1;
    }
    assert!(bad.encode_payload().is_err());
    let mut bad = snapshot.world_config.clone();
    if let Some(tx) = &mut bad.transmission {
        tx.max_pending_impulses = 0;
    }
    assert!(bad.encode_payload().is_err());
    let mut bad = snapshot.scheduler.transmission.clone().unwrap();
    bad.junctions[0].a_to_b.pending.reverse();
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
    let mut bad = snapshot.scheduler.transmission.clone().unwrap();
    bad.junctions[0].a_to_b.pending = (0..=V2_MAX_TRANSMISSION_QUEUE_CAPACITY)
        .map(|index| TransmissionImpulseV2 {
            due_tick: u64::from(index),
            amplitude_raw: 1,
        })
        .collect();
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
    let mut bad = snapshot.scheduler.transmission.clone().unwrap();
    bad.transmission_energy_spent_raw = -1;
    assert!(bad.encode_into(&mut Encoder::new()).is_err());
}
#[test]
fn v2_rejects_v1_manifest_snapshot_version() {
    let snapshot = crate::snapshot::WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections().unwrap();
    let params = crate::snapshot::fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
    let manifest = snapshot.build_manifest(&sections, params).unwrap();
    let payloads = std::collections::BTreeMap::new();
    assert_eq!(
        WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap_err(),
        ProtocolError::UnsupportedSnapshotSchemaVersion(1)
    );
}

#[test]
fn vgen_v2_fidelity_and_mutation_extensions_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    let base_config_payload = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        snapshot.world_config.offspring.fidelity_cost_per_full_raw,
        None
    );
    assert!(snapshot.scheduler.mutation.is_none());
    assert_eq!(
        WorldConfigV2::decode_payload(&base_config_payload).unwrap(),
        snapshot.world_config
    );
    assert_eq!(
        SchedulerStateV2::decode_payload(&base_scheduler_payload).unwrap(),
        snapshot.scheduler
    );

    snapshot.world_config.offspring.fidelity_cost_per_full_raw = Some(12_345);
    snapshot.scheduler.mutation = Some(SchedulerMutationV2 {
        mutation_kind_counts: [1, 2, 3, 4, 5, 6, 7, 8, 9],
        crossover_mutations: 4,
        fidelity_energy_spent_raw: 98_760,
    });
    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(
        &config_payload[..base_config_payload.len()],
        &base_config_payload[..]
    );
    assert_eq!(config_payload[base_config_payload.len()], 6);
    let decoded_config = WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded_config, snapshot.world_config);
    assert_eq!(
        decoded_config.offspring.fidelity_cost_per_full_raw,
        Some(12_345)
    );

    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        &scheduler_payload[..base_scheduler_payload.len()],
        &base_scheduler_payload[..]
    );
    assert_eq!(scheduler_payload[base_scheduler_payload.len()], 5);
    let decoded_scheduler = SchedulerStateV2::decode_payload(&scheduler_payload).unwrap();
    assert_eq!(decoded_scheduler, snapshot.scheduler);

    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_ne!(
        snapshot.state_hash().unwrap(),
        WorldSnapshotV2::fixture_v2().state_hash().unwrap()
    );

    let mut bad_config = snapshot.world_config.clone();
    bad_config.offspring.fidelity_cost_per_full_raw = Some(-1);
    assert!(bad_config.encode_payload().is_err());
    let mut bad_scheduler = snapshot.scheduler.clone();
    if let Some(mutation) = &mut bad_scheduler.mutation {
        mutation.fidelity_energy_spent_raw = -1;
    }
    assert!(bad_scheduler.encode_payload().is_err());
}

#[test]
fn conjugation_v7_config_and_v6_scheduler_extensions_roundtrip() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    let base_config = snapshot.world_config.encode_payload().unwrap();
    let base_scheduler = snapshot.scheduler.encode_payload().unwrap();
    assert!(snapshot.world_config.conjugation.is_none());
    assert!(snapshot.scheduler.conjugation.is_none());

    snapshot.world_config.conjugation = Some(ConjugationConfigV2 {
        enabled: true,
        crossover_cost_raw: 256,
    });
    snapshot.scheduler.conjugation = Some(SchedulerConjugationV2 {
        conjugation_crossovers: 3,
        conjugation_energy_spent_raw: 768,
    });
    let config_payload = snapshot.world_config.encode_payload().unwrap();
    assert_eq!(&config_payload[..base_config.len()], &base_config[..]);
    assert_eq!(config_payload[base_config.len()], 7);
    assert_eq!(
        WorldConfigV2::decode_payload(&config_payload).unwrap(),
        snapshot.world_config
    );

    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        &scheduler_payload[..base_scheduler.len()],
        &base_scheduler[..]
    );
    assert_eq!(scheduler_payload[base_scheduler.len()], 6);
    assert_eq!(
        SchedulerStateV2::decode_payload(&scheduler_payload).unwrap(),
        snapshot.scheduler
    );

    let mut bad_config = snapshot.world_config.clone();
    bad_config.conjugation = Some(ConjugationConfigV2 {
        enabled: true,
        crossover_cost_raw: -1,
    });
    assert!(bad_config.encode_payload().is_err());
    let mut bad_scheduler = snapshot.scheduler.clone();
    bad_scheduler.conjugation = Some(SchedulerConjugationV2 {
        conjugation_crossovers: 1,
        conjugation_energy_spent_raw: -1,
    });
    assert!(bad_scheduler.encode_payload().is_err());
}

#[test]
fn repeated_lineage_events_and_crossover_edges_roundtrip_canonically() {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    let origin = |event_id: u64, genome_id: u64| LineageRecordV2 {
        event_id,
        genome_id,
        parent_genome_ids: Vec::new(),
        edges: Vec::new(),
        mutation_kind: "founder".to_owned(),
        tick: 0,
        cell_id: genome_id,
        lineage_id: 1,
        birth_depth: 0,
        fate: 0,
        genome_digest: None,
    };
    let repeated = |event_id: u64, tick: u64, cell_id: u64| LineageRecordV2 {
        event_id,
        genome_id: 2,
        parent_genome_ids: vec![1],
        edges: vec![LineageEdgeV2 {
            parent_genome_id: 1,
            child_genome_id: 2,
            edge_kind: 0,
        }],
        mutation_kind: "point".to_owned(),
        tick,
        cell_id,
        lineage_id: 1,
        birth_depth: 1,
        fate: 0,
        genome_digest: None,
    };
    let crossover = LineageRecordV2 {
        event_id: 5,
        genome_id: 2,
        parent_genome_ids: vec![1, 3],
        edges: vec![
            LineageEdgeV2 {
                parent_genome_id: 1,
                child_genome_id: 2,
                edge_kind: 2,
            },
            LineageEdgeV2 {
                parent_genome_id: 3,
                child_genome_id: 2,
                edge_kind: 2,
            },
        ],
        mutation_kind: "crossover".to_owned(),
        tick: 3,
        cell_id: 4,
        lineage_id: 1,
        birth_depth: 1,
        fate: 0,
        genome_digest: None,
    };
    snapshot.lineage = LineageStateV2 {
        next_event_id: 6,
        records: vec![
            origin(1, 1),
            repeated(2, 1, 2),
            origin(3, 3),
            repeated(4, 2, 3),
            crossover,
        ],
    };
    let payload = snapshot.lineage.encode_payload().unwrap();
    let decoded = LineageStateV2::decode_payload(&payload).unwrap();
    assert_eq!(decoded, snapshot.lineage);
    assert_eq!(
        decoded
            .records
            .iter()
            .filter(|record| record.genome_id == 2)
            .count(),
        3
    );
    assert_eq!(decoded.records[4].edges.len(), 2);

    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(crate::ids::BranchId::from_u128(1), None),
        )
        .unwrap();
    let payloads: std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored.lineage, snapshot.lineage);
}

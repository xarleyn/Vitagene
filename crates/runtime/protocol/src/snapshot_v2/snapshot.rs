use super::*;
use crate::{DEFAULT_MAX_RAW_OBJECT_BYTES, PAGED_SECTION_SCHEMA, supports_v2_section};

// ---------------------------------------------------------------------------
// Aggregate v2 snapshot
// ---------------------------------------------------------------------------

/// Complete v2 authoritative snapshot DTO.
///
/// Section kinds/logical keys:
/// * `WorldConfig` -> `world_id` bytes
/// * `SchedulerState` -> empty
/// * `CellPage` -> `0u64` LE
/// * `VmPage` -> `0u64` LE
/// * `BondPage` -> `0u64` LE
/// * `FieldTile` -> empty
/// * `Genome` -> empty
/// * `RngState` -> empty
/// * `LineageSegment` -> `0u64` LE
/// * `PhysicsState` -> empty
/// * `EvolutionState` -> empty
/// * `JournalSegment` -> `0u64` LE
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSnapshotV2 {
    pub world_config: WorldConfigV2,
    pub scheduler: SchedulerStateV2,
    pub cells: CellPageV2,
    pub vm: VmPageV2,
    pub bonds: BondPageV2,
    pub fields: FieldStateV2,
    pub genomes: GenomeStoreV2,
    pub rng: RngStateV2,
    pub lineage: LineageStateV2,
    pub physics: PhysicsStateV2,
    pub organisms: OrganismStateV2,
    pub replay: ReplayStateV2,
}

impl WorldSnapshotV2 {
    fn push_section(
        out: &mut Vec<EncodedSection>,
        kind: ObjectKind,
        logical_key: Vec<u8>,
        payload: Vec<u8>,
    ) {
        let object_digest = compute_content_digest(kind, V2_SCHEMA_VERSION, &payload);
        out.push(EncodedSection {
            kind,
            schema_version: V2_SCHEMA_VERSION,
            logical_key,
            object_digest,
            canonical_payload: payload,
            required: true,
        });
    }

    /// Encode all v2 sections canonically, sorted by `(kind, logical_key)`.
    pub fn encode_sections(&self) -> Result<Vec<EncodedSection>, ProtocolError> {
        self.encode_layout(true)
    }

    /// Old repositories could have an explicitly increased single-object
    /// limit. Verify them in their original layout without changing the model.
    pub fn encode_sections_like(
        &self,
        manifest: &ManifestV1,
    ) -> Result<Vec<EncodedSection>, ProtocolError> {
        self.encode_layout(
            manifest
                .sections
                .iter()
                .any(|d| d.schema_version == PAGED_SECTION_SCHEMA),
        )
    }

    fn encode_layout(&self, paging: bool) -> Result<Vec<EncodedSection>, ProtocolError> {
        let mut out = Vec::with_capacity(12);
        let push_large = |out: &mut Vec<EncodedSection>, kind: ObjectKind, payload: Vec<u8>| {
            if paging
                && (payload.len() as u64 > DEFAULT_MAX_RAW_OBJECT_BYTES
                    || (kind == ObjectKind::SchedulerState && self.scheduler.needs_paged_history()))
            {
                pages::split(out, kind, &payload)
            } else {
                Self::push_section(out, kind, Vec::new(), payload);
                Ok(())
            }
        };
        Self::push_section(
            &mut out,
            ObjectKind::WorldConfig,
            self.world_config.logical_key(),
            self.world_config.encode_payload()?,
        );
        push_large(
            &mut out,
            ObjectKind::SchedulerState,
            self.scheduler.encode_for_storage(paging)?,
        )?;
        Self::push_section(
            &mut out,
            ObjectKind::CellPage,
            self.cells.logical_key(),
            self.cells.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::VmPage,
            self.vm.logical_key(),
            self.vm.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::BondPage,
            self.bonds.logical_key(),
            self.bonds.encode_payload()?,
        );
        push_large(
            &mut out,
            ObjectKind::FieldTile,
            self.fields.encode_payload()?,
        )?;
        Self::push_section(
            &mut out,
            ObjectKind::Genome,
            self.genomes.logical_key(),
            self.genomes.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::RngState,
            self.rng.logical_key(),
            self.rng.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::LineageSegment,
            self.lineage.logical_key(),
            self.lineage.encode_payload()?,
        );
        Self::push_section(
            &mut out,
            ObjectKind::PhysicsState,
            self.physics.logical_key(),
            self.physics.encode_payload()?,
        );
        let (history, compact) = self.organisms.encode_for_storage(paging)?;
        if compact {
            pages::split(&mut out, ObjectKind::EvolutionState, &history)?;
        } else {
            push_large(&mut out, ObjectKind::EvolutionState, history)?;
        }
        Self::push_section(
            &mut out,
            ObjectKind::JournalSegment,
            self.replay.logical_key(),
            self.replay.encode_payload()?,
        );
        sort_by_canonical_key(&mut out, |s| (s.kind.as_u16(), s.logical_key.clone()));
        for pair in out.windows(2) {
            if pair[0].kind == pair[1].kind && pair[0].logical_key == pair[1].logical_key {
                return Err(ProtocolError::DuplicateEntry("section descriptors"));
            }
        }
        Ok(out)
    }

    /// Canonical descriptor state hash of this snapshot (same `VGSTATE1`
    /// formula as v1, over v2 descriptor schema versions/digests).
    pub fn state_hash(&self) -> Result<Digest, ProtocolError> {
        Self::hash_sections(&self.encode_sections()?)
    }

    /// Verify the physical placement of a specific checkpoint (ADR-0033).
    pub fn state_hash_like(&self, manifest: &ManifestV1) -> Result<Digest, ProtocolError> {
        Self::hash_sections(&self.encode_sections_like(manifest)?)
    }

    pub fn hash_sections(sections: &[EncodedSection]) -> Result<Digest, ProtocolError> {
        let descriptors: Vec<SectionDescriptorV1> =
            sections.iter().map(EncodedSection::descriptor).collect();
        compute_state_hash(&descriptors)
    }

    /// Build a `ManifestV1` carrying `snapshot_schema_version = 2`.
    pub fn build_manifest(
        &self,
        sections: &[EncodedSection],
        params: ManifestBuildParams,
    ) -> Result<ManifestV1, ProtocolError> {
        for section in sections {
            let actual = compute_content_digest(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
            );
            if actual != section.object_digest {
                return Err(ProtocolError::DigestMismatch {
                    expected: section.object_digest,
                    actual,
                });
            }
        }
        let mut descriptors: Vec<SectionDescriptorV1> =
            sections.iter().map(EncodedSection::descriptor).collect();
        sort_section_descriptors(&mut descriptors)?;
        let state_hash = compute_state_hash(&descriptors)?;
        let mut manifest = ManifestV1::new_v1(
            self.world_config.world_id,
            params.branch_id,
            self.scheduler.tick,
            self.scheduler.sim_time_q32_32,
            params.reasons,
            params.parent_checkpoint_id,
            params.engine_build_id,
            self.world_config.ruleset_hash,
            self.world_config.isa_version,
            self.world_config.determinism_profile.clone(),
            params.generation_metrics,
            params.journal_cursor,
            state_hash,
            descriptors,
        );
        manifest.snapshot_schema_version = V2_SCHEMA_VERSION;
        Ok(manifest)
    }

    /// Decode a v2 snapshot from its manifest descriptors and verified payloads.
    pub fn from_manifest_sections(
        manifest: &ManifestV1,
        payloads: &std::collections::BTreeMap<(u16, Vec<u8>), Vec<u8>>,
    ) -> Result<Self, ProtocolError> {
        if manifest.snapshot_schema_version != V2_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            ));
        }
        let mut world_config: Option<WorldConfigV2> = None;
        let mut scheduler: Option<SchedulerStateV2> = None;
        let mut cells: Option<CellPageV2> = None;
        let mut vm: Option<VmPageV2> = None;
        let mut bonds: Option<BondPageV2> = None;
        let mut fields: Option<FieldStateV2> = None;
        let mut genomes: Option<GenomeStoreV2> = None;
        let mut rng: Option<RngStateV2> = None;
        let mut lineage: Option<LineageStateV2> = None;
        let mut physics: Option<PhysicsStateV2> = None;
        let mut organisms: Option<OrganismStateV2> = None;
        let mut replay: Option<ReplayStateV2> = None;

        validate_page_descriptors(&manifest.sections)?;
        for group in manifest.sections.chunk_by(|a, b| {
            a.kind == b.kind
                && a.required
                && b.required
                && a.schema_version == PAGED_SECTION_SCHEMA
                && b.schema_version == PAGED_SECTION_SCHEMA
        }) {
            let desc = &group[0];
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind));
                    }
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                ));
            }
            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err);
                }
                continue;
            }
            if !supports_v2_section(kind, desc.schema_version) {
                if desc.required {
                    return Err(ProtocolError::UnsupportedSchemaVersion {
                        kind,
                        version: desc.schema_version,
                    });
                }
                continue;
            }
            let paged = desc.schema_version == PAGED_SECTION_SCHEMA;
            let joined;
            let payload = if paged {
                joined = pages::join(kind, group, payloads)?;
                &joined
            } else {
                payloads.get(&(desc.kind, desc.logical_key.clone())).ok_or(
                    ProtocolError::MissingSectionPayload {
                        kind: desc.kind,
                        key_len: desc.logical_key.len(),
                    },
                )?
            };
            if paged
                && !matches!(
                    kind,
                    ObjectKind::SchedulerState | ObjectKind::EvolutionState
                )
                && payload.len() as u64 <= DEFAULT_MAX_RAW_OBJECT_BYTES
            {
                return Err(ProtocolError::InvalidPayload("short paged section".into()));
            }
            macro_rules! decode_singleton {
                ($slot:expr, $ty:ident, $kind:expr, $label:expr) => {{
                    let decoded = $ty::decode_payload(payload)?;
                    if !paged {
                        check_v2_key(desc, &decoded.logical_key(), $kind)?;
                    }
                    if $slot.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry($label));
                    }
                }};
            }
            match kind {
                ObjectKind::WorldConfig => {
                    decode_singleton!(world_config, WorldConfigV2, kind, "world config")
                }
                ObjectKind::SchedulerState if paged => {
                    let decoded = SchedulerStateV2::decode_from_storage(payload, true)?;
                    if payload.len() as u64 <= DEFAULT_MAX_RAW_OBJECT_BYTES
                        && !decoded.needs_paged_history()
                    {
                        return Err(ProtocolError::InvalidPayload(
                            "short paged scheduler".into(),
                        ));
                    }
                    if scheduler.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("scheduler state"));
                    }
                }
                ObjectKind::SchedulerState => {
                    decode_singleton!(scheduler, SchedulerStateV2, kind, "scheduler state")
                }
                ObjectKind::CellPage => decode_singleton!(cells, CellPageV2, kind, "cell page"),
                ObjectKind::VmPage => decode_singleton!(vm, VmPageV2, kind, "vm page"),
                ObjectKind::BondPage => decode_singleton!(bonds, BondPageV2, kind, "bond page"),
                ObjectKind::FieldTile => {
                    decode_singleton!(fields, FieldStateV2, kind, "field state")
                }
                ObjectKind::Genome => {
                    decode_singleton!(genomes, GenomeStoreV2, kind, "genome store")
                }
                ObjectKind::RngState => decode_singleton!(rng, RngStateV2, kind, "rng state"),
                ObjectKind::LineageSegment => {
                    decode_singleton!(lineage, LineageStateV2, kind, "lineage state")
                }
                ObjectKind::PhysicsState => {
                    decode_singleton!(physics, PhysicsStateV2, kind, "physics state")
                }
                ObjectKind::EvolutionState if paged => {
                    let decoded = OrganismStateV2::decode_from_storage(payload, true)?;
                    if organisms.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("organism state"));
                    }
                }
                ObjectKind::EvolutionState => {
                    decode_singleton!(organisms, OrganismStateV2, kind, "organism state")
                }
                ObjectKind::JournalSegment => {
                    decode_singleton!(replay, ReplayStateV2, kind, "replay state")
                }
                ObjectKind::AnalyticsSegment | ObjectKind::Manifest => {
                    if desc.required {
                        return Err(ProtocolError::UnsupportedSchemaVersion {
                            kind,
                            version: desc.schema_version,
                        });
                    }
                    continue;
                }
            }
        }

        Ok(Self {
            world_config: world_config.ok_or(ProtocolError::MissingSection("WorldConfig"))?,
            scheduler: scheduler.ok_or(ProtocolError::MissingSection("SchedulerState"))?,
            cells: cells.ok_or(ProtocolError::MissingSection("CellPage"))?,
            vm: vm.ok_or(ProtocolError::MissingSection("VmPage"))?,
            bonds: bonds.ok_or(ProtocolError::MissingSection("BondPage"))?,
            fields: fields.ok_or(ProtocolError::MissingSection("FieldTile"))?,
            genomes: genomes.ok_or(ProtocolError::MissingSection("Genome"))?,
            rng: rng.ok_or(ProtocolError::MissingSection("RngState"))?,
            lineage: lineage.ok_or(ProtocolError::MissingSection("LineageSegment"))?,
            physics: physics.ok_or(ProtocolError::MissingSection("PhysicsState"))?,
            organisms: organisms.ok_or(ProtocolError::MissingSection("EvolutionState"))?,
            replay: replay.ok_or(ProtocolError::MissingSection("JournalSegment"))?,
        })
    }

    /// Minimal valid v2 fixture used by protocol/persistence tests.
    pub fn fixture_v2() -> Self {
        let world_id = WorldId::from_u128(0x5649_5441_4745_4e45_0000_0000_0000_0002);
        let world_config = WorldConfigV2 {
            territory_side: 1,
            world_id,
            isa_version: 1,
            ruleset_version: 1,
            ruleset_hash: Digest::from_bytes([0x22; 32]),
            determinism_profile: "cpu-reference-q16.16".to_owned(),
            geometry: WorldGeometryV2 {
                width_cells: 2,
                height_cells: 2,
                cell_size_raw: 65_536,
                chunk_size: 16,
                boundary_toroidal: true,
                spatial_cell_size_raw: 65_536,
            },
            seed: 42,
            initial_cells: 0,
            max_cells: 16,
            initial_spacing_raw: 4 * 65_536,
            light_uniform_raw: 65_536,
            light_gradient_raw_per_cell: 0,
            light_gradient: None,
            light_cycle: None,
            nutrients_uniform_raw: 24 * 65_536,
            nutrient_patches: None,
            toxins_uniform_raw: 0,
            temperature_uniform_raw: 0,
            initial_fuel_raw_per_cell: 0,
            initial_detritus_raw_per_cell: 0,
            chemistry: ChemistryConfigV2 {
                diffusion_rates_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
                decay_rates_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
                advection_strength_raw: 0,
            },
            cadence: CadenceConfigV2 {
                base_hz: 60,
                environment_hz: 20,
                perception_hz: 30,
                genevm_hz: 30,
                metabolism_hz: 10,
                physics_hz: 60,
                evolution_hz: 30,
                statistics_hz: 1,
            },
            cell: CellConfigV2 {
                initial_energy_raw: 512 * 256,
                initial_biomass_raw: 8 * 65_536,
                initial_membrane_raw: 4 * 65_536,
                default_radius_raw: 65_536,
                maintenance_cost_raw: 256,
                replication_copy_base_cost_raw: 64 * 256,
                replication_copy_cost_per_instruction_raw: 256,
                replication_min_energy_raw: 1536 * 256,
                replication_min_biomass_raw: 16 * 65_536,
                replication_min_membrane_raw: 8 * 65_536,
                replication_reserve_biomass_raw: 8 * 65_536,
                replication_reserve_membrane_raw: 4 * 65_536,
                replication_min_instructions: 1,
                replication_max_instructions: 4096,
                replication_duration_instruction_divisor: 12,
                replication_duration_factor: 2,
                replication_timeout_ticks: 600,
                division_cost_raw: 64 * 256,
                min_daughter_energy_raw: 256 * 256,
                max_membrane_integrity_raw: 65_536,
                max_damage_raw: 65_536,
                repair_cost_per_unit_raw: 12 * 256,
            },
            metabolism: MetabolismConfigV2 {
                max_energy_raw: 4096 * 256,
                max_nutrients_raw: 16 * 65_536,
                max_fuel_raw: 16 * 65_536,
                max_biomass_raw: 16 * 65_536,
                max_membrane_raw: 8 * 65_536,
                max_detritus_raw: 16 * 65_536,
                max_toxin_raw: 8 * 65_536,
                start_energy_raw: 512 * 256,
                start_nutrients_raw: 0,
                start_fuel_raw: 0,
                start_biomass_raw: 8 * 65_536,
                start_membrane_raw: 4 * 65_536,
                start_detritus_raw: 0,
                start_toxin_raw: 0,
            },
            vm: VmConfigV2 {
                instructions_per_tick: 16,
                max_actions_per_tick: 64,
                gene_activation_base_cost: 256,
                fault_cost: 256,
                costs: vec![0; V2_VM_COST_COUNT],
                trace_capacity: 0,
            },
            physics: physics_fixture(),
            morphogenesis: MorphogenesisConfigV2 {
                version: 1,
                physics: physics_fixture(),
                attach_max_distance_factor_raw: 78_643,
                attach_intent_window_ticks: 2,
                bond_creation_energy_per_side_raw: 8 * 256,
                bond_creation_matter_per_side_raw: 0,
                bond_upkeep_energy_per_side_raw: 256,
                bond_upkeep_interval_ticks: 6,
                division_spawn_gap_raw: 3_277,
            },
            mechanics: MechanicsConfigV2 {
                move_base_cost_raw: 256,
                move_per_unit_cost_raw: 256,
                move_max_distance_raw: 2 * 65_536,
                rotate_cost_raw: 128,
                thrust_base_cost_raw: 256,
                thrust_per_force_cost_raw: 256,
                thrust_max_force_raw: 65_536,
                emit_base_cost_raw: 256,
                emit_per_strength_cost_raw: 256,
                emit_max_strength_raw: 65_536,
                transfer_cost_raw: 256,
                hgt_exchange_cost_raw: 512,
                hgt_integrate_cost_raw: 512,
                hgt_contact_factor_raw: 131_072,
                partner_search_radius_raw: 2 * 65_536,
            },
            offspring: OffspringConfigV2 {
                mutation_enabled: false,
                mutation_rate_ppm: 0,
                fidelity_cost_per_full_raw: None,
            },
            metrics_max_rows: Some(4096),
            signaling: None,
            combat: None,
            surface: None,
            transmission: None,
            abiotic: None,
            conjugation: None,
            differentiation: None,
            phenotype: None,
            kin: None,
            gas_cycle: None,
        };
        let cells = 4usize;
        let field_channels = (0..V2_FIELD_CHANNEL_COUNT as u8)
            .map(|channel_index| FieldChannelBufferV2 {
                channel_index,
                current_raw: vec![0; cells],
                next_raw: vec![0; cells],
            })
            .collect();
        Self {
            world_config,
            scheduler: SchedulerStateV2 {
                tick: 0,
                sim_time_q32_32: 0,
                sim_state_hash: Digest::from_bytes([0x11; 32]),
                counters: SimCountersV2::default(),
                initial_matter_raw: 0,
                initial_energy_pool_raw: 0,
                heat_raw: 0,
                external_energy_input_raw: 0,
                matter_decay_sink_raw: 0,
                pending_metabolic: Vec::new(),
                divide_requests: Vec::new(),
                obstructions: Vec::new(),
                headings: Vec::new(),
                pending_attach: Vec::new(),
                pending_hgt: Vec::new(),
                combat: None,
                surface: None,
                transmission: None,
                abiotic: None,
                mutation: None,
                conjugation: None,
                differentiation: None,
                action_state: None,
                phenotype: None,
                careers: None,
                long_state: None,
            },
            cells: CellPageV2 {
                next_cell_id: 1,
                cells: Vec::new(),
            },
            vm: VmPageV2 { states: Vec::new() },
            bonds: BondPageV2 {
                next_bond_id: 1,
                bonds: Vec::new(),
            },
            fields: FieldStateV2 {
                width: 2,
                height: 2,
                channels: field_channels,
                flow: vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; cells],
                organic_fuel: vec![0; cells],
                organic_detritus: vec![0; cells],
                chemistry_cumulative_sinks_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
            },
            genomes: GenomeStoreV2 {
                next_id: 1,
                entries: Vec::new(),
            },
            rng: RngStateV2 {
                streams: vec![
                    RngStreamStateV2 {
                        stream_id: 0,
                        state: 1,
                        increment: 3,
                    },
                    RngStreamStateV2 {
                        stream_id: 3,
                        state: 5,
                        increment: 7,
                    },
                ],
            },
            lineage: LineageStateV2 {
                next_event_id: 1,
                records: Vec::new(),
            },
            physics: PhysicsStateV2 {
                solver_version: 1,
                bodies: Vec::new(),
            },
            organisms: OrganismStateV2 {
                next_organism_id: 1,
                components: Vec::new(),
                edges: Vec::new(),
            },
            replay: ReplayStateV2 {
                segment_target_bytes: 2 * 1024 * 1024,
                segment_max_bytes: 4 * 1024 * 1024,
                sealed_segments: Vec::new(),
                active_records: Vec::new(),
                cursor: 0,
            },
        }
    }
}

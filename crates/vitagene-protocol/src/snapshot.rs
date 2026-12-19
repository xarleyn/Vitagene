//! Snapshot aggregate and canonical section encoding/decoding.
//!
//! `WorldSnapshot` is a fixture-friendly v1 snapshot DTO containing all
//! sections listed in `docs/persistence-spec.md` §3. Converting a snapshot to
//! sections (`encode_sections`) produces canonical payload bytes, content
//! digests and sorted descriptors; `from_manifest_sections` is the inverse used
//! by the restore/load path after CAS objects have been verified.

use std::collections::BTreeMap;

use crate::canonical::sort_by_canonical_key;
use crate::dto::{
    AnalyticsSegmentV1, BondPageV1, CellPageV1, EvolutionStateV1, FieldTileV1, GenomeV1,
    JournalSegmentV1, LineageSegmentV1, PhysicsStateV1, RngStateV1, SchedulerStateV1, VmPageV1,
    WorldConfigV1,
};
use crate::error::ProtocolError;
use crate::ids::Digest;
use crate::manifest::{
    GenerationMetricsV1, JournalCursorV1, ManifestBuildParams, ManifestV1, SectionDescriptorV1,
    compute_state_hash, sort_section_descriptors,
};
use crate::registry::{ObjectKind, V1_SCHEMA_VERSION, VersionRegistry};
use crate::vgo::compute_content_digest;

/// One encoded snapshot section ready for CAS storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedSection {
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub logical_key: Vec<u8>,
    pub object_digest: Digest,
    pub canonical_payload: Vec<u8>,
    pub required: bool,
}

impl EncodedSection {
    pub fn descriptor(&self) -> SectionDescriptorV1 {
        SectionDescriptorV1::new(
            self.kind,
            self.schema_version,
            self.logical_key.clone(),
            self.object_digest,
            self.required,
        )
    }
}

/// Complete v1 world snapshot DTO.
///
/// Vectors are canonically ordered by their logical keys. `physics_state` and
/// `evolution_state` are always present (singleton sections); optional sealed
/// segment vectors may be empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSnapshot {
    pub world_config: WorldConfigV1,
    pub scheduler: SchedulerStateV1,
    pub cell_pages: Vec<CellPageV1>,
    pub vm_pages: Vec<VmPageV1>,
    pub bond_pages: Vec<BondPageV1>,
    pub field_tiles: Vec<FieldTileV1>,
    pub genomes: Vec<GenomeV1>,
    pub rng_state: RngStateV1,
    pub lineage_segments: Vec<LineageSegmentV1>,
    pub journal_segments: Vec<JournalSegmentV1>,
    pub analytics_segments: Vec<AnalyticsSegmentV1>,
    pub physics_state: PhysicsStateV1,
    pub evolution_state: EvolutionStateV1,
}

/// Alias used by tests/fixtures for the snapshot DTO.
pub type SnapshotFixture = WorldSnapshot;

impl WorldSnapshot {
    fn push_section(
        out: &mut Vec<EncodedSection>,
        kind: ObjectKind,
        logical_key: Vec<u8>,
        canonical_payload: Vec<u8>,
        required: bool,
    ) {
        let object_digest = compute_content_digest(kind, V1_SCHEMA_VERSION, &canonical_payload);
        out.push(EncodedSection {
            kind,
            schema_version: V1_SCHEMA_VERSION,
            logical_key,
            object_digest,
            canonical_payload,
            required,
        });
    }

    /// Encode all snapshot sections canonically, sorted by `(kind, logical_key)`.
    pub fn encode_sections(&self) -> Result<Vec<EncodedSection>, ProtocolError> {
        let mut out = Vec::new();

        let cfg = &self.world_config;
        Self::push_section(
            &mut out,
            ObjectKind::WorldConfig,
            cfg.logical_key(),
            cfg.encode_payload()?,
            true,
        );
        let scheduler = &self.scheduler;
        Self::push_section(
            &mut out,
            ObjectKind::SchedulerState,
            scheduler.logical_key(),
            scheduler.encode_payload()?,
            true,
        );
        for page in &self.cell_pages {
            Self::push_section(
                &mut out,
                ObjectKind::CellPage,
                page.logical_key(),
                page.encode_payload()?,
                true,
            );
        }
        for page in &self.vm_pages {
            Self::push_section(
                &mut out,
                ObjectKind::VmPage,
                page.logical_key(),
                page.encode_payload()?,
                true,
            );
        }
        for page in &self.bond_pages {
            Self::push_section(
                &mut out,
                ObjectKind::BondPage,
                page.logical_key(),
                page.encode_payload()?,
                true,
            );
        }
        for tile in &self.field_tiles {
            Self::push_section(
                &mut out,
                ObjectKind::FieldTile,
                tile.logical_key(),
                tile.encode_payload()?,
                true,
            );
        }
        for genome in &self.genomes {
            Self::push_section(
                &mut out,
                ObjectKind::Genome,
                genome.logical_key(),
                genome.encode_payload()?,
                true,
            );
        }
        let rng = &self.rng_state;
        Self::push_section(
            &mut out,
            ObjectKind::RngState,
            rng.logical_key(),
            rng.encode_payload()?,
            true,
        );
        for segment in &self.lineage_segments {
            Self::push_section(
                &mut out,
                ObjectKind::LineageSegment,
                segment.logical_key(),
                segment.encode_payload()?,
                true,
            );
        }
        for segment in &self.journal_segments {
            Self::push_section(
                &mut out,
                ObjectKind::JournalSegment,
                segment.logical_key(),
                segment.encode_payload()?,
                false,
            );
        }
        for segment in &self.analytics_segments {
            Self::push_section(
                &mut out,
                ObjectKind::AnalyticsSegment,
                segment.logical_key(),
                segment.encode_payload()?,
                false,
            );
        }
        let physics = &self.physics_state;
        Self::push_section(
            &mut out,
            ObjectKind::PhysicsState,
            physics.logical_key(),
            physics.encode_payload()?,
            true,
        );
        let evolution = &self.evolution_state;
        Self::push_section(
            &mut out,
            ObjectKind::EvolutionState,
            evolution.logical_key(),
            evolution.encode_payload()?,
            true,
        );

        sort_by_canonical_key(&mut out, |s| (s.kind.as_u16(), s.logical_key.clone()));
        for pair in out.windows(2) {
            if pair[0].kind == pair[1].kind && pair[0].logical_key == pair[1].logical_key {
                return Err(ProtocolError::DuplicateEntry("section descriptors"));
            }
        }
        Ok(out)
    }

    /// Compute the canonical state hash of this snapshot.
    pub fn state_hash(&self) -> Result<Digest, ProtocolError> {
        let sections = self.encode_sections()?;
        let descriptors: Vec<SectionDescriptorV1> =
            sections.iter().map(EncodedSection::descriptor).collect();
        compute_state_hash(&descriptors)
    }

    /// Build a `ManifestV1` describing this snapshot and the already encoded
    /// sections (which must be exactly `self.encode_sections()` or a canonical
    /// re-encoding with identical digests).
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
        let cfg = &self.world_config;
        Ok(ManifestV1::new_v1(
            cfg.world_id,
            params.branch_id,
            self.scheduler.tick,
            self.scheduler.sim_time_q32_32,
            params.reasons,
            params.parent_checkpoint_id,
            params.engine_build_id,
            cfg.ruleset_hash,
            cfg.isa_version,
            cfg.determinism_profile.clone(),
            params.generation_metrics,
            params.journal_cursor,
            state_hash,
            descriptors,
        ))
    }

    /// Decode a snapshot from manifest descriptors and verified payload bytes.
    ///
    /// `payloads` is keyed by raw `(kind, logical_key)`. Unknown optional kinds
    /// (and optional known kinds with unsupported schema versions) are
    /// skipped; unknown required kinds, missing payloads and logical-key
    /// mismatches are errors.
    pub fn from_manifest_sections(
        manifest: &ManifestV1,
        payloads: &BTreeMap<(u16, Vec<u8>), Vec<u8>>,
    ) -> Result<Self, ProtocolError> {
        // A v1 reader selects its decoder solely from the manifest's explicit
        // snapshot schema version; v2 (or any future/zero version) is rejected
        // before touching section payloads (no partial load, no try-both).
        if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            ));
        }
        let mut world_config: Option<WorldConfigV1> = None;
        let mut scheduler: Option<SchedulerStateV1> = None;
        let mut rng_state: Option<RngStateV1> = None;
        let mut physics_state: Option<PhysicsStateV1> = None;
        let mut evolution_state: Option<EvolutionStateV1> = None;
        let mut cell_pages = Vec::new();
        let mut vm_pages = Vec::new();
        let mut bond_pages = Vec::new();
        let mut field_tiles = Vec::new();
        let mut genomes = Vec::new();
        let mut lineage_segments = Vec::new();
        let mut journal_segments = Vec::new();
        let mut analytics_segments = Vec::new();

        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind));
                    }
                    continue; // skip unknown optional section
                }
            };
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                ));
            }
            if let Err(err) = VersionRegistry::V1.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err);
                }
                continue; // skip optional section with unsupported schema version
            }
            let payload = payloads.get(&(desc.kind, desc.logical_key.clone())).ok_or(
                ProtocolError::MissingSectionPayload {
                    kind: desc.kind,
                    key_len: desc.logical_key.len(),
                },
            )?;

            match kind {
                ObjectKind::WorldConfig => {
                    let decoded = WorldConfigV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    if world_config.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("world config"));
                    }
                }
                ObjectKind::SchedulerState => {
                    let decoded = SchedulerStateV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    if scheduler.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("scheduler state"));
                    }
                }
                ObjectKind::CellPage => {
                    let decoded = CellPageV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    cell_pages.push(decoded);
                }
                ObjectKind::VmPage => {
                    let decoded = VmPageV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    vm_pages.push(decoded);
                }
                ObjectKind::BondPage => {
                    let decoded = BondPageV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    bond_pages.push(decoded);
                }
                ObjectKind::FieldTile => {
                    let decoded = FieldTileV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    field_tiles.push(decoded);
                }
                ObjectKind::Genome => {
                    let decoded = GenomeV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    genomes.push(decoded);
                }
                ObjectKind::RngState => {
                    let decoded = RngStateV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    if rng_state.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("rng state"));
                    }
                }
                ObjectKind::LineageSegment => {
                    let decoded = LineageSegmentV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    lineage_segments.push(decoded);
                }
                ObjectKind::JournalSegment => {
                    let decoded = JournalSegmentV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    journal_segments.push(decoded);
                }
                ObjectKind::AnalyticsSegment => {
                    let decoded = AnalyticsSegmentV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    analytics_segments.push(decoded);
                }
                ObjectKind::PhysicsState => {
                    let decoded = PhysicsStateV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    if physics_state.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("physics state"));
                    }
                }
                ObjectKind::EvolutionState => {
                    let decoded = EvolutionStateV1::decode_payload(payload)?;
                    check_key(desc, &decoded.logical_key(), kind)?;
                    if evolution_state.replace(decoded).is_some() {
                        return Err(ProtocolError::DuplicateEntry("evolution state"));
                    }
                }
                ObjectKind::Manifest => unreachable!("handled above"),
            }
        }

        Ok(Self {
            world_config: world_config.ok_or(ProtocolError::MissingSection("WorldConfig"))?,
            scheduler: scheduler.ok_or(ProtocolError::MissingSection("SchedulerState"))?,
            cell_pages,
            vm_pages,
            bond_pages,
            field_tiles,
            genomes,
            rng_state: rng_state.ok_or(ProtocolError::MissingSection("RngState"))?,
            lineage_segments,
            journal_segments,
            analytics_segments,
            physics_state: physics_state.ok_or(ProtocolError::MissingSection("PhysicsState"))?,
            evolution_state: evolution_state
                .ok_or(ProtocolError::MissingSection("EvolutionState"))?,
        })
    }

    /// Deterministic rich fixture snapshot used by golden and persistence tests.
    ///
    /// Includes two cell pages (0 and 4096), matching VM pages, a bond page,
    /// two field tiles, one genome, two RNG streams, physics warm-start,
    /// milestone detector state, and sealed lineage/journal/analytics segments.
    pub fn fixture_v1() -> Self {
        let genome = GenomeV1::new(
            1,
            vec![
                0x00, 0x01, 0x02, 0x03, 0x10, 0x20, 0x30, 0x40, 0xaa, 0xbb, 0xcc, 0xdd,
            ],
        );
        let genome_digest = compute_content_digest(
            ObjectKind::Genome,
            V1_SCHEMA_VERSION,
            &genome
                .encode_payload()
                .expect("static fixture genome must encode"),
        );

        let world_id = crate::ids::WorldId::from_u128(0x5649_5441_4745_4e45_0000_0000_0000_0001);
        let world_config = WorldConfigV1 {
            schema_version: V1_SCHEMA_VERSION,
            world_id,
            seed: 42,
            tick_rate_hz: 60,
            chunk_size: 16,
            width_chunks: 8,
            height_chunks: 8,
            topology: crate::dto::TopologyV1::Toroidal,
            scenario_id: "reference-v1".to_owned(),
            isa_version: 1,
            ruleset_version: 1,
            ruleset_hash: Digest::from_bytes([0x22; 32]),
            determinism_profile: "cpu-reference-q16.16".to_owned(),
        };

        let sim_time_q32_32 = ((1000u128 << 32) / 60) as i64;
        let scheduler = SchedulerStateV1 {
            schema_version: V1_SCHEMA_VERSION,
            tick: 1000,
            sim_time_q32_32,
            phase: 0,
            accumulators: vec![
                crate::dto::PhaseAccumulatorV1 {
                    subsystem: 1,
                    value: 120,
                },
                crate::dto::PhaseAccumulatorV1 {
                    subsystem: 2,
                    value: 480,
                },
            ],
            scheduled_events: vec![
                crate::dto::ScheduledEventV1 {
                    due_tick: 1005,
                    sequence: 1,
                    subsystem: 3,
                    payload: vec![1, 2, 3],
                },
                crate::dto::ScheduledEventV1 {
                    due_tick: 1010,
                    sequence: 2,
                    subsystem: 4,
                    payload: Vec::new(),
                },
            ],
            next_cell_id: 5000,
            next_bond_id: 500,
            next_organism_id: 100,
            next_lineage_id: 50,
            next_event_seq: 3,
        };

        let cell_pages = vec![
            CellPageV1 {
                schema_version: V1_SCHEMA_VERSION,
                start_id: 0,
                ids: vec![1, 2],
                pos_x_q16_16: vec![65536, 131072],
                pos_y_q16_16: vec![65536, 196608],
                vel_x_q16_16: vec![0, -65536],
                vel_y_q16_16: vec![0, 32768],
                orientation_q16_16: vec![0, 16384],
                age_ticks: vec![100, 50],
                integrity_q16_16: vec![65536, 60000],
                energy_q16_16: vec![50000, 40000],
                resources_q16_16: vec![1000, 2000],
                phenotype_q16_16: vec![1, 2],
                genome_digests: vec![genome_digest, genome_digest],
            },
            CellPageV1 {
                schema_version: V1_SCHEMA_VERSION,
                start_id: 4096,
                ids: vec![4100],
                pos_x_q16_16: vec![200000],
                pos_y_q16_16: vec![-30000],
                vel_x_q16_16: vec![1000],
                vel_y_q16_16: vec![-1000],
                orientation_q16_16: vec![32768],
                age_ticks: vec![7],
                integrity_q16_16: vec![65536],
                energy_q16_16: vec![25000],
                resources_q16_16: vec![500],
                phenotype_q16_16: vec![3],
                genome_digests: vec![genome_digest],
            },
        ];

        let vm_pages = vec![
            VmPageV1 {
                schema_version: V1_SCHEMA_VERSION,
                start_id: 0,
                ids: vec![1, 2],
                ip: vec![4, 8],
                active_gene: vec![1, 2],
                exec_state: vec![0, 1],
                fuel_q16_16: vec![1000, 2000],
                timers: vec![3, 4],
                memory: vec![vec![0x60, 0x01], vec![0x60, 0x02]],
                epigenome: vec![vec![0], vec![1]],
            },
            VmPageV1 {
                schema_version: V1_SCHEMA_VERSION,
                start_id: 4096,
                ids: vec![4100],
                ip: vec![1],
                active_gene: vec![3],
                exec_state: vec![2],
                fuel_q16_16: vec![3000],
                timers: vec![5],
                memory: vec![vec![0x60, 0x03]],
                epigenome: vec![vec![2]],
            },
        ];

        let bond_pages = vec![BondPageV1 {
            schema_version: V1_SCHEMA_VERSION,
            start_id: 0,
            ids: vec![1],
            cell_a: vec![1],
            cell_b: vec![2],
            rest_length_q16_16: vec![65536],
            stiffness_q16_16: vec![32768],
            transport_state: vec![1],
            pending_signals: vec![0],
            flags: vec![0],
        }];

        let mut tile_a = FieldTileV1::zeros(1, 0, 0, 0);
        tile_a.values_q16_16[0] = 65536;
        tile_a.values_q16_16[crate::dto::FIELD_TILE_VALUES - 1] = 32768;
        let mut tile_b = FieldTileV1::zeros(1, 0, 1, 0);
        tile_b.values_q16_16[64] = -65536;
        let field_tiles = vec![tile_a, tile_b];

        let rng_state = RngStateV1 {
            schema_version: V1_SCHEMA_VERSION,
            algorithm_id: 1,
            algorithm_version: 1,
            streams: vec![
                crate::dto::RngStreamV1 {
                    stream_id: 1,
                    state: [
                        0x1111_1111_1111_1111,
                        0x2222_2222_2222_2222,
                        0x3333_3333_3333_3333,
                        0x4444_4444_4444_4444,
                    ],
                    counter: 7,
                },
                crate::dto::RngStreamV1 {
                    stream_id: 2,
                    state: [5, 6, 7, 8],
                    counter: 9,
                },
            ],
        };

        let physics_state = PhysicsStateV1 {
            schema_version: V1_SCHEMA_VERSION,
            solver_version: 1,
            warm_start_impulses: vec![crate::dto::PhysicsImpulseV1 {
                bond_id: 1,
                normal_impulse_q16_16: 100,
                tangent_impulse_q16_16: -20,
            }],
        };

        let evolution_state = EvolutionStateV1 {
            schema_version: V1_SCHEMA_VERSION,
            median_depth_high_water_q16_16: Some(4 * 65536),
            max_depth_high_water: 9,
            detectors: vec![crate::dto::MilestoneDetectorV1 {
                detector_id: 1,
                armed: true,
                last_fired_tick: Some(500),
                observed_peak_q16_16: Some(3 * 65536),
                cooldown_until_tick: 1500,
            }],
        };

        let lineage_segments = vec![LineageSegmentV1 {
            schema_version: V1_SCHEMA_VERSION,
            segment_id: 1,
            sealed: true,
            records: vec![
                crate::dto::LineageRecordV1 {
                    lineage_id: 1,
                    parent_lineage_id: None,
                    birth_tick: 0,
                    birth_depth: 0,
                    genome_digest,
                    mutation_count: 0,
                },
                crate::dto::LineageRecordV1 {
                    lineage_id: 2,
                    parent_lineage_id: Some(1),
                    birth_tick: 100,
                    birth_depth: 1,
                    genome_digest,
                    mutation_count: 3,
                },
            ],
        }];

        let journal_segments = vec![JournalSegmentV1 {
            schema_version: V1_SCHEMA_VERSION,
            segment_id: 1,
            sealed: true,
            first_sequence: 1,
            records: vec![
                crate::dto::JournalRecordV1 {
                    tick: 10,
                    phase: 0,
                    sequence: 1,
                    kind: 1,
                    payload: vec![0xaa, 0xbb],
                },
                crate::dto::JournalRecordV1 {
                    tick: 20,
                    phase: 1,
                    sequence: 2,
                    kind: 2,
                    payload: Vec::new(),
                },
            ],
        }];

        let analytics_segments = vec![AnalyticsSegmentV1 {
            schema_version: V1_SCHEMA_VERSION,
            segment_id: 1,
            payload: vec![0x01, 0x02, 0x03, 0x04],
        }];

        Self {
            world_config,
            scheduler,
            cell_pages,
            vm_pages,
            bond_pages,
            field_tiles,
            genomes: vec![genome],
            rng_state,
            lineage_segments,
            journal_segments,
            analytics_segments,
            physics_state,
            evolution_state,
        }
    }
}

fn check_key(
    desc: &SectionDescriptorV1,
    derived: &[u8],
    kind: ObjectKind,
) -> Result<(), ProtocolError> {
    if desc.logical_key.as_slice() != derived {
        return Err(ProtocolError::SectionKeyMismatch { kind });
    }
    Ok(())
}

/// Convenience builder for fixture manifest metadata.
pub fn fixture_manifest_params(
    branch_id: crate::ids::BranchId,
    parent_checkpoint_id: Option<crate::ids::CheckpointId>,
) -> ManifestBuildParams {
    ManifestBuildParams {
        branch_id,
        reasons: vec![crate::manifest::CheckpointReason::Manual],
        parent_checkpoint_id,
        engine_build_id: "vitagene-fixture-build".to_owned(),
        generation_metrics: GenerationMetricsV1 {
            population: 3,
            median_birth_depth_q16_16: Some(65536),
            p95_birth_depth: 2,
            max_birth_depth: 2,
            median_depth_high_water_q16_16: Some(4 * 65536),
            max_depth_high_water: 9,
        },
        journal_cursor: JournalCursorV1 {
            segment_index: 1,
            record_offset: 2,
            sequence: 2,
        },
    }
}

/// Build the deterministic fixture manifest for the fixture snapshot.
pub fn fixture_manifest_v1() -> Result<ManifestV1, ProtocolError> {
    let snapshot = WorldSnapshot::fixture_v1();
    let sections = snapshot.encode_sections()?;
    snapshot.build_manifest(
        &sections,
        fixture_manifest_params(crate::ids::BranchId::from_u128(1), None),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::CheckpointId;
    use crate::manifest::CheckpointReason;

    #[test]
    fn fixture_sections_and_manifest_roundtrip() {
        let snapshot = WorldSnapshot::fixture_v1();
        let sections = snapshot.encode_sections().unwrap();
        assert_eq!(sections.len(), 16);
        let mut kinds: Vec<u16> = sections.iter().map(|s| s.kind.as_u16()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), 13); // all kinds except Manifest

        let params = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
        let manifest = snapshot.build_manifest(&sections, params).unwrap();
        assert_eq!(manifest.tick, 1000);
        assert_eq!(manifest.world_id, snapshot.world_config.world_id);
        assert_eq!(manifest.ruleset_hash, snapshot.world_config.ruleset_hash);
        assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
        manifest.verify_state_hash().unwrap();
        let payload = manifest.encode_payload().unwrap();
        let decoded_manifest = ManifestV1::decode_payload(&payload).unwrap();
        assert_eq!(decoded_manifest, manifest);
        let checkpoint_id = manifest.checkpoint_id().unwrap();
        assert_eq!(
            checkpoint_id,
            CheckpointId::from_digest(compute_content_digest(ObjectKind::Manifest, 1, &payload))
        );

        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        for section in &sections {
            payloads.insert(
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            );
        }
        let restored = WorldSnapshot::from_manifest_sections(&decoded_manifest, &payloads).unwrap();
        assert_eq!(restored, snapshot);
        assert_eq!(
            restored.state_hash().unwrap(),
            snapshot.state_hash().unwrap()
        );
    }

    #[test]
    fn unknown_optional_section_skipped_unknown_required_rejected() {
        let snapshot = WorldSnapshot::fixture_v1();
        let sections = snapshot.encode_sections().unwrap();
        let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
            .iter()
            .map(|s| {
                (
                    (s.kind.as_u16(), s.logical_key.clone()),
                    s.canonical_payload.clone(),
                )
            })
            .collect();
        let mut manifest = snapshot
            .build_manifest(
                &sections,
                fixture_manifest_params(crate::ids::BranchId::from_u128(1), None),
            )
            .unwrap();

        let extra = SectionDescriptorV1 {
            kind: 99,
            schema_version: 1,
            logical_key: b"future".to_vec(),
            object_digest: Digest([0x55; 32]),
            required: false,
        };
        manifest.sections.push(extra);
        // state_hash does not depend on manifest.state_hash field, recompute
        // for the descriptor list including the future optional section.
        manifest.state_hash = compute_state_hash(&manifest.sections).unwrap();
        manifest.verify_state_hash().unwrap();
        let payload = manifest.encode_payload().unwrap();
        let decoded = ManifestV1::decode_payload(&payload).unwrap();
        let restored = WorldSnapshot::from_manifest_sections(&decoded, &payloads).unwrap();
        assert_eq!(restored, snapshot);

        manifest.sections.last_mut().unwrap().required = true;
        assert_eq!(
            manifest.encode_payload().unwrap_err(),
            ProtocolError::UnknownRequiredSectionKind(99)
        );
    }

    #[test]
    fn changed_section_changes_only_its_digest_and_state_hash() {
        let base = WorldSnapshot::fixture_v1();
        let base_sections = base.encode_sections().unwrap();
        let base_hash = base.state_hash().unwrap();

        let mut changed = base.clone();
        changed.cell_pages[0].energy_q16_16[0] += 1;
        let changed_sections = changed.encode_sections().unwrap();
        assert_eq!(base_sections.len(), changed_sections.len());
        let mut diffs = 0;
        for (a, b) in base_sections.iter().zip(changed_sections.iter()) {
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.logical_key, b.logical_key);
            if a.object_digest != b.object_digest {
                assert_eq!(a.kind, ObjectKind::CellPage);
                assert_eq!(b.kind, ObjectKind::CellPage);
                assert_eq!(a.logical_key, 0u64.to_le_bytes());
                diffs += 1;
            }
        }
        assert_eq!(diffs, 1);
        assert_ne!(base_hash, changed.state_hash().unwrap());

        // Changing manifest-only fields does not change state hash.
        let params_a = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
        let mut params_b = params_a.clone();
        params_b.engine_build_id = "other".to_owned();
        params_b.reasons = vec![CheckpointReason::Autosave];
        let m_a = base.build_manifest(&base_sections, params_a).unwrap();
        let m_b = base.build_manifest(&base_sections, params_b).unwrap();
        assert_eq!(m_a.state_hash, m_b.state_hash);
        assert_ne!(m_a.encode_payload().unwrap(), m_b.encode_payload().unwrap());
    }

    #[test]
    fn manifest_descriptor_order_independent_and_key_mismatch_rejected() {
        let snapshot = WorldSnapshot::fixture_v1();
        let mut sections = snapshot.encode_sections().unwrap();
        let params = fixture_manifest_params(crate::ids::BranchId::from_u128(1), None);
        let m1 = snapshot.build_manifest(&sections, params.clone()).unwrap();
        sections.reverse();
        let shuffled_but_canonical: Vec<EncodedSection> = {
            let mut s = sections.clone();
            s.sort_by_key(|x| (x.kind.as_u16(), x.logical_key.clone()));
            s
        };
        let m2 = snapshot
            .build_manifest(&shuffled_but_canonical, params)
            .unwrap();
        assert_eq!(m1, m2);
        assert_eq!(m1.sections, m2.sections);

        // Wrong logical key for a decoded section is rejected even if the
        // payload itself is valid.
        let mut bad_manifest = m1.clone();
        let world_desc = bad_manifest
            .sections
            .iter_mut()
            .find(|d| d.kind == ObjectKind::WorldConfig.as_u16())
            .unwrap();
        world_desc.logical_key = vec![0xff; 16];
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        for s in &snapshot.encode_sections().unwrap() {
            payloads.insert(
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            );
        }
        payloads.insert(
            (ObjectKind::WorldConfig.as_u16(), vec![0xff; 16]),
            snapshot.world_config.encode_payload().unwrap(),
        );
        let err = WorldSnapshot::from_manifest_sections(&bad_manifest, &payloads).unwrap_err();
        assert_eq!(
            err,
            ProtocolError::SectionKeyMismatch {
                kind: ObjectKind::WorldConfig
            }
        );
    }

    #[test]
    fn payload_truncation_rejected_for_all_dtos() {
        let snapshot = WorldSnapshot::fixture_v1();
        let sections = snapshot.encode_sections().unwrap();
        for section in &sections {
            let bytes = &section.canonical_payload;
            // Every proper prefix must fail, never panic.
            for cut in [0, 1, bytes.len() / 2, bytes.len() - 1] {
                if cut >= bytes.len() {
                    continue;
                }
                let result = match section.kind {
                    ObjectKind::WorldConfig => {
                        WorldConfigV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::SchedulerState => {
                        SchedulerStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::CellPage => CellPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::VmPage => VmPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::BondPage => BondPageV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::FieldTile => FieldTileV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::Genome => GenomeV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::RngState => RngStateV1::decode_payload(&bytes[..cut]).map(|_| ()),
                    ObjectKind::LineageSegment => {
                        LineageSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::JournalSegment => {
                        JournalSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::AnalyticsSegment => {
                        AnalyticsSegmentV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::PhysicsState => {
                        PhysicsStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::EvolutionState => {
                        EvolutionStateV1::decode_payload(&bytes[..cut]).map(|_| ())
                    }
                    ObjectKind::Manifest => unreachable!(),
                };
                assert!(result.is_err(), "truncated payload should fail");
            }
            // Trailing byte must fail too.
            let mut extended = bytes.clone();
            extended.push(0);
            let result = match section.kind {
                ObjectKind::WorldConfig => WorldConfigV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::SchedulerState => {
                    SchedulerStateV1::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::CellPage => CellPageV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::VmPage => VmPageV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::BondPage => BondPageV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::FieldTile => FieldTileV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::Genome => GenomeV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::RngState => RngStateV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::LineageSegment => {
                    LineageSegmentV1::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::JournalSegment => {
                    JournalSegmentV1::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::AnalyticsSegment => {
                    AnalyticsSegmentV1::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::PhysicsState => PhysicsStateV1::decode_payload(&extended).map(|_| ()),
                ObjectKind::EvolutionState => {
                    EvolutionStateV1::decode_payload(&extended).map(|_| ())
                }
                ObjectKind::Manifest => unreachable!(),
            };
            assert_eq!(result.unwrap_err(), ProtocolError::TrailingBytes(1));
        }
    }
}

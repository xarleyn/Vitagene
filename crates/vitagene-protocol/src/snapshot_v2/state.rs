use super::*;

// ---------------------------------------------------------------------------
// Genomes / RNG / lineage / organisms / replay
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeEntryV2 {
    pub id: u64,
    pub digest: [u8; 32],
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeStoreV2 {
    pub next_id: u64,
    pub entries: Vec<GenomeEntryV2>,
}

impl GenomeStoreV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::Genome
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.entries, |g| g.id, "genomes")?;
        if self.entries.len() > V2_MAX_GENOMES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "genomes",
                actual: self.entries.len() as u64,
                limit: V2_MAX_GENOMES as u64,
            });
        }
        let max_id = self.entries.last().map(|g| g.id).unwrap_or(0);
        if self.next_id == 0 || self.next_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 genome store next_id must exceed all genome ids".to_owned(),
            ));
        }
        for entry in &self.entries {
            if entry.id == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 genome id 0 is reserved".to_owned(),
                ));
            }
            if entry.bytes.len() > V2_MAX_GENOME_BYTES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "genome.bytes",
                    actual: entry.bytes.len() as u64,
                    limit: V2_MAX_GENOME_BYTES as u64,
                });
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_id);
        enc.write_count_u32(self.entries.len(), V2_MAX_GENOMES, "genomes")?;
        for entry in &self.entries {
            enc.write_u64(entry.id);
            enc.write_raw(&entry.digest);
            enc.write_len_bytes_u32(&entry.bytes, V2_MAX_GENOME_BYTES, "genome.bytes")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_GENOMES, "genomes")?;
        dec.ensure_remaining(count.saturating_mul(40))?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let id = dec.read_u64()?;
            let mut digest = [0u8; 32];
            digest.copy_from_slice(dec.read_bytes(32)?);
            let bytes = dec
                .read_len_bytes_u32(V2_MAX_GENOME_BYTES, "genome.bytes")?
                .to_vec();
            entries.push(GenomeEntryV2 { id, digest, bytes });
        }
        dec.finish()?;
        let value = Self { next_id, entries };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RngStreamStateV2 {
    pub stream_id: u64,
    pub state: u64,
    pub increment: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngStateV2 {
    pub streams: Vec<RngStreamStateV2>,
}

impl RngStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::RngState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.streams, |s| s.stream_id, "rng_streams")?;
        if self.streams.len() > V2_MAX_RNG_STREAMS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "rng_streams",
                actual: self.streams.len() as u64,
                limit: V2_MAX_RNG_STREAMS as u64,
            });
        }
        for stream in &self.streams {
            if stream.increment & 1 == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "PCG32 increment must be odd".to_owned(),
                ));
            }
        }
        let mut enc = Encoder::with_capacity(64);
        write_version(&mut enc);
        enc.write_count_u32(self.streams.len(), V2_MAX_RNG_STREAMS, "rng_streams")?;
        for stream in &self.streams {
            enc.write_u64(stream.stream_id);
            enc.write_u64(stream.state);
            enc.write_u64(stream.increment);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let count = dec.read_count_u32(V2_MAX_RNG_STREAMS, "rng_streams")?;
        dec.ensure_remaining(count.saturating_mul(24))?;
        let mut streams = Vec::with_capacity(count);
        for _ in 0..count {
            streams.push(RngStreamStateV2 {
                stream_id: dec.read_u64()?,
                state: dec.read_u64()?,
                increment: dec.read_u64()?,
            });
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&streams, |s| s.stream_id, "rng_streams")?;
        for stream in &streams {
            if stream.increment & 1 == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "PCG32 increment must be odd".to_owned(),
                ));
            }
        }
        Ok(Self { streams })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageEdgeV2 {
    pub parent_genome_id: u64,
    pub child_genome_id: u64,
    pub edge_kind: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRecordV2 {
    pub event_id: u64,
    pub genome_id: u64,
    pub parent_genome_ids: Vec<u64>,
    pub edges: Vec<LineageEdgeV2>,
    pub mutation_kind: String,
    pub tick: u64,
    pub cell_id: u64,
    pub lineage_id: u64,
    pub birth_depth: u32,
    pub fate: u8,
    pub genome_digest: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageStateV2 {
    pub next_event_id: u64,
    pub records: Vec<LineageRecordV2>,
}

impl LineageStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::LineageSegment
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.records, |r| r.event_id, "lineage_records")?;
        if self.records.len() > V2_MAX_LINEAGE_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage_records",
                actual: self.records.len() as u64,
                limit: V2_MAX_LINEAGE_RECORDS as u64,
            });
        }
        let max_id = self.records.last().map(|r| r.event_id).unwrap_or(0);
        if self.next_event_id == 0 || self.next_event_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 lineage next_event_id must exceed all event ids".to_owned(),
            ));
        }
        for record in &self.records {
            if record.edges.len() > V2_MAX_LINEAGE_EDGES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "lineage.edges",
                    actual: record.edges.len() as u64,
                    limit: V2_MAX_LINEAGE_EDGES as u64,
                });
            }
            if record.mutation_kind.len() > 64 || record.fate > 2 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 lineage record enum value invalid".to_owned(),
                ));
            }
            for edge in &record.edges {
                if edge.edge_kind > 4 {
                    return Err(ProtocolError::InvalidPayload(
                        "v2 lineage edge kind invalid".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_event_id);
        enc.write_count_u32(
            self.records.len(),
            V2_MAX_LINEAGE_RECORDS,
            "lineage_records",
        )?;
        for record in &self.records {
            enc.write_u64(record.event_id);
            enc.write_u64(record.genome_id);
            write_u64_vec(&mut enc, &record.parent_genome_ids, "lineage.parents")?;
            enc.write_count_u32(record.edges.len(), V2_MAX_LINEAGE_EDGES, "lineage.edges")?;
            for edge in &record.edges {
                enc.write_u64(edge.parent_genome_id);
                enc.write_u64(edge.child_genome_id);
                enc.write_u8(edge.edge_kind);
            }
            enc.write_str_u32(&record.mutation_kind, 64, "mutation_kind")?;
            enc.write_u64(record.tick);
            enc.write_u64(record.cell_id);
            enc.write_u64(record.lineage_id);
            enc.write_u32(record.birth_depth);
            enc.write_u8(record.fate);
            match record.genome_digest {
                Some(digest) => {
                    enc.write_option_tag(true);
                    enc.write_raw(&digest);
                }
                None => enc.write_option_tag(false),
            }
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_event_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_LINEAGE_RECORDS, "lineage_records")?;
        dec.ensure_remaining(count.saturating_mul(8))?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let event_id = dec.read_u64()?;
            let genome_id = dec.read_u64()?;
            let parent_genome_ids =
                read_u64_vec(&mut dec, V2_MAX_LINEAGE_EDGES, "lineage.parents")?;
            let edge_count = dec.read_count_u32(V2_MAX_LINEAGE_EDGES, "lineage.edges")?;
            dec.ensure_remaining(edge_count.saturating_mul(17))?;
            let mut edges = Vec::with_capacity(edge_count);
            for _ in 0..edge_count {
                edges.push(LineageEdgeV2 {
                    parent_genome_id: dec.read_u64()?,
                    child_genome_id: dec.read_u64()?,
                    edge_kind: dec.read_u8()?,
                });
            }
            let mutation_kind = dec.read_string_u32(64, "mutation_kind")?;
            let tick = dec.read_u64()?;
            let cell_id = dec.read_u64()?;
            let lineage_id = dec.read_u64()?;
            let birth_depth = dec.read_u32()?;
            let fate = dec.read_u8()?;
            let genome_digest = if dec.read_option_tag()? {
                let mut digest = [0u8; 32];
                digest.copy_from_slice(dec.read_bytes(32)?);
                Some(digest)
            } else {
                None
            };
            records.push(LineageRecordV2 {
                event_id,
                genome_id,
                parent_genome_ids,
                edges,
                mutation_kind,
                tick,
                cell_id,
                lineage_id,
                birth_depth,
                fate,
                genome_digest,
            });
        }
        dec.finish()?;
        let value = Self {
            next_event_id,
            records,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismComponentV2 {
    pub id: u64,
    pub cells: Vec<u64>,
    pub creation_tick: u64,
    pub predecessors: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrganismEdgeV2 {
    pub cell_a: u64,
    pub cell_b: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismStateV2 {
    pub next_organism_id: u64,
    pub components: Vec<OrganismComponentV2>,
    pub edges: Vec<OrganismEdgeV2>,
}

impl OrganismStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::EvolutionState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.next_organism_id == 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 organism allocator must be positive".to_owned(),
            ));
        }
        ensure_strictly_sorted_by(&self.components, |c| c.id, "organism_components")?;
        if self.components.len() > V2_MAX_ORGANISM_COMPONENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism_components",
                actual: self.components.len() as u64,
                limit: V2_MAX_ORGANISM_COMPONENTS as u64,
            });
        }
        let max_id = self.components.last().map(|c| c.id).unwrap_or(0);
        if self.next_organism_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 organism allocator must exceed all live component ids".to_owned(),
            ));
        }
        for component in &self.components {
            if component.cells.is_empty() {
                return Err(ProtocolError::InvalidPayload(
                    "v2 organism component has no cells".to_owned(),
                ));
            }
            ensure_strictly_sorted_by(&component.cells, |c| *c, "organism_cells")?;
            ensure_strictly_sorted_by(&component.predecessors, |p| *p, "organism_predecessors")?;
            organism_history::check_range(
                &component.predecessors,
                component.id,
                self.next_organism_id,
            )?;
        }
        if self.edges.len() > V2_MAX_ORGANISM_EDGES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism_edges",
                actual: self.edges.len() as u64,
                limit: V2_MAX_ORGANISM_EDGES as u64,
            });
        }
        for edge in &self.edges {
            if edge.cell_a >= edge.cell_b {
                return Err(ProtocolError::InvalidPayload(
                    "v2 organism edge endpoints must be canonical cell_a < cell_b".to_owned(),
                ));
            }
        }
        ensure_strictly_sorted_by(&self.edges, |e| (e.cell_a, e.cell_b), "organism_edges")?;
        Ok(())
    }

    fn layout(&self) -> Result<EvolutionLayout, ProtocolError> {
        EvolutionLayout::measure(
            self.components.iter().map(|c| c.cells.len()).sum(),
            self.edges.len(),
            self.components.iter().map(|c| c.predecessors.as_slice()),
            |id| *id,
        )
    }

    /// Old checkpoint readers cannot decode the compact representation.
    pub fn requires_compact_history(&self) -> Result<bool, ProtocolError> {
        Ok(self.layout()?.compact)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.encode_for_storage(false).map(|(bytes, _)| bytes)
    }

    pub(super) fn encode_for_storage(
        &self,
        paging: bool,
    ) -> Result<(Vec<u8>, bool), ProtocolError> {
        self.validate()?;
        let layout = self.layout()?;
        if layout.compact && !paging {
            return Err(ProtocolError::InvalidPayload(
                "compact history requires pages".into(),
            ));
        }
        let mut enc = Encoder::with_capacity(layout.payload_bytes as usize);
        if layout.compact {
            enc.write_u16(organism_history::COMPACT_HISTORY_VERSION);
        } else {
            write_version(&mut enc);
        }
        enc.write_u64(self.next_organism_id);
        enc.write_count_u32(
            self.components.len(),
            V2_MAX_ORGANISM_COMPONENTS,
            "organism_components",
        )?;
        for component in &self.components {
            enc.write_u64(component.id);
            write_u64_vec(&mut enc, &component.cells, "organism_cells")?;
            enc.write_u64(component.creation_tick);
            if layout.compact {
                organism_history::write(&mut enc, &component.predecessors)?;
            } else {
                write_u64_vec(&mut enc, &component.predecessors, "organism_predecessors")?;
            }
        }
        enc.write_count_u32(self.edges.len(), V2_MAX_ORGANISM_EDGES, "organism_edges")?;
        for edge in &self.edges {
            enc.write_u64(edge.cell_a);
            enc.write_u64(edge.cell_b);
        }
        debug_assert_eq!(enc.len() as u64, layout.payload_bytes);
        Ok((enc.into_bytes(), layout.compact))
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        Self::decode_from_storage(bytes, false)
    }

    pub(super) fn decode_from_storage(bytes: &[u8], paged: bool) -> Result<Self, ProtocolError> {
        largest_section_object(bytes.len() as u64)?;
        let mut dec = Decoder::new(bytes);
        let compact = match dec.read_u16()? {
            V2_SCHEMA_VERSION => false,
            organism_history::COMPACT_HISTORY_VERSION if paged => true,
            version => return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(version)),
        };
        if paged && !compact && bytes.len() as u64 <= crate::DEFAULT_MAX_RAW_OBJECT_BYTES {
            return Err(ProtocolError::InvalidPayload(
                "short paged organism state".into(),
            ));
        }
        let next_organism_id = dec.read_u64()?;
        let component_count =
            dec.read_count_u32(V2_MAX_ORGANISM_COMPONENTS, "organism_components")?;
        // Two IDs, two counts and at least one cell per component.
        dec.ensure_remaining(component_count.saturating_mul(32))?;
        let mut components = Vec::with_capacity(component_count);
        let mut total = 0;
        for _ in 0..component_count {
            let id = dec.read_u64()?;
            components.push(OrganismComponentV2 {
                id,
                cells: read_u64_vec(&mut dec, V2_MAX_CELLS, "organism_cells")?,
                creation_tick: dec.read_u64()?,
                predecessors: if compact {
                    organism_history::read(&mut dec, id, next_organism_id, &mut total)?
                } else {
                    read_u64_vec(
                        &mut dec,
                        V2_MAX_ORGANISM_COMPONENTS,
                        "organism_predecessors",
                    )?
                },
            });
        }
        let edge_count = dec.read_count_u32(V2_MAX_ORGANISM_EDGES, "organism_edges")?;
        dec.ensure_remaining(edge_count.saturating_mul(16))?;
        let mut edges = Vec::with_capacity(edge_count);
        for _ in 0..edge_count {
            edges.push(OrganismEdgeV2 {
                cell_a: dec.read_u64()?,
                cell_b: dec.read_u64()?,
            });
        }
        dec.finish()?;
        let value = Self {
            next_organism_id,
            components,
            edges,
        };
        value.validate()?;
        if compact && !value.layout()?.compact {
            return Err(ProtocolError::InvalidPayload(
                "unnecessary compact history".into(),
            ));
        }
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayInputRecordV2 {
    pub seq: u64,
    pub tick: u64,
    pub phase: u8,
    pub kind_code: u8,
    pub kind_other_tag: Option<u16>,
    pub payload: Vec<u8>,
}

impl ReplayInputRecordV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.kind_code > 4 {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay input kind code invalid".to_owned(),
            ));
        }
        if self.kind_code == 4 {
            if self.kind_other_tag.is_none() {
                return Err(ProtocolError::InvalidPayload(
                    "v2 replay Other kind requires tag".to_owned(),
                ));
            }
        } else if self.kind_other_tag.is_some() {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay non-Other kind must not carry tag".to_owned(),
            ));
        }
        if self.payload.len() > V2_MAX_REPLAY_PAYLOAD_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "replay.payload",
                actual: self.payload.len() as u64,
                limit: V2_MAX_REPLAY_PAYLOAD_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.seq);
        enc.write_u64(self.tick);
        enc.write_u8(self.phase);
        enc.write_u8(self.kind_code);
        write_opt_u16(enc, self.kind_other_tag);
        enc.write_len_bytes_u32(&self.payload, V2_MAX_REPLAY_PAYLOAD_BYTES, "replay.payload")?;
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            seq: dec.read_u64()?,
            tick: dec.read_u64()?,
            phase: dec.read_u8()?,
            kind_code: dec.read_u8()?,
            kind_other_tag: read_opt_u16(dec)?,
            payload: dec
                .read_len_bytes_u32(V2_MAX_REPLAY_PAYLOAD_BYTES, "replay.payload")?
                .to_vec(),
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySegmentV2 {
    pub index: u64,
    pub records: Vec<ReplayInputRecordV2>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayStateV2 {
    pub segment_target_bytes: u64,
    pub segment_max_bytes: u64,
    pub sealed_segments: Vec<ReplaySegmentV2>,
    pub active_records: Vec<ReplayInputRecordV2>,
    pub cursor: u64,
}

impl ReplayStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::JournalSegment
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.segment_target_bytes == 0
            || self.segment_max_bytes == 0
            || self.segment_target_bytes > self.segment_max_bytes
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay segment limits invalid".to_owned(),
            ));
        }
        let mut total_records = 0usize;
        let mut expected_index = 0u64;
        for segment in &self.sealed_segments {
            if segment.index != expected_index {
                return Err(ProtocolError::NonCanonicalOrdering("replay_segments"));
            }
            expected_index = expected_index.saturating_add(1);
            total_records = total_records.saturating_add(segment.records.len());
            for record in &segment.records {
                record.validate()?;
            }
        }
        total_records = total_records.saturating_add(self.active_records.len());
        if total_records > V2_MAX_REPLAY_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "replay_records",
                actual: total_records as u64,
                limit: V2_MAX_REPLAY_RECORDS as u64,
            });
        }
        for record in &self.active_records {
            record.validate()?;
        }
        if self.cursor > total_records as u64 {
            return Err(ProtocolError::InvalidPayload(
                "v2 replay cursor exceeds record count".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.segment_target_bytes);
        enc.write_u64(self.segment_max_bytes);
        enc.write_count_u32(
            self.sealed_segments.len(),
            V2_MAX_REPLAY_RECORDS,
            "replay_segments",
        )?;
        for segment in &self.sealed_segments {
            enc.write_u64(segment.index);
            enc.write_count_u32(
                segment.records.len(),
                V2_MAX_REPLAY_RECORDS,
                "replay_records",
            )?;
            for record in &segment.records {
                record.encode_into(&mut enc)?;
            }
        }
        enc.write_count_u32(
            self.active_records.len(),
            V2_MAX_REPLAY_RECORDS,
            "replay_active_records",
        )?;
        for record in &self.active_records {
            record.encode_into(&mut enc)?;
        }
        enc.write_u64(self.cursor);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let segment_target_bytes = dec.read_u64()?;
        let segment_max_bytes = dec.read_u64()?;
        let segment_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_segments")?;
        dec.ensure_remaining(segment_count.saturating_mul(16))?;
        let mut sealed_segments = Vec::with_capacity(segment_count);
        for _ in 0..segment_count {
            let index = dec.read_u64()?;
            let record_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_records")?;
            dec.ensure_remaining(record_count.saturating_mul(8))?;
            let mut records = Vec::with_capacity(record_count);
            for _ in 0..record_count {
                records.push(ReplayInputRecordV2::decode_from(&mut dec)?);
            }
            sealed_segments.push(ReplaySegmentV2 { index, records });
        }
        let active_count = dec.read_count_u32(V2_MAX_REPLAY_RECORDS, "replay_active_records")?;
        dec.ensure_remaining(active_count.saturating_mul(8))?;
        let mut active_records = Vec::with_capacity(active_count);
        for _ in 0..active_count {
            active_records.push(ReplayInputRecordV2::decode_from(&mut dec)?);
        }
        let cursor = dec.read_u64()?;
        dec.finish()?;
        let value = Self {
            segment_target_bytes,
            segment_max_bytes,
            sealed_segments,
            active_records,
            cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

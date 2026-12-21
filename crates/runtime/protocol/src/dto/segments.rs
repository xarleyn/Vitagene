use super::*;

// ---------------------------------------------------------------------------
// FieldTileV1
// ---------------------------------------------------------------------------

/// One 64×64 field/layer/chunk tile of Q16.16 values (kind `FieldTile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTileV1 {
    pub schema_version: u16,
    pub field_id: u16,
    pub layer: u16,
    pub chunk_x: i32,
    pub chunk_y: i32,
    pub values_q16_16: Vec<i32>,
}

impl FieldTileV1 {
    pub fn zeros(field_id: u16, layer: u16, chunk_x: i32, chunk_y: i32) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            field_id,
            layer,
            chunk_x,
            chunk_y,
            values_q16_16: vec![0; FIELD_TILE_VALUES],
        }
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::FieldTile)?;
        if self.values_q16_16.len() != FIELD_TILE_VALUES {
            return Err(ProtocolError::InvalidPayload(format!(
                "field tile has {} values, expected {FIELD_TILE_VALUES}",
                self.values_q16_16.len()
            )));
        }
        let mut enc = Encoder::with_capacity(14 + FIELD_TILE_VALUES * 4);
        enc.write_u16(self.schema_version);
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_i32(self.chunk_x);
        enc.write_i32(self.chunk_y);
        write_i32_slice(&mut enc, &self.values_q16_16);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::FieldTile)?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        let needed = FIELD_TILE_VALUES
            .checked_mul(4)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(needed)?;
        let values_q16_16 = read_i32_vec(&mut dec, FIELD_TILE_VALUES)?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            field_id,
            layer,
            chunk_x,
            chunk_y,
            values_q16_16,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        let mut key = Vec::with_capacity(12);
        key.extend_from_slice(&self.field_id.to_le_bytes());
        key.extend_from_slice(&self.layer.to_le_bytes());
        key.extend_from_slice(&self.chunk_x.to_le_bytes());
        key.extend_from_slice(&self.chunk_y.to_le_bytes());
        key
    }
}

// ---------------------------------------------------------------------------
// GenomeV1
// ---------------------------------------------------------------------------

/// Canonical immutable genome bytes plus ISA version (kind `Genome`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeV1 {
    pub schema_version: u16,
    pub isa_version: u32,
    pub genome_bytes: Vec<u8>,
}

impl GenomeV1 {
    pub fn new(isa_version: u32, genome_bytes: Vec<u8>) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            isa_version,
            genome_bytes,
        }
    }

    /// Domain-separated genome digest used in the logical key.
    pub fn compute_genome_hash(isa_version: u32, genome_bytes: &[u8]) -> Digest {
        let mut hasher = blake3::Hasher::new();
        hasher.update(GENOME_KEY_DOMAIN);
        hasher.update(&isa_version.to_le_bytes());
        hasher.update(genome_bytes);
        Digest::from_bytes(*hasher.finalize().as_bytes())
    }

    /// Domain-separated genome digest used in the logical key.
    pub fn genome_hash(&self) -> Digest {
        Self::compute_genome_hash(self.isa_version, &self.genome_bytes)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::Genome)?;
        let mut enc = Encoder::with_capacity(8 + self.genome_bytes.len());
        enc.write_u16(self.schema_version);
        enc.write_u32(self.isa_version);
        enc.write_len_bytes_u32(&self.genome_bytes, MAX_GENOME_BYTES, "genome_bytes")?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::Genome)?;
        let isa_version = dec.read_u32()?;
        let genome_bytes = dec
            .read_len_bytes_u32(MAX_GENOME_BYTES, "genome_bytes")?
            .to_vec();
        dec.finish()?;
        Ok(Self {
            schema_version,
            isa_version,
            genome_bytes,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        let mut key = Vec::with_capacity(36);
        key.extend_from_slice(&self.isa_version.to_le_bytes());
        key.extend_from_slice(self.genome_hash().as_bytes());
        key
    }
}

// ---------------------------------------------------------------------------
// LineageSegmentV1
// ---------------------------------------------------------------------------

/// One sealed lineage DAG record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRecordV1 {
    pub lineage_id: u64,
    pub parent_lineage_id: Option<u64>,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub genome_digest: Digest,
    pub mutation_count: u32,
}

/// Immutable lineage segment (kind `LineageSegment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub sealed: bool,
    pub records: Vec<LineageRecordV1>,
}

impl LineageSegmentV1 {
    fn canonical_records(&self) -> Result<Vec<LineageRecordV1>, ProtocolError> {
        let mut records = self.records.clone();
        sort_by_canonical_key(&mut records, |r| r.lineage_id);
        for pair in records.windows(2) {
            if pair[0].lineage_id == pair[1].lineage_id {
                return Err(ProtocolError::DuplicateEntry("lineage records"));
            }
        }
        if records.len() > MAX_SEGMENT_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.records",
                actual: records.len() as u64,
                limit: MAX_SEGMENT_RECORDS as u64,
            });
        }
        Ok(records)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::LineageSegment)?;
        let records = self.canonical_records()?;
        let mut enc = Encoder::with_capacity(64 + records.len() * 64);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_bool(self.sealed);
        enc.write_count_u32(records.len(), MAX_SEGMENT_RECORDS, "lineage.records")?;
        for record in &records {
            enc.write_u64(record.lineage_id);
            match record.parent_lineage_id {
                Some(parent) => {
                    enc.write_option_tag(true);
                    enc.write_u64(parent);
                }
                None => enc.write_option_tag(false),
            }
            enc.write_u64(record.birth_tick);
            enc.write_u32(record.birth_depth);
            enc.write_digest(&record.genome_digest);
            enc.write_u32(record.mutation_count);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::LineageSegment)?;
        let segment_id = dec.read_u64()?;
        let sealed = dec.read_bool()?;
        let count = dec.read_count_u32(MAX_SEGMENT_RECORDS, "lineage.records")?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let lineage_id = dec.read_u64()?;
            let parent_lineage_id = if dec.read_option_tag()? {
                Some(dec.read_u64()?)
            } else {
                None
            };
            let birth_tick = dec.read_u64()?;
            let birth_depth = dec.read_u32()?;
            let genome_digest = dec.read_digest()?;
            let mutation_count = dec.read_u32()?;
            records.push(LineageRecordV1 {
                lineage_id,
                parent_lineage_id,
                birth_tick,
                birth_depth,
                genome_digest,
                mutation_count,
            });
        }
        validate_strictly_sorted_by(&records, |r| r.lineage_id, "lineage records")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            sealed,
            records,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// JournalSegmentV1
// ---------------------------------------------------------------------------

/// One external-input journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecordV1 {
    pub tick: u64,
    pub phase: u16,
    pub sequence: u64,
    pub kind: u16,
    pub payload: Vec<u8>,
}

/// Sealed external-input journal segment (kind `JournalSegment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub sealed: bool,
    pub first_sequence: u64,
    pub records: Vec<JournalRecordV1>,
}

impl JournalSegmentV1 {
    fn canonical_records(&self) -> Result<Vec<JournalRecordV1>, ProtocolError> {
        let mut records = self.records.clone();
        sort_by_canonical_key(&mut records, |r| r.sequence);
        for pair in records.windows(2) {
            if pair[0].sequence == pair[1].sequence {
                return Err(ProtocolError::DuplicateEntry("journal records"));
            }
        }
        if records.len() > MAX_SEGMENT_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "journal.records",
                actual: records.len() as u64,
                limit: MAX_SEGMENT_RECORDS as u64,
            });
        }
        Ok(records)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::JournalSegment)?;
        let records = self.canonical_records()?;
        let mut enc = Encoder::with_capacity(64 + records.len() * 32);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_bool(self.sealed);
        enc.write_u64(self.first_sequence);
        enc.write_count_u32(records.len(), MAX_SEGMENT_RECORDS, "journal.records")?;
        for record in &records {
            enc.write_u64(record.tick);
            enc.write_u16(record.phase);
            enc.write_u64(record.sequence);
            enc.write_u16(record.kind);
            enc.write_len_bytes_u32(&record.payload, MAX_JOURNAL_RECORD_BYTES, "journal.payload")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::JournalSegment)?;
        let segment_id = dec.read_u64()?;
        let sealed = dec.read_bool()?;
        let first_sequence = dec.read_u64()?;
        let count = dec.read_count_u32(MAX_SEGMENT_RECORDS, "journal.records")?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let tick = dec.read_u64()?;
            let phase = dec.read_u16()?;
            let sequence = dec.read_u64()?;
            let kind = dec.read_u16()?;
            let payload = dec
                .read_len_bytes_u32(MAX_JOURNAL_RECORD_BYTES, "journal.payload")?
                .to_vec();
            records.push(JournalRecordV1 {
                tick,
                phase,
                sequence,
                kind,
                payload,
            });
        }
        validate_strictly_sorted_by(&records, |r| r.sequence, "journal records")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            sealed,
            first_sequence,
            records,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// AnalyticsSegmentV1
// ---------------------------------------------------------------------------

/// Derived analytics segment (kind `AnalyticsSegment`, always optional for
/// authoritative state restoration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub payload: Vec<u8>,
}

impl AnalyticsSegmentV1 {
    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::AnalyticsSegment)?;
        let mut enc = Encoder::with_capacity(16 + self.payload.len());
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_len_bytes_u32(
            &self.payload,
            MAX_ANALYTICS_SEGMENT_BYTES,
            "analytics.payload",
        )?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::AnalyticsSegment)?;
        let segment_id = dec.read_u64()?;
        let payload = dec
            .read_len_bytes_u32(MAX_ANALYTICS_SEGMENT_BYTES, "analytics.payload")?
            .to_vec();
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            payload,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

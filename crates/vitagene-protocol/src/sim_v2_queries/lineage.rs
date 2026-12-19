use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetLineage
// ---------------------------------------------------------------------------

/// One lineage DAG node (mirrors `LineageRecordV1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeV1 {
    pub lineage_id: u64,
    pub parent_lineage_id: Option<u64>,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub genome_digest: Digest,
    pub mutation_count: u32,
}

impl LineageNodeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_lineage_id == Some(self.lineage_id) {
            return Err(ProtocolError::InvalidPayload(format!(
                "lineage {} cannot be its own parent",
                self.lineage_id
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.lineage_id);
        write_option_u64(enc, self.parent_lineage_id);
        enc.write_u64(self.birth_tick);
        enc.write_u32(self.birth_depth);
        enc.write_digest(&self.genome_digest);
        enc.write_u32(self.mutation_count);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            lineage_id: dec.read_u64()?,
            parent_lineage_id: read_option_u64(dec)?,
            birth_tick: dec.read_u64()?,
            birth_depth: dec.read_u32()?,
            genome_digest: dec.read_digest()?,
            mutation_count: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed lineage DAG/event payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineageEventPayloadV1 {
    Birth {
        lineage_id: u64,
        cell_id: u64,
        parent_lineage_id: Option<u64>,
        genome: GenomeRefV1,
    },
    Division {
        parent_cell_id: u64,
        child_cell_id: u64,
        parent_lineage_id: u64,
        child_lineage_id: u64,
        genome: GenomeRefV1,
    },
    Death {
        lineage_id: u64,
        cell_id: u64,
    },
    Mutation {
        lineage_id: u64,
        cell_id: u64,
        from_genome: GenomeRefV1,
        to_genome: GenomeRefV1,
    },
    HorizontalTransfer {
        donor_lineage_id: u64,
        recipient_lineage_id: u64,
        recipient_cell_id: u64,
        genome: GenomeRefV1,
    },
}

impl LineageEventPayloadV1 {
    pub const fn kind(&self) -> SimV2LineageEventKind {
        match self {
            Self::Birth { .. } => SimV2LineageEventKind::Birth,
            Self::Division { .. } => SimV2LineageEventKind::Division,
            Self::Death { .. } => SimV2LineageEventKind::Death,
            Self::Mutation { .. } => SimV2LineageEventKind::Mutation,
            Self::HorizontalTransfer { .. } => SimV2LineageEventKind::HorizontalTransfer,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::Mutation {
            from_genome,
            to_genome,
            ..
        } = self
            && from_genome == to_genome
        {
            return Err(ProtocolError::InvalidPayload(
                "lineage mutation requires distinct from_genome and to_genome".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.kind().as_u16());
        match self {
            Self::Birth {
                lineage_id,
                cell_id,
                parent_lineage_id,
                genome,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
                write_option_u64(enc, *parent_lineage_id);
                genome.encode_into(enc);
            }
            Self::Division {
                parent_cell_id,
                child_cell_id,
                parent_lineage_id,
                child_lineage_id,
                genome,
            } => {
                enc.write_u64(*parent_cell_id);
                enc.write_u64(*child_cell_id);
                enc.write_u64(*parent_lineage_id);
                enc.write_u64(*child_lineage_id);
                genome.encode_into(enc);
            }
            Self::Death {
                lineage_id,
                cell_id,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
            }
            Self::Mutation {
                lineage_id,
                cell_id,
                from_genome,
                to_genome,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
                from_genome.encode_into(enc);
                to_genome.encode_into(enc);
            }
            Self::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                recipient_cell_id,
                genome,
            } => {
                enc.write_u64(*donor_lineage_id);
                enc.write_u64(*recipient_lineage_id);
                enc.write_u64(*recipient_cell_id);
                genome.encode_into(enc);
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let kind_raw = dec.read_u16()?;
        let kind = SimV2LineageEventKind::from_u16(kind_raw)?;
        let payload = match kind {
            SimV2LineageEventKind::Birth => Self::Birth {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
                parent_lineage_id: read_option_u64(dec)?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::Division => Self::Division {
                parent_cell_id: dec.read_u64()?,
                child_cell_id: dec.read_u64()?,
                parent_lineage_id: dec.read_u64()?,
                child_lineage_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::Death => Self::Death {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
            },
            SimV2LineageEventKind::Mutation => Self::Mutation {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
                from_genome: GenomeRefV1::decode_from(dec)?,
                to_genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::HorizontalTransfer => Self::HorizontalTransfer {
                donor_lineage_id: dec.read_u64()?,
                recipient_lineage_id: dec.read_u64()?,
                recipient_cell_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
        };
        payload.validate()?;
        Ok(payload)
    }
}

/// One typed lineage event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEventV1 {
    pub sequence: u64,
    pub tick: u64,
    pub payload: LineageEventPayloadV1,
}

impl LineageEventV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.payload.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.sequence);
        enc.write_u64(self.tick);
        self.payload.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            sequence: dec.read_u64()?,
            tick: dec.read_u64()?,
            payload: LineageEventPayloadV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Lineage DAG page and optional typed events (`GetLineage` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageViewV1 {
    pub snapshot: SnapshotRefV1,
    pub start_lineage_id: Option<u64>,
    pub nodes: Vec<LineageNodeV1>,
    pub events: Vec<LineageEventV1>,
    pub next_cursor: Option<Vec<u8>>,
}

fn validate_lineage_acyclic(nodes: &[LineageNodeV1]) -> Result<(), ProtocolError> {
    let parents: BTreeMap<u64, Option<u64>> = nodes
        .iter()
        .map(|node| (node.lineage_id, node.parent_lineage_id))
        .collect();
    let mut resolved: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    for node in nodes {
        if resolved.contains(&node.lineage_id) {
            continue;
        }
        let mut trail: Vec<u64> = Vec::new();
        let mut current = node.lineage_id;
        loop {
            if trail.contains(&current) {
                return Err(ProtocolError::InvalidPayload(
                    "lineage DAG contains a cycle".to_owned(),
                ));
            }
            if resolved.contains(&current) {
                break;
            }
            trail.push(current);
            match parents.get(&current).copied().flatten() {
                Some(parent) if parents.contains_key(&parent) => current = parent,
                _ => break,
            }
        }
        resolved.extend(trail);
    }
    Ok(())
}

impl LineageViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.nodes.len() > SIM_V2_QUERY_MAX_LINEAGE_NODES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.nodes",
                actual: self.nodes.len() as u64,
                limit: SIM_V2_QUERY_MAX_LINEAGE_NODES as u64,
            });
        }
        validate_strictly_sorted_by(&self.nodes, |n| n.lineage_id, "lineage.nodes")?;
        for node in &self.nodes {
            node.validate()?;
        }
        validate_lineage_acyclic(&self.nodes)?;
        if self.events.len() > SIM_V2_QUERY_MAX_LINEAGE_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.events",
                actual: self.events.len() as u64,
                limit: SIM_V2_QUERY_MAX_LINEAGE_EVENTS as u64,
            });
        }
        validate_strictly_sorted_by(&self.events, |e| (e.tick, e.sequence), "lineage.events")?;
        for event in &self.events {
            event.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_option_u64(enc, self.start_lineage_id);
        enc.write_count_u32(
            self.nodes.len(),
            SIM_V2_QUERY_MAX_LINEAGE_NODES,
            "lineage.nodes",
        )?;
        for node in &self.nodes {
            node.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.events.len(),
            SIM_V2_QUERY_MAX_LINEAGE_EVENTS,
            "lineage.events",
        )?;
        for event in &self.events {
            event.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let start_lineage_id = read_option_u64(dec)?;
        let node_count = dec.read_count_u32(SIM_V2_QUERY_MAX_LINEAGE_NODES, "lineage.nodes")?;
        checked_ensure_remaining(dec, node_count, 55)?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(LineageNodeV1::decode_from(dec)?);
        }
        let event_count = dec.read_count_u32(SIM_V2_QUERY_MAX_LINEAGE_EVENTS, "lineage.events")?;
        checked_ensure_remaining(dec, event_count, 18)?;
        let mut events = Vec::with_capacity(event_count);
        for _ in 0..event_count {
            events.push(LineageEventV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            start_lineage_id,
            nodes,
            events,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

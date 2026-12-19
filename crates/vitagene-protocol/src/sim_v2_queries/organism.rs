use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetOrganism
// ---------------------------------------------------------------------------

/// Derived connected-component view of an organism (`GetOrganism` result).
///
/// `organism_id` is the minimum live `cell_id` in the component (a stable,
/// deterministic handle; organisms are never stored as objects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismViewV1 {
    pub snapshot: SnapshotRefV1,
    pub anchor_cell_id: u64,
    pub organism_id: u64,
    pub component_cell_count: u32,
    pub cell_ids: Vec<u64>,
    pub next_cursor: Option<Vec<u8>>,
}

impl OrganismViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.cell_ids.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "organism page must contain at least one cell".to_owned(),
            ));
        }
        if self.cell_ids.len() > SIM_V2_QUERY_MAX_ORGANISM_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism.cell_ids",
                actual: self.cell_ids.len() as u64,
                limit: SIM_V2_QUERY_MAX_ORGANISM_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(&self.cell_ids, |id| *id, "organism.cell_ids")?;
        if self.organism_id > self.anchor_cell_id {
            return Err(ProtocolError::InvalidPayload(
                "organism_id must not exceed anchor_cell_id".to_owned(),
            ));
        }
        if self.organism_id > self.cell_ids[0] {
            return Err(ProtocolError::InvalidPayload(
                "organism_id must not exceed the first cell_id".to_owned(),
            ));
        }
        if (self.component_cell_count as usize) < self.cell_ids.len() {
            return Err(ProtocolError::InvalidPayload(
                "component_cell_count must cover the returned page".to_owned(),
            ));
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.anchor_cell_id);
        enc.write_u64(self.organism_id);
        enc.write_u32(self.component_cell_count);
        enc.write_count_u32(
            self.cell_ids.len(),
            SIM_V2_QUERY_MAX_ORGANISM_CELLS,
            "organism.cell_ids",
        )?;
        for &id in &self.cell_ids {
            enc.write_u64(id);
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let anchor_cell_id = dec.read_u64()?;
        let organism_id = dec.read_u64()?;
        let component_cell_count = dec.read_u32()?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_ORGANISM_CELLS, "organism.cell_ids")?;
        checked_ensure_remaining(dec, count, 8)?;
        let mut cell_ids = Vec::with_capacity(count);
        for _ in 0..count {
            cell_ids.push(dec.read_u64()?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            anchor_cell_id,
            organism_id,
            component_cell_count,
            cell_ids,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

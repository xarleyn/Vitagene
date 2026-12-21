use super::*;

/// Milestones page plus optional detector state (`GetMilestones` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestonesResultV1 {
    pub snapshot: SnapshotRefV1,
    pub events: Vec<MilestoneEventV1>,
    pub detector_state: Option<DetectorStateV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl MilestonesResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.events.len() > SIM_V2_QUERY_MAX_MILESTONE_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "milestones.events",
                actual: self.events.len() as u64,
                limit: SIM_V2_QUERY_MAX_MILESTONE_EVENTS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.events,
            |event| (event.tick, event.sequence),
            "milestones.events",
        )?;
        for event in &self.events {
            event.validate()?;
        }
        if let Some(state) = &self.detector_state {
            state.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_count_u32(
            self.events.len(),
            SIM_V2_QUERY_MAX_MILESTONE_EVENTS,
            "milestones.events",
        )?;
        for event in &self.events {
            event.encode_into(enc)?;
        }
        match &self.detector_state {
            Some(state) => {
                enc.write_option_tag(true);
                state.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_MILESTONE_EVENTS, "milestones.events")?;
        checked_ensure_remaining(dec, count, 20)?;
        let mut events = Vec::with_capacity(count);
        for _ in 0..count {
            events.push(MilestoneEventV1::decode_from(dec)?);
        }
        let detector_state = if dec.read_option_tag()? {
            Some(DetectorStateV1::decode_from(dec)?)
        } else {
            None
        };
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            events,
            detector_state,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

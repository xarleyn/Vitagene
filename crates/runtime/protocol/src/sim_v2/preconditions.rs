use super::*;

// ---------------------------------------------------------------------------
// Shared precondition and conservation DTOs
// ---------------------------------------------------------------------------

/// Expected committed-state preconditions binding a proposal or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreconditionsV1 {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub expected_tick: u64,
    pub expected_revision: u64,
    pub expected_state_hash: Option<Digest>,
}

impl PreconditionsV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.expected_tick);
        enc.write_u64(self.expected_revision);
        match &self.expected_state_hash {
            Some(digest) => {
                enc.write_option_tag(true);
                enc.write_digest(digest);
            }
            None => enc.write_option_tag(false),
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let expected_tick = dec.read_u64()?;
        let expected_revision = dec.read_u64()?;
        let expected_state_hash = if dec.read_option_tag()? {
            Some(dec.read_digest()?)
        } else {
            None
        };
        Ok(Self {
            world_id,
            branch_id,
            world_epoch,
            expected_tick,
            expected_revision,
            expected_state_hash,
        })
    }
}

/// Explicit external matter/energy delta logged by the conservation audit for
/// an intervention. Raw integer units (`1E = 65536 raw`, matter `1q = 65536
/// raw`); signed so sources and sinks are both representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExternalConservationDeltaV1 {
    pub matter_raw: i64,
    pub energy_raw: i64,
}

impl ExternalConservationDeltaV1 {
    pub const fn new(matter_raw: i64, energy_raw: i64) -> Self {
        Self {
            matter_raw,
            energy_raw,
        }
    }

    pub const fn is_zero(&self) -> bool {
        self.matter_raw == 0 && self.energy_raw == 0
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_i64(self.matter_raw);
        enc.write_i64(self.energy_raw);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            matter_raw: dec.read_i64()?,
            energy_raw: dec.read_i64()?,
        })
    }
}

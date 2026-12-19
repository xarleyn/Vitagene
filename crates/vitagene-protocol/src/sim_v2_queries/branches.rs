use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetBranches / world metadata
// ---------------------------------------------------------------------------

/// Observational world metadata (mirrors `WorldConfigV1` without persistence
/// identity; bound to the same snapshot as the query).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldMetadataViewV1 {
    pub world_id: WorldId,
    pub seed: u64,
    pub tick_rate_hz: u16,
    pub chunk_size: u16,
    pub width_chunks: u32,
    pub height_chunks: u32,
    pub topology: SimV2Topology,
    pub scenario_id: String,
    pub isa_version: u32,
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub determinism_profile: String,
}

impl WorldMetadataViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.tick_rate_hz == 0 || self.chunk_size == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world metadata tick_rate_hz and chunk_size must be non-zero".to_owned(),
            ));
        }
        if self.width_chunks == 0 || self.height_chunks == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world metadata dimensions must be non-zero".to_owned(),
            ));
        }
        validate_bounded_text(
            &self.scenario_id,
            SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
            "world.scenario_id",
        )?;
        validate_bounded_text(
            &self.determinism_profile,
            SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
            "world.determinism_profile",
        )
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u64(self.seed);
        enc.write_u16(self.tick_rate_hz);
        enc.write_u16(self.chunk_size);
        enc.write_u32(self.width_chunks);
        enc.write_u32(self.height_chunks);
        enc.write_u16(self.topology.as_u16());
        enc.write_str_u32(
            &self.scenario_id,
            SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
            "world.scenario_id",
        )?;
        enc.write_u32(self.isa_version);
        enc.write_u32(self.ruleset_version);
        enc.write_digest(&self.ruleset_hash);
        enc.write_str_u32(
            &self.determinism_profile,
            SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
            "world.determinism_profile",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            world_id: read_world_id(dec)?,
            seed: dec.read_u64()?,
            tick_rate_hz: dec.read_u16()?,
            chunk_size: dec.read_u16()?,
            width_chunks: dec.read_u32()?,
            height_chunks: dec.read_u32()?,
            topology: SimV2Topology::from_u16(dec.read_u16()?)?,
            scenario_id: read_bounded_text(
                dec,
                SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
                "world.scenario_id",
            )?,
            isa_version: dec.read_u32()?,
            ruleset_version: dec.read_u32()?,
            ruleset_hash: dec.read_digest()?,
            determinism_profile: read_bounded_text(
                dec,
                SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
                "world.determinism_profile",
            )?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Branch metadata entry (catalog/sidecar view; not persisted state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSummaryV1 {
    pub branch_id: BranchId,
    pub branch_name: String,
    pub parent_branch_id: Option<BranchId>,
    pub fork_checkpoint_id: Option<CheckpointId>,
    pub head_checkpoint_id: Option<CheckpointId>,
    pub is_current: bool,
}

impl BranchSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_bounded_text(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        if self.parent_branch_id == Some(self.branch_id) {
            return Err(ProtocolError::InvalidPayload(
                "branch cannot be its own parent".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_str_u32(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        match self.parent_branch_id {
            Some(id) => {
                enc.write_option_tag(true);
                enc.write_raw(id.as_bytes());
            }
            None => enc.write_option_tag(false),
        }
        write_optional_checkpoint(enc, self.fork_checkpoint_id);
        write_optional_checkpoint(enc, self.head_checkpoint_id);
        enc.write_bool(self.is_current);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let branch_id = read_branch_id(dec)?;
        let branch_name = read_bounded_text(dec, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        let parent_branch_id = if dec.read_option_tag()? {
            Some(read_branch_id(dec)?)
        } else {
            None
        };
        let fork_checkpoint_id = read_optional_checkpoint(dec)?;
        let head_checkpoint_id = read_optional_checkpoint(dec)?;
        let is_current = dec.read_bool()?;
        let value = Self {
            branch_id,
            branch_name,
            parent_branch_id,
            fork_checkpoint_id,
            head_checkpoint_id,
            is_current,
        };
        value.validate()?;
        Ok(value)
    }
}

/// World metadata and branches page (`GetBranches` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchesViewV1 {
    pub snapshot: SnapshotRefV1,
    pub world: WorldMetadataViewV1,
    pub current_branch_id: BranchId,
    pub branches: Vec<BranchSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl BranchesViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.world.validate()?;
        if self.branches.len() > SIM_V2_QUERY_MAX_BRANCHES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "branches.entries",
                actual: self.branches.len() as u64,
                limit: SIM_V2_QUERY_MAX_BRANCHES as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.branches,
            |branch| *branch.branch_id.as_bytes(),
            "branches.entries",
        )?;
        for branch in &self.branches {
            branch.validate()?;
            if branch.is_current && branch.branch_id != self.current_branch_id {
                return Err(ProtocolError::InvalidPayload(
                    "branch marked current does not match current_branch_id".to_owned(),
                ));
            }
            if !branch.is_current && branch.branch_id == self.current_branch_id {
                return Err(ProtocolError::InvalidPayload(
                    "current_branch_id entry must be marked current".to_owned(),
                ));
            }
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.world.encode_into(enc)?;
        enc.write_raw(self.current_branch_id.as_bytes());
        enc.write_count_u32(
            self.branches.len(),
            SIM_V2_QUERY_MAX_BRANCHES,
            "branches.entries",
        )?;
        for branch in &self.branches {
            branch.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let world = WorldMetadataViewV1::decode_from(dec)?;
        let current_branch_id = read_branch_id(dec)?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_BRANCHES, "branches.entries")?;
        checked_ensure_remaining(dec, count, 20)?;
        let mut branches = Vec::with_capacity(count);
        for _ in 0..count {
            branches.push(BranchSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            world,
            current_branch_id,
            branches,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

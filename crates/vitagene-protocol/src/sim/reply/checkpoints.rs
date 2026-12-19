use super::*;

/// Checkpoint summary from the catalog/manifest (`label` and `pinned` are
/// catalog metadata and are not part of the manifest or state hash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSummaryV1 {
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub sim_time_q32_32: i64,
    pub reasons: Vec<CheckpointReason>,
    pub parent_checkpoint_id: Option<CheckpointId>,
    pub engine_build_id: String,
    pub ruleset_hash: Digest,
    pub isa_version: u32,
    pub snapshot_schema_version: u16,
    pub determinism_profile: String,
    pub state_hash: Digest,
    pub section_count: u32,
    pub label: Option<String>,
    pub pinned: bool,
}

impl CheckpointSummaryV1 {
    /// Build a canonical summary from a manifest plus catalog metadata.
    pub fn from_manifest(
        manifest: &ManifestV1,
        label: Option<String>,
        pinned: bool,
    ) -> Result<Self, ProtocolError> {
        let mut reasons = manifest.reasons.clone();
        reasons.sort_by_key(|r| r.as_u16());
        reasons.dedup();
        let value = Self {
            checkpoint_id: manifest.checkpoint_id()?,
            world_id: manifest.world_id,
            branch_id: manifest.branch_id,
            tick: manifest.tick,
            sim_time_q32_32: manifest.sim_time_q32_32,
            reasons,
            parent_checkpoint_id: manifest.parent_checkpoint_id,
            engine_build_id: manifest.engine_build_id.clone(),
            ruleset_hash: manifest.ruleset_hash,
            isa_version: manifest.isa_version,
            snapshot_schema_version: manifest.snapshot_schema_version,
            determinism_profile: manifest.determinism_profile.clone(),
            state_hash: manifest.state_hash,
            section_count: u32::try_from(manifest.sections.len()).map_err(|_| {
                ProtocolError::LengthOverflow {
                    field: "section_count",
                }
            })?,
            label,
            pinned,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.snapshot_schema_version != V1_SCHEMA_VERSION
            && self.snapshot_schema_version != crate::registry::V2_SCHEMA_VERSION
        {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                self.snapshot_schema_version,
            ));
        }
        if self.reasons.len() > MAX_MANIFEST_REASONS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "checkpoint.reasons",
                actual: self.reasons.len() as u64,
                limit: MAX_MANIFEST_REASONS as u64,
            });
        }
        validate_strictly_sorted_by(&self.reasons, |r| r.as_u16(), "checkpoint.reasons")?;
        if self.engine_build_id.len() > MAX_ENGINE_BUILD_ID_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "engine_build_id",
                actual: self.engine_build_id.len() as u64,
                limit: MAX_ENGINE_BUILD_ID_BYTES as u64,
            });
        }
        if self.determinism_profile.len() > MAX_DETERMINISM_PROFILE_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "determinism_profile",
                actual: self.determinism_profile.len() as u64,
                limit: MAX_DETERMINISM_PROFILE_BYTES as u64,
            });
        }
        if self.section_count > MAX_MANIFEST_SECTIONS as u32 {
            return Err(ProtocolError::InvalidPayload(format!(
                "section_count {} exceeds manifest limit {MAX_MANIFEST_SECTIONS}",
                self.section_count
            )));
        }
        validate_optional_non_empty_str(&self.label, SIM_MAX_LABEL_BYTES, "label")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.tick);
        enc.write_i64(self.sim_time_q32_32);
        enc.write_count_u32(
            self.reasons.len(),
            MAX_MANIFEST_REASONS,
            "checkpoint.reasons",
        )?;
        for reason in &self.reasons {
            enc.write_u16(reason.as_u16());
        }
        write_option_checkpoint(enc, self.parent_checkpoint_id);
        enc.write_str_u32(
            &self.engine_build_id,
            MAX_ENGINE_BUILD_ID_BYTES,
            "engine_build_id",
        )?;
        enc.write_digest(&self.ruleset_hash);
        enc.write_u32(self.isa_version);
        enc.write_u16(self.snapshot_schema_version);
        enc.write_str_u32(
            &self.determinism_profile,
            MAX_DETERMINISM_PROFILE_BYTES,
            "determinism_profile",
        )?;
        enc.write_digest(&self.state_hash);
        enc.write_u32(self.section_count);
        write_option_string(enc, self.label.as_deref(), SIM_MAX_LABEL_BYTES, "label")?;
        enc.write_bool(self.pinned);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let checkpoint_id = read_checkpoint_id(dec)?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let tick = dec.read_u64()?;
        let sim_time_q32_32 = dec.read_i64()?;
        let reason_count = dec.read_count_u32(MAX_MANIFEST_REASONS, "checkpoint.reasons")?;
        dec.ensure_remaining(reason_count.saturating_mul(2))?;
        let mut reasons = Vec::with_capacity(reason_count);
        for _ in 0..reason_count {
            reasons.push(CheckpointReason::from_u16(dec.read_u16()?)?);
        }
        let parent_checkpoint_id = read_option_checkpoint(dec)?;
        let engine_build_id = dec.read_string_u32(MAX_ENGINE_BUILD_ID_BYTES, "engine_build_id")?;
        let ruleset_hash = dec.read_digest()?;
        let isa_version = dec.read_u32()?;
        let snapshot_schema_version = dec.read_u16()?;
        let determinism_profile =
            dec.read_string_u32(MAX_DETERMINISM_PROFILE_BYTES, "determinism_profile")?;
        let state_hash = dec.read_digest()?;
        let section_count = dec.read_u32()?;
        let label = read_option_string(dec, SIM_MAX_LABEL_BYTES, "label")?;
        let pinned = dec.read_bool()?;
        let value = Self {
            checkpoint_id,
            world_id,
            branch_id,
            tick,
            sim_time_q32_32,
            reasons,
            parent_checkpoint_id,
            engine_build_id,
            ruleset_hash,
            isa_version,
            snapshot_schema_version,
            determinism_profile,
            state_hash,
            section_count,
            label,
            pinned,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetCheckpoints` result page (`checkpoints` sorted strictly by
/// `(tick, checkpoint_id)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointListV1 {
    pub branch_id: BranchId,
    pub checkpoints: Vec<CheckpointSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl CheckpointListV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.checkpoints.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "checkpoints",
                actual: self.checkpoints.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.checkpoints,
            |c| (c.tick, c.checkpoint_id),
            "checkpoints",
        )?;
        for checkpoint in &self.checkpoints {
            checkpoint.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_count_u32(
            self.checkpoints.len(),
            SIM_MAX_PAGE_LIMIT as usize,
            "checkpoints",
        )?;
        for checkpoint in &self.checkpoints {
            checkpoint.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let branch_id = read_branch_id(dec)?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "checkpoints")?;
        let min_bytes = count
            .checked_mul(169)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut checkpoints = Vec::with_capacity(count);
        for _ in 0..count {
            checkpoints.push(CheckpointSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let value = Self {
            branch_id,
            checkpoints,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

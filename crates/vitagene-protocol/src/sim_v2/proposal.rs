use super::*;

// ---------------------------------------------------------------------------
// Genome embedding helpers
// ---------------------------------------------------------------------------

fn validate_genome(genome: &GenomeV1) -> Result<(), ProtocolError> {
    // Enforces the v1 Genome schema version and byte limit.
    let _ = genome.encode_payload()?;
    if genome.isa_version == 0 {
        return Err(ProtocolError::InvalidPayload(
            "genome isa_version must be non-zero".to_owned(),
        ));
    }
    if genome.genome_bytes.is_empty() {
        return Err(ProtocolError::InvalidPayload(
            "genome bytes must not be empty".to_owned(),
        ));
    }
    Ok(())
}

fn encode_genome(genome: &GenomeV1, enc: &mut Encoder) -> Result<(), ProtocolError> {
    validate_genome(genome)?;
    let payload = genome.encode_payload()?;
    enc.write_len_bytes_u32(&payload, SIM_V2_MAX_GENOME_PAYLOAD_BYTES, "genome_payload")
}

fn decode_genome(dec: &mut Decoder<'_>) -> Result<GenomeV1, ProtocolError> {
    let payload = dec.read_len_bytes_u32(SIM_V2_MAX_GENOME_PAYLOAD_BYTES, "genome_payload")?;
    let genome = GenomeV1::decode_payload(payload)?;
    validate_genome(&genome)?;
    Ok(genome)
}

pub(crate) fn validate_genome_ref(
    genome: &GenomeRefV1,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if genome.isa_version == 0 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field}.isa_version must be non-zero"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Intervention proposal payloads
// ---------------------------------------------------------------------------

/// Placement of a new founder cell in Q16.16 world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPlacementV1 {
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub orientation_q16_16: i32,
}

impl SpawnPlacementV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.orientation_q16_16);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
            orientation_q16_16: dec.read_i32()?,
        })
    }
}

/// `InjectGenome`: create a NEW founder cell from a validated immutable
/// genome at the committed tick boundary. Existing cells are never mutated.
/// Initial matter/energy are accounted as explicit external input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectGenomeProposalV1 {
    pub genome: GenomeV1,
    pub placement: SpawnPlacementV1,
    pub initial_matter_raw: u64,
    pub initial_energy_raw: u64,
    pub selection_origin: SelectionOriginV1,
}

impl InjectGenomeProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_genome(&self.genome)?;
        if self.initial_matter_raw == 0 || self.initial_matter_raw > i64::MAX as u64 {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome.initial_matter_raw must be in 1..=i64::MAX".to_owned(),
            ));
        }
        if self.initial_energy_raw == 0 || self.initial_energy_raw > i64::MAX as u64 {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome.initial_energy_raw must be in 1..=i64::MAX".to_owned(),
            ));
        }
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            return Err(ProtocolError::InvalidPayload(
                "inject_genome selection_origin must be UserDirected or Mixed".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        encode_genome(&self.genome, enc)?;
        self.placement.encode_into(enc);
        enc.write_u64(self.initial_matter_raw);
        enc.write_u64(self.initial_energy_raw);
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            genome: decode_genome(dec)?,
            placement: SpawnPlacementV1::decode_from(dec)?,
            initial_matter_raw: dec.read_u64()?,
            initial_energy_raw: dec.read_u64()?,
            selection_origin: SelectionOriginV1::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `ReplaceGenomeResetVm`: replace the genome of an existing live cell with a
/// new validated immutable genome and reset its GeneVM state. Cell identity,
/// position, orientation, age, birth identity, bonds and remaining resources
/// are preserved. Live register/memory/IP edits are not expressible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceGenomeResetVmProposalV1 {
    pub cell_id: u64,
    pub expected_current_genome: GenomeRefV1,
    pub replacement_genome: GenomeV1,
    pub selection_origin: SelectionOriginV1,
}

impl ReplaceGenomeResetVmProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_genome_ref(&self.expected_current_genome, "expected_current_genome")?;
        validate_genome(&self.replacement_genome)?;
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            return Err(ProtocolError::InvalidPayload(
                "replace_genome_reset_vm selection_origin must be UserDirected or Mixed".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        self.expected_current_genome.encode_into(enc);
        encode_genome(&self.replacement_genome, enc)?;
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            expected_current_genome: GenomeRefV1::decode_from(dec)?,
            replacement_genome: decode_genome(dec)?,
            selection_origin: SelectionOriginV1::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Minimal v1 allowlist of typed environment operations. There is no generic
/// field setter: only chunk-addressed light chunks and audited matter pulses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvironmentOperationV1 {
    /// Set a uniform Q16.16 target on one Light-layer chunk.
    SetLightChunk {
        field_id: u16,
        layer: u16,
        chunk_x: i32,
        chunk_y: i32,
        target_q16_16: i32,
    },
    /// Apply a signed matter source (`> 0`) or sink (`< 0`) pulse to one
    /// field chunk; `delta_q16_16` must be non-zero.
    ApplyMatterPulse {
        field_id: u16,
        layer: u16,
        chunk_x: i32,
        chunk_y: i32,
        delta_q16_16: i64,
    },
}

impl EnvironmentOperationV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::ApplyMatterPulse { delta_q16_16, .. } = self
            && *delta_q16_16 == 0
        {
            return Err(ProtocolError::InvalidPayload(
                "environment ApplyMatterPulse delta_q16_16 must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    fn tag(&self) -> u16 {
        match self {
            Self::SetLightChunk { .. } => 1,
            Self::ApplyMatterPulse { .. } => 2,
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::SetLightChunk {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                target_q16_16,
            } => {
                enc.write_u16(*field_id);
                enc.write_u16(*layer);
                enc.write_i32(*chunk_x);
                enc.write_i32(*chunk_y);
                enc.write_i32(*target_q16_16);
            }
            Self::ApplyMatterPulse {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                delta_q16_16,
            } => {
                enc.write_u16(*field_id);
                enc.write_u16(*layer);
                enc.write_i32(*chunk_x);
                enc.write_i32(*chunk_y);
                enc.write_i64(*delta_q16_16);
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        let value = match tag {
            1 => Self::SetLightChunk {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                target_q16_16: dec.read_i32()?,
            },
            2 => Self::ApplyMatterPulse {
                field_id,
                layer,
                chunk_x,
                chunk_y,
                delta_q16_16: dec.read_i64()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "EnvironmentOperationV1",
                    value: other as u64,
                });
            }
        };
        value.validate()?;
        Ok(value)
    }
}

/// `EditEnvironment`: allowlisted typed environment operations with explicit
/// declared external mass/energy delta and an audit label. Execution belongs
/// to a future scheduler implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditEnvironmentProposalV1 {
    pub operations: Vec<EnvironmentOperationV1>,
    pub declared_external_delta: ExternalConservationDeltaV1,
    pub audit_label: String,
    pub selection_origin: SelectionOriginV1,
}

impl EditEnvironmentProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.operations.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "edit_environment requires at least one operation".to_owned(),
            ));
        }
        if self.operations.len() > SIM_V2_MAX_ENV_OPS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "edit_environment.operations",
                actual: self.operations.len() as u64,
                limit: SIM_V2_MAX_ENV_OPS as u64,
            });
        }
        for operation in &self.operations {
            operation.validate()?;
        }
        validate_bounded_text(
            &self.audit_label,
            SIM_V2_MAX_AUDIT_LABEL_BYTES,
            "edit_environment.audit_label",
        )?;
        if !matches!(
            self.selection_origin,
            SelectionOriginV1::UserDirected
                | SelectionOriginV1::Mixed
                | SelectionOriginV1::ScenarioDirected
        ) {
            return Err(ProtocolError::InvalidPayload(
                "edit_environment selection_origin must be UserDirected, Mixed or ScenarioDirected"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.operations.len(),
            SIM_V2_MAX_ENV_OPS,
            "edit_environment.operations",
        )?;
        for operation in &self.operations {
            operation.encode_into(enc)?;
        }
        self.declared_external_delta.encode_into(enc);
        enc.write_str_u32(
            &self.audit_label,
            SIM_V2_MAX_AUDIT_LABEL_BYTES,
            "edit_environment.audit_label",
        )?;
        enc.write_u16(self.selection_origin.as_u16());
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let count = dec.read_count_u32(SIM_V2_MAX_ENV_OPS, "edit_environment.operations")?;
        let mut operations = Vec::with_capacity(count);
        for _ in 0..count {
            operations.push(EnvironmentOperationV1::decode_from(dec)?);
        }
        let declared_external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let audit_label =
            dec.read_string_u32(SIM_V2_MAX_AUDIT_LABEL_BYTES, "edit_environment.audit_label")?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let value = Self {
            operations,
            declared_external_delta,
            audit_label,
            selection_origin,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed intervention kind carried by a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionKindV1 {
    InjectGenome(InjectGenomeProposalV1),
    ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1),
    EditEnvironment(EditEnvironmentProposalV1),
}

impl InterventionKindV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::InjectGenome(params) => params.validate(),
            Self::ReplaceGenomeResetVm(params) => params.validate(),
            Self::EditEnvironment(params) => params.validate(),
        }
    }

    /// Selection origin carried by the intervention payload.
    pub fn selection_origin(&self) -> SelectionOriginV1 {
        match self {
            Self::InjectGenome(params) => params.selection_origin,
            Self::ReplaceGenomeResetVm(params) => params.selection_origin,
            Self::EditEnvironment(params) => params.selection_origin,
        }
    }

    /// Sidecar provenance kind for this intervention.
    pub fn provenance_kind(&self) -> ProvenanceKindV1 {
        match self {
            Self::InjectGenome(_) => ProvenanceKindV1::ArtificialGenomeInjection,
            Self::ReplaceGenomeResetVm(_) => ProvenanceKindV1::ArtificialGenomeReplacement,
            Self::EditEnvironment(_) => ProvenanceKindV1::EnvironmentEdit,
        }
    }

    /// Canonical standalone intervention bytes (used for replay-journal input
    /// payloads and sidecar storage; contains no actor/approval metadata).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(96);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone intervention bytes; trailing bytes are
    /// rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn tag(&self) -> u16 {
        match self {
            Self::InjectGenome(_) => 1,
            Self::ReplaceGenomeResetVm(_) => 2,
            Self::EditEnvironment(_) => 3,
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::InjectGenome(params) => params.encode_into(enc),
            Self::ReplaceGenomeResetVm(params) => params.encode_into(enc),
            Self::EditEnvironment(params) => params.encode_into(enc),
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        match tag {
            1 => Ok(Self::InjectGenome(InjectGenomeProposalV1::decode_from(
                dec,
            )?)),
            2 => Ok(Self::ReplaceGenomeResetVm(
                ReplaceGenomeResetVmProposalV1::decode_from(dec)?,
            )),
            3 => Ok(Self::EditEnvironment(
                EditEnvironmentProposalV1::decode_from(dec)?,
            )),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "InterventionKindV1",
                value: other as u64,
            }),
        }
    }
}

/// Client request payload for `ProposeIntervention` (`0x3001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposeInterventionV1 {
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
}

impl ProposeInterventionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.intervention.validate()
    }

    /// Compute the canonical proposal content hash (proposal IDs are excluded;
    /// preconditions, idempotency key and intervention are bound).
    pub fn compute_content_hash(&self) -> Result<Digest, ProtocolError> {
        compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )
    }

    /// Finalize a validated draft with a host-assigned proposal ID.
    pub fn into_proposal(
        self,
        proposal_id: ProposalId,
    ) -> Result<InterventionProposalV1, ProtocolError> {
        self.validate()?;
        let content_hash = self.compute_content_hash()?;
        Ok(InterventionProposalV1 {
            proposal_id,
            content_hash,
            preconditions: self.preconditions,
            idempotency_key: self.idempotency_key,
            intervention: self.intervention,
        })
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.preconditions.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.intervention.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let preconditions = PreconditionsV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let intervention = InterventionKindV1::decode_from(dec)?;
        let value = Self {
            preconditions,
            idempotency_key,
            intervention,
        };
        value.validate()?;
        Ok(value)
    }
}

/// BLAKE3 content hash of a canonical proposal:
/// `BLAKE3("VGV2PROP1" || canonical(preconditions || idempotency_key ||
/// intervention))`. `proposal_id` is a host-assigned handle and is not part of
/// the hash.
pub fn compute_proposal_content_hash(
    preconditions: &PreconditionsV1,
    idempotency_key: &IdempotencyKey,
    intervention: &InterventionKindV1,
) -> Result<Digest, ProtocolError> {
    intervention.validate()?;
    let mut enc = Encoder::with_capacity(160);
    preconditions.encode_into(&mut enc);
    idempotency_key.encode_into(&mut enc)?;
    intervention.encode_into(&mut enc)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(SIM_V2_PROPOSAL_CONTENT_HASH_DOMAIN);
    hasher.update(enc.as_bytes());
    Ok(Digest::from_bytes(*hasher.finalize().as_bytes()))
}

/// Canonical reviewed proposal returned by the host on `ProposeIntervention`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionProposalV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    pub intervention: InterventionKindV1,
}

impl InterventionProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.intervention.validate()?;
        let computed = compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )?;
        if computed != self.content_hash {
            return Err(ProtocolError::DigestMismatch {
                expected: self.content_hash,
                actual: computed,
            });
        }
        Ok(())
    }

    pub fn compute_content_hash(&self) -> Result<Digest, ProtocolError> {
        compute_proposal_content_hash(
            &self.preconditions,
            &self.idempotency_key,
            &self.intervention,
        )
    }

    /// Canonical standalone proposal bytes (sidecar storage / trusted UI
    /// review; proposal id and content hash are included).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(160);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone proposal bytes; trailing bytes are
    /// rejected and the content hash is recomputed/verified.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.preconditions.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.intervention.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let preconditions = PreconditionsV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let intervention = InterventionKindV1::decode_from(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            preconditions,
            idempotency_key,
            intervention,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `ProposeIntervention`: validated proposal receipt. Trusted local
/// UI approval is required before execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalReceiptV1 {
    pub proposal: InterventionProposalV1,
}

impl ProposalReceiptV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.proposal.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            proposal: InterventionProposalV1::decode_from(dec)?,
        })
    }
}

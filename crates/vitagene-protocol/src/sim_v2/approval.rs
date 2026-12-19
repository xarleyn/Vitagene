use super::*;

// ---------------------------------------------------------------------------
// Approval and execution
// ---------------------------------------------------------------------------

/// Request payload for `ApproveProposal` (`0x3002`). Only a trusted local UI
/// session is allowed by the host to issue it; the wire cannot prove this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproveProposalV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approver: ActorId,
    pub requested_expires_at_tick: Option<u64>,
}

impl ApproveProposalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.approver.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approver.encode_into(enc)?;
        write_option_u64(enc, self.requested_expires_at_tick);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approver = ActorId::decode_from(dec)?;
        let requested_expires_at_tick = read_option_u64(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            approver,
            requested_expires_at_tick,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Host-issued trusted-UI approval. It is always single-use and expiring,
/// bound to `(proposal_id, content_hash)` and cannot be minted by an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalV1 {
    pub approval_id: ApprovalId,
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approver: ActorId,
    pub issued_at_tick: u64,
    pub expires_at_tick: u64,
    pub single_use: bool,
}

impl ApprovalV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.approver.validate()?;
        if !self.single_use {
            return Err(ProtocolError::InvalidPayload(
                "approval must be single-use".to_owned(),
            ));
        }
        if self.expires_at_tick <= self.issued_at_tick {
            return Err(ProtocolError::InvalidPayload(
                "approval expires_at_tick must be greater than issued_at_tick".to_owned(),
            ));
        }
        Ok(())
    }

    /// Whether the approval is no longer valid at `tick`.
    pub const fn is_expired_at(&self, tick: u64) -> bool {
        tick >= self.expires_at_tick
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.approval_id.as_bytes());
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approver.encode_into(enc)?;
        enc.write_u64(self.issued_at_tick);
        enc.write_u64(self.expires_at_tick);
        enc.write_bool(self.single_use);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approver = ActorId::decode_from(dec)?;
        let issued_at_tick = dec.read_u64()?;
        let expires_at_tick = dec.read_u64()?;
        let single_use = dec.read_bool()?;
        let value = Self {
            approval_id,
            proposal_id,
            content_hash,
            approver,
            issued_at_tick,
            expires_at_tick,
            single_use,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Minimal approval binding carried by an execution request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalReferenceV1 {
    pub approval_id: ApprovalId,
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
}

impl ApprovalReferenceV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_raw(self.approval_id.as_bytes());
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        Ok(Self {
            approval_id,
            proposal_id,
            content_hash,
        })
    }
}

/// Request payload for `ExecuteIntervention` (`0x3003`). The host verifies the
/// approval binding, durable idempotency key, preconditions and that a
/// checkpoint-before is durably `Committed` before applying at a committed tick
/// boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionExecuteV1 {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub approval: ApprovalReferenceV1,
    pub idempotency_key: IdempotencyKey,
    pub expected: PreconditionsV1,
}

impl InterventionExecuteV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.approval.proposal_id != self.proposal_id {
            return Err(ProtocolError::InvalidPayload(
                "approval proposal_id does not match execute proposal_id".to_owned(),
            ));
        }
        if self.approval.content_hash != self.content_hash {
            return Err(ProtocolError::InvalidPayload(
                "approval content_hash does not match execute content_hash".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_digest(&self.content_hash);
        self.approval.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        self.expected.encode_into(enc);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let content_hash = dec.read_digest()?;
        let approval = ApprovalReferenceV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let expected = PreconditionsV1::decode_from(dec)?;
        let value = Self {
            proposal_id,
            content_hash,
            approval,
            idempotency_key,
            expected,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed outcome of an applied intervention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionOutcomeV1 {
    InjectedGenome {
        cell_id: u64,
        genome: GenomeRefV1,
    },
    ReplacedGenomeResetVm {
        cell_id: u64,
        previous_genome: GenomeRefV1,
        new_genome: GenomeRefV1,
    },
    EditedEnvironment {
        operation_count: u32,
        audit_label: String,
    },
}

impl InterventionOutcomeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::InjectedGenome { genome, .. } => validate_genome_ref(genome, "genome"),
            Self::ReplacedGenomeResetVm {
                previous_genome,
                new_genome,
                ..
            } => {
                validate_genome_ref(previous_genome, "previous_genome")?;
                validate_genome_ref(new_genome, "new_genome")
            }
            Self::EditedEnvironment {
                operation_count,
                audit_label,
            } => {
                if *operation_count == 0 {
                    return Err(ProtocolError::InvalidPayload(
                        "edited_environment operation_count must be non-zero".to_owned(),
                    ));
                }
                validate_bounded_text(
                    audit_label,
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )
            }
        }
    }

    fn tag(&self) -> u16 {
        match self {
            Self::InjectedGenome { .. } => 1,
            Self::ReplacedGenomeResetVm { .. } => 2,
            Self::EditedEnvironment { .. } => 3,
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.tag());
        match self {
            Self::InjectedGenome { cell_id, genome } => {
                enc.write_u64(*cell_id);
                genome.encode_into(enc);
            }
            Self::ReplacedGenomeResetVm {
                cell_id,
                previous_genome,
                new_genome,
            } => {
                enc.write_u64(*cell_id);
                previous_genome.encode_into(enc);
                new_genome.encode_into(enc);
            }
            Self::EditedEnvironment {
                operation_count,
                audit_label,
            } => {
                enc.write_u32(*operation_count);
                enc.write_str_u32(
                    audit_label,
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u16()?;
        let value = match tag {
            1 => Self::InjectedGenome {
                cell_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            2 => Self::ReplacedGenomeResetVm {
                cell_id: dec.read_u64()?,
                previous_genome: GenomeRefV1::decode_from(dec)?,
                new_genome: GenomeRefV1::decode_from(dec)?,
            },
            3 => Self::EditedEnvironment {
                operation_count: dec.read_u32()?,
                audit_label: dec.read_string_u32(
                    SIM_V2_MAX_AUDIT_LABEL_BYTES,
                    "edited_environment.audit_label",
                )?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "InterventionOutcomeV1",
                    value: other as u64,
                });
            }
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `ExecuteIntervention`: applied outcome, durable checkpoints and
/// explicit external delta. `counts_as_natural_mutation` is always `false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionAppliedV1 {
    pub proposal_id: ProposalId,
    pub approval_id: ApprovalId,
    pub idempotency_key: IdempotencyKey,
    pub provenance_kind: ProvenanceKindV1,
    pub selection_origin: SelectionOriginV1,
    pub external_delta: ExternalConservationDeltaV1,
    pub outcome: InterventionOutcomeV1,
    pub checkpoint_before: CheckpointId,
    pub checkpoint_after: CheckpointId,
    pub counts_as_natural_mutation: bool,
}

impl InterventionAppliedV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.counts_as_natural_mutation {
            return Err(ProtocolError::InvalidPayload(
                "external interventions must not count as natural mutation".to_owned(),
            ));
        }
        if self.provenance_kind != self.outcome_provenance_kind() {
            return Err(ProtocolError::InvalidPayload(
                "provenance_kind does not match intervention outcome".to_owned(),
            ));
        }
        validate_origin_for_provenance(self.provenance_kind, self.selection_origin, "outcome")?;
        validate_delta_for_provenance(self.provenance_kind, self.external_delta, "outcome")?;
        self.outcome.validate()
    }

    /// Canonical standalone applied-result bytes (used as the durable
    /// idempotency cached result payload).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone applied-result bytes; trailing bytes are
    /// rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn outcome_provenance_kind(&self) -> ProvenanceKindV1 {
        match self.outcome {
            InterventionOutcomeV1::InjectedGenome { .. } => {
                ProvenanceKindV1::ArtificialGenomeInjection
            }
            InterventionOutcomeV1::ReplacedGenomeResetVm { .. } => {
                ProvenanceKindV1::ArtificialGenomeReplacement
            }
            InterventionOutcomeV1::EditedEnvironment { .. } => ProvenanceKindV1::EnvironmentEdit,
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.proposal_id.as_bytes());
        enc.write_raw(self.approval_id.as_bytes());
        self.idempotency_key.encode_into(enc)?;
        enc.write_u16(self.provenance_kind.as_u16());
        enc.write_u16(self.selection_origin.as_u16());
        self.external_delta.encode_into(enc);
        self.outcome.encode_into(enc)?;
        enc.write_digest(self.checkpoint_before.as_digest());
        enc.write_digest(self.checkpoint_after.as_digest());
        enc.write_bool(self.counts_as_natural_mutation);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let approval_id = ApprovalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("approval_id must be 16 bytes".to_owned())
        })?);
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let provenance_kind = ProvenanceKindV1::from_u16(dec.read_u16()?)?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let outcome = InterventionOutcomeV1::decode_from(dec)?;
        let checkpoint_before = read_checkpoint_id(dec)?;
        let checkpoint_after = read_checkpoint_id(dec)?;
        let counts_as_natural_mutation = dec.read_bool()?;
        let value = Self {
            proposal_id,
            approval_id,
            idempotency_key,
            provenance_kind,
            selection_origin,
            external_delta,
            outcome,
            checkpoint_before,
            checkpoint_after,
            counts_as_natural_mutation,
        };
        value.validate()?;
        Ok(value)
    }
}

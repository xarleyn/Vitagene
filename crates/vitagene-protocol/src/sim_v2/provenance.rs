use super::*;

// ---------------------------------------------------------------------------
// Sidecar provenance record
// ---------------------------------------------------------------------------

/// Sidecar provenance/audit record for an applied artificial intervention.
///
/// This is **not** part of `WorldSnapshot`, `ManifestV1`, `state_hash`, the
/// replay journal payload or `.vgo`/`.vgs` v1 object kinds. It stores only
/// bounded identifiers/metadata; prompts, secrets and free-form model content
/// are never fields of this record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceRecordV1 {
    pub schema_version: u16,
    pub provenance_kind: ProvenanceKindV1,
    pub actor_id: ActorId,
    pub actor_kind: ActorKindV1,
    pub client_identity: ClientIdentityV1,
    pub skill: Option<SkillRefV1>,
    pub session_id: u128,
    pub proposal_id: ProposalId,
    pub approval: ApprovalReferenceV1,
    pub idempotency_key: IdempotencyKey,
    pub content_hash: Digest,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub applied_at_tick: u64,
    pub revision: u64,
    pub selection_origin: SelectionOriginV1,
    pub external_delta: ExternalConservationDeltaV1,
    pub counts_as_natural_mutation: bool,
}

impl ProvenanceRecordV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema_version != SIM_V2_PROVENANCE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2.provenance",
                version: self.schema_version,
            });
        }
        if self.counts_as_natural_mutation {
            return Err(ProtocolError::InvalidPayload(
                "provenance for artificial interventions must not count as natural mutation"
                    .to_owned(),
            ));
        }
        if self.client_identity.actor() != &self.actor_id {
            return Err(ProtocolError::InvalidPayload(
                "provenance actor_id must match client_identity actor".to_owned(),
            ));
        }
        if self.approval.content_hash != self.content_hash {
            return Err(ProtocolError::InvalidPayload(
                "provenance approval content_hash must match content_hash".to_owned(),
            ));
        }
        if let Some(skill) = &self.skill {
            skill.validate()?;
        }
        validate_origin_for_provenance(self.provenance_kind, self.selection_origin, "provenance")?;
        validate_delta_for_provenance(self.provenance_kind, self.external_delta, "provenance")?;
        self.actor_id.validate()?;
        self.idempotency_key.validate()
    }

    /// Canonical sidecar bytes of this provenance record.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical sidecar bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.schema_version);
        enc.write_u16(self.provenance_kind.as_u16());
        self.actor_id.encode_into(enc)?;
        enc.write_u16(self.actor_kind.as_u16());
        self.client_identity.encode_into(enc)?;
        match &self.skill {
            Some(skill) => {
                enc.write_option_tag(true);
                skill.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        enc.write_u128(self.session_id);
        enc.write_raw(self.proposal_id.as_bytes());
        self.approval.encode_into(enc);
        self.idempotency_key.encode_into(enc)?;
        enc.write_digest(&self.content_hash);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.applied_at_tick);
        enc.write_u64(self.revision);
        enc.write_u16(self.selection_origin.as_u16());
        self.external_delta.encode_into(enc);
        enc.write_bool(self.counts_as_natural_mutation);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let schema_version = dec.read_u16()?;
        let provenance_kind = ProvenanceKindV1::from_u16(dec.read_u16()?)?;
        let actor_id = ActorId::decode_from(dec)?;
        let actor_kind = ActorKindV1::from_u16(dec.read_u16()?)?;
        let client_identity = ClientIdentityV1::decode_from(dec)?;
        let skill = if dec.read_option_tag()? {
            Some(SkillRefV1::decode_from(dec)?)
        } else {
            None
        };
        let session_id = dec.read_u128()?;
        let proposal_id = ProposalId(dec.read_bytes(16)?.try_into().map_err(|_| {
            ProtocolError::InvalidPayload("proposal_id must be 16 bytes".to_owned())
        })?);
        let approval = ApprovalReferenceV1::decode_from(dec)?;
        let idempotency_key = IdempotencyKey::decode_from(dec)?;
        let content_hash = dec.read_digest()?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let applied_at_tick = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let selection_origin = SelectionOriginV1::from_u16(dec.read_u16()?)?;
        let external_delta = ExternalConservationDeltaV1::decode_from(dec)?;
        let counts_as_natural_mutation = dec.read_bool()?;
        let value = Self {
            schema_version,
            provenance_kind,
            actor_id,
            actor_kind,
            client_identity,
            skill,
            session_id,
            proposal_id,
            approval,
            idempotency_key,
            content_hash,
            world_id,
            branch_id,
            world_epoch,
            applied_at_tick,
            revision,
            selection_origin,
            external_delta,
            counts_as_natural_mutation,
        };
        value.validate()?;
        Ok(value)
    }
}

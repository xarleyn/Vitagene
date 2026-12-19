//! Simulation Gateway v2 intervention/provenance runtime for [`SimHost`]:
//! two-phase propose/approve/execute, trusted local UI approval, durable
//! idempotency, sidecar policy/quota enforcement, checkpoint-before/after
//! (`CheckpointReason::UserIntervention`) and read-only sidecar inspection.
//!
//! All sidecar/audit metadata stays outside `state_hash`, `ManifestV1`,
//! `ObjectKind`, `.vgo`/`.vgs` and checkpoint payloads. The simulation replay
//! journal receives only the applied canonical intervention input.

use std::sync::mpsc::{self, SyncSender};

use vitagene_persistence::{
    ApprovalState, CheckpointStatus, IdempotencyInput, IdempotencyRecord, PersistenceError,
    PolicyGrant, PolicyGrantQuery, PolicyGrantState, ProposalState, ProvenanceFilter,
    ProvenanceRecordRow, QuotaAccount, SidecarContext, StoredApproval, StoredPolicyGrant,
    StoredProposal,
};
use vitagene_protocol::sim::{SIM_MAX_DETAIL_BYTES, SimErrorCode, SimErrorV1, SimState, SimStatus};
use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalReferenceV1, ApprovalV1, ClientIdentityV1,
    IdempotencyKey as ProtocolIdempotencyKey, InterventionAppliedV1, InterventionKindV1,
    InterventionOutcomeV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposalReceiptV1,
    ProvenanceRecordV1, SIM_V2_PROVENANCE_SCHEMA_VERSION, SimV2ErrorCode, SimV2ErrorV1,
    SimV2ExtensionCode, SimV2Reply, SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2Request,
    SimV2RequestPayloadV1,
};
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, WorldId, WorldSnapshotV2,
};

use crate::host::{
    HOST_ENGINE_BUILD_ID, HostCore, HostMessage, SimHost, persistence_error_to_sim, protocol_error,
    truncate_utf8,
};
use crate::intervention::{AppliedInterventionOutcome, InterventionError, genome_ref_for_id};
use crate::sim::Simulation;

/// Capability string required to submit `ProposeIntervention`.
pub const CAP_INTERVENTION_PROPOSE: &str = "intervention.propose";
/// Capability string required to execute any intervention.
pub const CAP_INTERVENTION_EXECUTE: &str = "intervention.execute";
/// Kind-specific execute capabilities (accepted in addition to the general
/// `intervention.execute` capability).
pub const CAP_INTERVENTION_EXECUTE_INJECT_GENOME: &str = "intervention.execute.inject_genome";
pub const CAP_INTERVENTION_EXECUTE_REPLACE_GENOME: &str = "intervention.execute.replace_genome";
pub const CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT: &str = "intervention.execute.edit_environment";
/// Umbrella capability accepted for any intervention operation.
pub const CAP_INTERVENTION: &str = "intervention";
/// Wildcard capabilities accepted by the policy check.
pub const CAP_INTERVENTION_WILDCARD: &str = "intervention.*";
pub const CAP_ALL: &str = "*";
/// Quota account scope prefix for actor-scoped sidecar quota checks.
pub const QUOTA_SCOPE_ACTOR_PREFIX: &str = "actor:";
/// Sidecar quota unit charged for v2 requests.
pub const QUOTA_UNIT_REQUEST_COUNT: &str = "request_count";

const DEFAULT_PROPOSAL_TTL_TICKS: u64 = 100_000;
const DEFAULT_APPROVAL_TTL_TICKS: u64 = 10_000;
const SIDECAR_PHASE_PROPOSE: &str = "propose";
const SIDECAR_PHASE_APPROVE: &str = "approve";
const SIDECAR_PHASE_EXECUTE: &str = "execute";
const SIDECAR_PHASE_POLICY: &str = "policy";

/// Host-issued capability proving that a request originates from the trusted
/// local UI path. Fields are private and the value cannot be constructed over
/// the wire; only [`SimHost::trusted_ui_context`] can mint one for this host.
#[derive(Debug, Clone)]
pub struct TrustedUiContext {
    world_id: WorldId,
    token: u64,
    _private: (),
}

impl TrustedUiContext {
    fn matches(&self, world_id: WorldId, token: u64) -> bool {
        self.world_id == world_id && self.token == token
    }
}

/// Internal synchronous admin/sidecar requests handled on the host worker.
pub(crate) enum HostAdminCall {
    QueryProvenance(
        ProvenanceFilter,
        SyncSender<Result<Vec<ProvenanceRecordRow>, SimErrorV1>>,
    ),
    GetProvenance(i64, SyncSender<Result<ProvenanceRecordRow, SimErrorV1>>),
    GetProposal(ProposalId, SyncSender<Result<StoredProposal, SimErrorV1>>),
    GetProposalPayload(
        ProposalId,
        SyncSender<Result<InterventionProposalV1, SimErrorV1>>,
    ),
    ListProposals(
        WorldId,
        BranchId,
        SyncSender<Result<Vec<StoredProposal>, SimErrorV1>>,
    ),
    RevokeProposal(ProposalId, SyncSender<Result<(), SimErrorV1>>),
    GetApproval(ApprovalId, SyncSender<Result<StoredApproval, SimErrorV1>>),
    RevokeApproval(ApprovalId, SyncSender<Result<(), SimErrorV1>>),
    GrantPolicy(
        PolicyGrant,
        SyncSender<Result<StoredPolicyGrant, SimErrorV1>>,
    ),
    GrantActorCapability {
        actor: ActorId,
        capability: String,
        expires_at_tick: u64,
        max_uses: Option<u64>,
        reply: SyncSender<Result<StoredPolicyGrant, SimErrorV1>>,
    },
    RevokePolicyGrant(String, SyncSender<Result<(), SimErrorV1>>),
    ListPolicyGrants(
        PolicyGrantQuery,
        SyncSender<Result<Vec<StoredPolicyGrant>, SimErrorV1>>,
    ),
    SetQuotaLimits {
        scope: String,
        unit: String,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
        reply: SyncSender<Result<QuotaAccount, SimErrorV1>>,
    },
    GetQuotaAccount {
        scope: String,
        unit: String,
        reply: SyncSender<Result<QuotaAccount, SimErrorV1>>,
    },
    GetIdempotency {
        world_id: WorldId,
        branch_id: BranchId,
        key: ProtocolIdempotencyKey,
        reply: SyncSender<Result<Option<IdempotencyRecord>, SimErrorV1>>,
    },
}

fn v2_err(code: SimV2ErrorCode, retryable: bool, detail: impl Into<String>) -> SimV2ErrorV1 {
    let detail = truncate_utf8(&detail.into(), SIM_MAX_DETAIL_BYTES);
    SimV2ErrorV1 {
        code,
        retryable,
        detail,
    }
}

fn v2_core(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> SimV2ErrorV1 {
    v2_err(SimV2ErrorCode::Core(code), retryable, detail)
}

fn v2_ext(code: SimV2ExtensionCode, retryable: bool, detail: impl Into<String>) -> SimV2ErrorV1 {
    v2_err(SimV2ErrorCode::Extension(code), retryable, detail)
}

fn admin_err(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> SimErrorV1 {
    protocol_error(code, retryable, detail)
}

fn map_persistence_to_v2(error: &PersistenceError) -> SimV2ErrorV1 {
    let detail = error.to_string();
    match error {
        PersistenceError::Protocol(_) => v2_core(SimErrorCode::InvalidPayload, false, detail),
        PersistenceError::CheckpointNotFound { .. } | PersistenceError::BranchNotFound { .. } => {
            v2_core(SimErrorCode::CheckpointUnavailable, false, detail)
        }
        PersistenceError::CheckpointPruned { .. } => {
            v2_core(SimErrorCode::CheckpointUnavailable, false, detail)
        }
        PersistenceError::SidecarNotFound { kind, .. } => match *kind {
            "proposal" | "proposal_payload" | "provenance" => {
                v2_core(SimErrorCode::NotFound, false, detail)
            }
            "approval" => v2_ext(SimV2ExtensionCode::ApprovalInvalid, false, detail),
            "policy_grant" => v2_core(SimErrorCode::InvalidState, false, detail),
            _ => v2_core(SimErrorCode::NotFound, false, detail),
        },
        PersistenceError::SidecarConflict { kind, reason, .. } => match *kind {
            "approval" => {
                if reason.contains("already consumed") {
                    v2_ext(SimV2ExtensionCode::ApprovalAlreadyUsed, false, detail)
                } else {
                    v2_ext(SimV2ExtensionCode::ApprovalInvalid, false, detail)
                }
            }
            "proposal" => {
                if reason.contains("already consumed") {
                    v2_ext(SimV2ExtensionCode::ApprovalAlreadyUsed, false, detail)
                } else {
                    v2_core(SimErrorCode::InvalidPayload, false, detail)
                }
            }
            "idempotency" => v2_ext(SimV2ExtensionCode::IdempotencyConflict, false, detail),
            "policy_grant" => {
                if reason.contains("use limit exhausted") {
                    v2_core(SimErrorCode::QuotaExceeded, false, detail)
                } else {
                    v2_core(SimErrorCode::InvalidState, false, detail)
                }
            }
            "quota" => v2_core(SimErrorCode::QuotaExceeded, false, detail),
            _ => v2_core(SimErrorCode::InvalidState, false, detail),
        },
        PersistenceError::SidecarExpired { kind, .. } => match *kind {
            "approval" => v2_ext(SimV2ExtensionCode::ApprovalExpired, false, detail),
            "proposal" => v2_ext(SimV2ExtensionCode::ProposalExpired, false, detail),
            "policy_grant" => v2_core(SimErrorCode::InvalidState, false, detail),
            _ => v2_core(SimErrorCode::InvalidState, false, detail),
        },
        PersistenceError::SidecarRevoked { kind, .. } => match *kind {
            "approval" => v2_ext(SimV2ExtensionCode::ApprovalInvalid, false, detail),
            _ => v2_core(SimErrorCode::InvalidState, false, detail),
        },
        PersistenceError::IdempotencyConflict { .. } => {
            v2_ext(SimV2ExtensionCode::IdempotencyConflict, false, detail)
        }
        PersistenceError::SidecarQuotaExceeded { .. } | PersistenceError::QuotaExceeded { .. } => {
            v2_core(SimErrorCode::QuotaExceeded, false, detail)
        }
        PersistenceError::SizeLimitExceeded { .. } => v2_core(SimErrorCode::NoSpace, false, detail),
        PersistenceError::SidecarSensitiveMaterial { .. } => {
            v2_core(SimErrorCode::InvalidPayload, false, detail)
        }
        PersistenceError::InvalidRequest(_) => {
            v2_core(SimErrorCode::InvalidArgument, false, detail)
        }
        PersistenceError::ValueOutOfRange(_) => {
            v2_core(SimErrorCode::InvalidPayload, false, detail)
        }
        PersistenceError::InvalidCatalogData(_) => v2_core(SimErrorCode::Internal, false, detail),
        _ => v2_core(SimErrorCode::PersistenceFailure, false, detail),
    }
}

fn map_intervention_to_v2(error: &InterventionError) -> SimV2ErrorV1 {
    match error {
        InterventionError::GenomeIsaIncompatible { expected, actual } => v2_ext(
            SimV2ExtensionCode::GenomeIsaIncompatible,
            false,
            format!("genome ISA version {actual} is incompatible with engine ISA {expected}"),
        ),
        InterventionError::InvalidGenome(detail) => {
            v2_core(SimErrorCode::InvalidGenome, false, detail.clone())
        }
        InterventionError::GenomeStore(detail) => {
            v2_core(SimErrorCode::InvalidGenome, false, detail.clone())
        }
        InterventionError::CellNotFound { cell_id } => v2_core(
            SimErrorCode::NotFound,
            false,
            format!("cell {cell_id} not found"),
        ),
        InterventionError::CellNotAlive { cell_id } => v2_core(
            SimErrorCode::InvalidState,
            false,
            format!("cell {cell_id} is not alive"),
        ),
        InterventionError::TargetBusyWithPendingLifecycle { cell_id } => v2_ext(
            SimV2ExtensionCode::TargetBusyWithPendingLifecycle,
            true,
            format!("cell {cell_id} has a pending lifecycle/intent state"),
        ),
        InterventionError::CurrentGenomeMismatch { cell_id } => v2_core(
            SimErrorCode::StaleSnapshot,
            true,
            format!("cell {cell_id} current genome does not match expected_current_genome"),
        ),
        InterventionError::MaxCellsReached => v2_core(
            SimErrorCode::NoSpace,
            false,
            "intervention would exceed the configured max_cells capacity",
        ),
        InterventionError::InitialEnergyTooLow {
            required_raw,
            available_raw,
        } => v2_core(
            SimErrorCode::InsufficientResources,
            false,
            format!(
                "initial_energy_raw {available_raw} cannot cover chemical potential {required_raw} of injected matter"
            ),
        ),
        InterventionError::ValueOutOfRange(field) => v2_core(
            SimErrorCode::InvalidArgument,
            false,
            format!("{field} out of range"),
        ),
        InterventionError::EnvironmentUnsupported(detail) => v2_ext(
            SimV2ExtensionCode::EnvironmentOperationUnsupported,
            false,
            detail.clone(),
        ),
        InterventionError::InvalidEnvironment(detail) => {
            v2_core(SimErrorCode::InvalidPayload, false, detail.clone())
        }
        InterventionError::AuditNotBalanced {
            matter_residual_raw,
            energy_residual_raw,
        } => v2_core(
            SimErrorCode::Internal,
            false,
            format!(
                "intervention conservation audit not closed (matter residual {matter_residual_raw}, energy residual {energy_residual_raw})"
            ),
        ),
        InterventionError::Replay(detail) => {
            v2_core(SimErrorCode::PersistenceFailure, false, detail.clone())
        }
        InterventionError::Overflow(field) => v2_core(
            SimErrorCode::InvalidArgument,
            false,
            format!("overflow in {field}"),
        ),
    }
}

fn map_protocol_to_v2(error: &vitagene_protocol::ProtocolError) -> SimV2ErrorV1 {
    match error {
        vitagene_protocol::ProtocolError::UnsupportedProtocolVersion { .. }
        | vitagene_protocol::ProtocolError::UnsupportedMessageSchemaVersion { .. } => {
            v2_core(SimErrorCode::UnsupportedVersion, false, error.to_string())
        }
        _ => v2_core(SimErrorCode::InvalidPayload, false, error.to_string()),
    }
}

fn derive_proposal_id(
    world_id: WorldId,
    branch_id: BranchId,
    session_id: u128,
    request_id: u128,
    actor: &ActorId,
    content_hash: Digest,
    existing: &std::collections::BTreeSet<ProposalId>,
) -> ProposalId {
    let mut nonce = 0u64;
    loop {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"VGV2PROPOSALID1");
        hasher.update(world_id.as_bytes());
        hasher.update(branch_id.as_bytes());
        hasher.update(&session_id.to_le_bytes());
        hasher.update(&request_id.to_le_bytes());
        hasher.update(actor.as_str().as_bytes());
        hasher.update(content_hash.as_bytes());
        hasher.update(&nonce.to_le_bytes());
        let bytes = hasher.finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&bytes.as_bytes()[..16]);
        let candidate = ProposalId::from_bytes(id);
        if !existing.contains(&candidate) {
            return candidate;
        }
        nonce = nonce.saturating_add(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn derive_approval_id(
    world_id: WorldId,
    branch_id: BranchId,
    session_id: u128,
    request_id: u128,
    proposal_id: ProposalId,
    content_hash: Digest,
    approver: &ActorId,
    issued_at_tick: u64,
    expires_at_tick: u64,
) -> ApprovalId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"VGV2APPROVALID1");
    hasher.update(world_id.as_bytes());
    hasher.update(branch_id.as_bytes());
    hasher.update(&session_id.to_le_bytes());
    hasher.update(&request_id.to_le_bytes());
    hasher.update(proposal_id.as_bytes());
    hasher.update(content_hash.as_bytes());
    hasher.update(approver.as_str().as_bytes());
    hasher.update(&issued_at_tick.to_le_bytes());
    hasher.update(&expires_at_tick.to_le_bytes());
    let bytes = hasher.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&bytes.as_bytes()[..16]);
    ApprovalId::from_bytes(id)
}

fn derive_grant_id(
    world_id: WorldId,
    branch_id: BranchId,
    actor: &ActorId,
    capability: &str,
    expires_at_tick: u64,
    max_uses: Option<u64>,
    seq: u64,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"VGV2GRANTID1");
    hasher.update(world_id.as_bytes());
    hasher.update(branch_id.as_bytes());
    hasher.update(actor.as_str().as_bytes());
    hasher.update(capability.as_bytes());
    hasher.update(&expires_at_tick.to_le_bytes());
    hasher.update(&max_uses.unwrap_or(u64::MAX).to_le_bytes());
    hasher.update(&seq.to_le_bytes());
    hasher.finalize().to_hex().chars().take(32).collect()
}

struct PolicyRef {
    grant_id: String,
    matched_capability: String,
}

impl HostCore {
    fn next_sidecar_context(&mut self, phase: &str) -> SidecarContext {
        let seq = self.sidecar_command_seq;
        self.sidecar_command_seq = self.sidecar_command_seq.saturating_add(1);
        SidecarContext::new(self.world_id, self.branch_id, self.tick_u64(), phase, seq)
            .expect("host sidecar context is valid")
    }

    fn base_v2_reply(&self, request: &SimV2Request, status: SimStatus) -> SimV2Reply {
        SimV2Reply {
            request_id: request.request_id,
            message_type: request.message_type(),
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            revision: self.revision,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimV2ReplyBodyV1::Empty,
        }
    }

    fn v2_error_reply(
        &self,
        request: &SimV2Request,
        status: SimStatus,
        error: SimV2ErrorV1,
    ) -> SimV2Reply {
        let mut reply = self.base_v2_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimV2ReplyBodyV1::Error(error);
        reply
    }

    fn v2_result_reply(
        &self,
        request: &SimV2Request,
        status: SimStatus,
        result: SimV2ReplyResultV1,
    ) -> SimV2Reply {
        let mut reply = self.base_v2_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimV2ReplyBodyV1::Result(result);
        reply
    }

    fn v2_cache_insert(&mut self, request: &SimV2Request, reply: &SimV2Reply) {
        let key = (request.session_id, request.request_id);
        if self.v2_cache.contains_key(&key) {
            return;
        }
        while self.v2_cache.len() >= crate::host::MAX_REQUEST_CACHE {
            if let Some(oldest) = self.v2_cache_order.pop_front() {
                self.v2_cache.remove(&oldest);
            } else {
                break;
            }
        }
        self.v2_cache_order.push_back(key);
        self.v2_cache.insert(key, (request.clone(), reply.clone()));
    }

    fn respond_v2_now(
        &mut self,
        request: &SimV2Request,
        reply_tx: SyncSender<SimV2Reply>,
        reply: SimV2Reply,
    ) {
        debug_assert!(reply.validate().is_ok(), "invalid SimV2Reply built by host");
        self.v2_cache_insert(request, &reply);
        let _ = reply_tx.try_send(reply);
    }

    fn check_preconditions(&self, pre: &PreconditionsV1) -> Result<(), SimV2ErrorV1> {
        if pre.world_id != self.world_id {
            return Err(v2_core(SimErrorCode::StaleEpoch, true, "unknown world_id"));
        }
        if pre.branch_id != self.branch_id || pre.world_epoch != self.world_epoch {
            return Err(v2_core(
                SimErrorCode::StaleEpoch,
                true,
                format!(
                    "stale branch/epoch (expected branch {}, epoch {})",
                    self.branch_id, self.world_epoch
                ),
            ));
        }
        if pre.expected_tick != self.tick_u64() {
            return Err(v2_core(
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "expected_tick {} does not match current tick {}",
                    pre.expected_tick,
                    self.tick_u64()
                ),
            ));
        }
        if pre.expected_revision != self.revision {
            return Err(v2_core(
                SimErrorCode::RevisionConflict,
                true,
                format!(
                    "expected_revision {} does not match current revision {}",
                    pre.expected_revision, self.revision
                ),
            ));
        }
        if let Some(expected_hash) = pre.expected_state_hash {
            let actual = Digest::from_bytes(self.sim.state_hash());
            if actual != expected_hash {
                return Err(v2_core(
                    SimErrorCode::StaleSnapshot,
                    true,
                    format!(
                        "expected_state_hash {expected_hash} does not match committed state hash {actual}"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn require_persistence(&self) -> Result<(), SimV2ErrorV1> {
        if self.persistence.is_none() {
            return Err(v2_core(
                SimErrorCode::CheckpointUnavailable,
                false,
                "v2 interventions require a host backed by a persistent repository",
            ));
        }
        Ok(())
    }

    fn require_policy(
        &self,
        actor: &ActorId,
        capabilities: &[&str],
        at_tick: u64,
    ) -> Result<PolicyRef, SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        let catalog = persistence.repo.catalog();
        for capability in capabilities {
            match catalog.find_policy_grant_at(
                self.world_id,
                self.branch_id,
                actor,
                capability,
                at_tick,
            ) {
                Ok(Some(grant)) => {
                    return Ok(PolicyRef {
                        grant_id: grant.grant.grant_id,
                        matched_capability: (*capability).to_owned(),
                    });
                }
                Ok(None) => {}
                Err(error) => return Err(map_persistence_to_v2(&error)),
            }
        }
        let grants = catalog
            .query_policy_grants(&PolicyGrantQuery {
                world_id: Some(self.world_id),
                branch_id: Some(self.branch_id),
                actor_id: Some(actor.clone()),
                capability: None,
                include_inactive: true,
            })
            .map_err(|error| map_persistence_to_v2(&error))?;
        let detail = if grants.is_empty() {
            format!(
                "policy denied: actor {} has no capability grant for requested operation",
                actor.as_str()
            )
        } else if grants
            .iter()
            .all(|grant| grant.state != PolicyGrantState::Active)
        {
            format!(
                "policy denied: actor {} capability grants are revoked/expired",
                actor.as_str()
            )
        } else if grants
            .iter()
            .all(|grant| grant.grant.expires_at_tick <= at_tick)
        {
            format!(
                "policy denied: actor {} capability grants are expired at tick {at_tick}",
                actor.as_str()
            )
        } else {
            format!(
                "policy denied: actor {} has no active usable grant for requested capability",
                actor.as_str()
            )
        };
        Err(v2_core(SimErrorCode::InvalidState, false, detail))
    }

    fn consume_policy(
        &self,
        actor: &ActorId,
        policy: &PolicyRef,
        at_tick: u64,
    ) -> Result<(), SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        persistence
            .repo
            .catalog()
            .consume_policy_grant_at(
                &policy.grant_id,
                self.world_id,
                self.branch_id,
                actor,
                &policy.matched_capability,
                at_tick,
            )
            .map(|_| ())
            .map_err(|error| map_persistence_to_v2(&error))
    }

    fn consume_request_quota(
        &self,
        actor: &ActorId,
        context: &SidecarContext,
        at_tick: u64,
    ) -> Result<(), SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        let scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{}", actor.as_str());
        let catalog = persistence.repo.catalog();
        let account = catalog
            .get_quota_account(&scope, QUOTA_UNIT_REQUEST_COUNT)
            .map_err(|error| map_persistence_to_v2(&error))?;
        if let Some(limit) = account.hard_limit {
            let committed = account
                .consumed
                .checked_add(account.reserved)
                .and_then(|value| value.checked_add(1))
                .unwrap_or(u64::MAX);
            if committed > limit {
                return Err(v2_core(
                    SimErrorCode::QuotaExceeded,
                    false,
                    format!(
                        "actor quota exhausted for {scope}/{QUOTA_UNIT_REQUEST_COUNT}: required {committed}, limit {limit} at tick {at_tick}"
                    ),
                ));
            }
        }
        catalog
            .consume_quota(&scope, QUOTA_UNIT_REQUEST_COUNT, 1, context, None)
            .map(|_| ())
            .map_err(|error| map_persistence_to_v2(&error))
    }

    fn commit_snapshot_checkpoint(
        &mut self,
        snapshot: &WorldSnapshotV2,
        expected_head: Option<CheckpointId>,
        capture_tick: u64,
        metrics: vitagene_protocol::GenerationMetricsV1,
        journal_cursor: vitagene_protocol::JournalCursorV1,
    ) -> Result<CheckpointId, PersistenceError> {
        let persistence = self
            .persistence
            .as_mut()
            .ok_or(PersistenceError::BranchNotFound {
                branch_id: self.branch_id,
            })?;
        let (branch_name, expected) = match expected_head {
            Some(head) => (None, Some(head)),
            None => match persistence.repo.branch_head(self.branch_id) {
                Ok(head) => (None, head),
                Err(PersistenceError::BranchNotFound { .. }) => {
                    (Some(format!("branch-{}", self.branch_id.to_hex())), None)
                }
                Err(error) => return Err(error),
            },
        };
        let mut request = vitagene_persistence::CommitRequest::manual(
            self.branch_id,
            expected,
            HOST_ENGINE_BUILD_ID,
        )
        .with_reasons(vec![CheckpointReason::UserIntervention])
        .with_pinned(true)
        .with_generation_metrics(metrics)
        .with_journal_cursor(journal_cursor);
        if let Some(name) = branch_name {
            request = request.with_branch_name(name);
        }
        let _ = capture_tick;
        persistence.repo.commit_snapshot_v2(snapshot, request)
    }

    fn verify_checkpoint_committed(&self, id: CheckpointId) -> Result<(), SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        let row = persistence
            .repo
            .catalog()
            .checkpoint_row(id)
            .map_err(|error| map_persistence_to_v2(&error))?
            .ok_or_else(|| {
                v2_ext(
                    SimV2ExtensionCode::CheckpointBeforeNotDurable,
                    false,
                    "checkpoint-before row is missing after commit",
                )
            })?;
        if row.status != CheckpointStatus::Committed {
            return Err(v2_ext(
                SimV2ExtensionCode::CheckpointBeforeNotDurable,
                false,
                "checkpoint-before is not durably Committed",
            ));
        }
        let manifest = persistence
            .repo
            .load_manifest(id)
            .map_err(|error| map_persistence_to_v2(&error))?;
        if !manifest
            .reasons
            .contains(&CheckpointReason::UserIntervention)
        {
            return Err(v2_ext(
                SimV2ExtensionCode::CheckpointBeforeNotDurable,
                false,
                "checkpoint-before manifest lacks CheckpointReason::UserIntervention",
            ));
        }
        Ok(())
    }

    pub(crate) fn handle_request_v2(
        &mut self,
        request: SimV2Request,
        trusted_ui: Option<TrustedUiContext>,
        reply_tx: SyncSender<SimV2Reply>,
    ) {
        if let Err(error) = request.validate() {
            let reply =
                self.v2_error_reply(&request, SimStatus::Rejected, map_protocol_to_v2(&error));
            self.respond_v2_now(&request, reply_tx, reply);
            return;
        }

        let key = (request.session_id, request.request_id);
        if let Some((cached_request, cached_reply)) = self.v2_cache.get(&key) {
            if cached_request == &request {
                let _ = reply_tx.try_send(cached_reply.clone());
            } else {
                let reply = self.v2_error_reply(
                    &request,
                    SimStatus::Rejected,
                    v2_core(
                        SimErrorCode::RequestIdConflict,
                        false,
                        "request_id was already used with a different v2 payload or envelope",
                    ),
                );
                let _ = reply_tx.try_send(reply);
            }
            return;
        }

        if request.world_id != self.world_id {
            let reply = self.v2_error_reply(
                &request,
                SimStatus::Rejected,
                v2_core(SimErrorCode::NotFound, false, "unknown world_id"),
            );
            self.respond_v2_now(&request, reply_tx, reply);
            return;
        }
        if request.branch_id != self.branch_id || request.world_epoch != self.world_epoch {
            let reply = self.v2_error_reply(
                &request,
                SimStatus::Rejected,
                v2_core(
                    SimErrorCode::StaleEpoch,
                    true,
                    format!(
                        "stale branch/epoch (expected branch {}, epoch {})",
                        self.branch_id, self.world_epoch
                    ),
                ),
            );
            self.respond_v2_now(&request, reply_tx, reply);
            return;
        }
        let trusted_valid = trusted_ui
            .as_ref()
            .is_some_and(|ctx| ctx.matches(self.world_id, self.trusted_ui_token));
        let reply = match &request.payload {
            SimV2RequestPayloadV1::Propose(payload) => self.handle_propose_v2(&request, payload),
            SimV2RequestPayloadV1::Approve(payload) => {
                self.handle_approve_v2(&request, payload, trusted_valid)
            }
            SimV2RequestPayloadV1::Execute(payload) => {
                self.handle_execute_v2(&request, payload, trusted_valid)
            }
        };
        self.respond_v2_now(&request, reply_tx, reply);
    }

    fn handle_propose_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::ProposeInterventionV1,
    ) -> SimV2Reply {
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let actor = request.claimed_actor.clone();
        let tick = self.tick_u64();
        let content_hash = match payload.compute_content_hash() {
            Ok(hash) => hash,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_protocol_to_v2(&error),
                );
            }
        };
        let existing_proposals = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .list_proposals(self.world_id, self.branch_id)
        {
            Ok(list) => list,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        if let Some(stored) = existing_proposals
            .iter()
            .find(|stored| stored.idempotency_key == payload.idempotency_key)
        {
            if stored.content_hash != content_hash {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::IdempotencyConflict,
                        false,
                        "proposal idempotency_key was already used with a different payload",
                    ),
                );
            }
            let proposal = match self
                .persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .get_proposal_payload(stored.proposal_id)
            {
                Ok(proposal) => proposal,
                Err(error) => {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        map_persistence_to_v2(&error),
                    );
                }
            };
            let mut reply = self.v2_result_reply(
                request,
                SimStatus::Applied,
                SimV2ReplyResultV1::ProposalReceipt(Box::new(ProposalReceiptV1 { proposal })),
            );
            reply.applied_at_tick = Some(tick);
            reply.effective_from_tick = Some(tick);
            return reply;
        }

        let policy = match self.require_policy(
            &actor,
            &[
                CAP_INTERVENTION_PROPOSE,
                CAP_INTERVENTION,
                CAP_INTERVENTION_WILDCARD,
                CAP_ALL,
            ],
            tick,
        ) {
            Ok(policy) => policy,
            Err(error) => return self.v2_error_reply(request, SimStatus::Rejected, error),
        };
        if let Err(error) = self.check_preconditions(&payload.preconditions) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.sim.validate_intervention(&payload.intervention) {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                map_intervention_to_v2(&error),
            );
        }

        let existing_ids: std::collections::BTreeSet<ProposalId> = existing_proposals
            .iter()
            .map(|stored| stored.proposal_id)
            .collect();
        let proposal_id = derive_proposal_id(
            self.world_id,
            self.branch_id,
            request.session_id,
            request.request_id,
            &actor,
            content_hash,
            &existing_ids,
        );
        let proposal = match payload.clone().into_proposal(proposal_id) {
            Ok(proposal) => proposal,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_protocol_to_v2(&error),
                );
            }
        };
        let expires_at_tick = tick
            .saturating_add(DEFAULT_PROPOSAL_TTL_TICKS)
            .min(i64::MAX as u64);
        if expires_at_tick <= tick {
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::InvalidState,
                    false,
                    "cannot assign proposal expiry at maximum tick",
                ),
            );
        }
        let context = self.next_sidecar_context(SIDECAR_PHASE_PROPOSE);
        if let Err(error) = self.consume_request_quota(&actor, &context, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.consume_policy(&actor, &policy, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .store_proposal(&context, &proposal, expires_at_tick)
        {
            return self.v2_error_reply(request, SimStatus::Failed, map_persistence_to_v2(&error));
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::ProposalReceipt(Box::new(ProposalReceiptV1 { proposal })),
        );
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    fn handle_approve_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::ApproveProposalV1,
        trusted_valid: bool,
    ) -> SimV2Reply {
        if !trusted_valid {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "ApproveProposal requires a trusted local UI context",
                ),
            );
        }
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let tick = self.tick_u64();
        let stored = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_proposal(payload.proposal_id)
        {
            Ok(stored) => stored,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        match stored.state {
            ProposalState::Open => {}
            ProposalState::Revoked => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_core(SimErrorCode::InvalidState, false, "proposal was revoked"),
                );
            }
            ProposalState::Consumed => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ApprovalAlreadyUsed,
                        false,
                        "proposal was already consumed",
                    ),
                );
            }
            ProposalState::Expired => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ProposalExpired,
                        false,
                        "proposal has expired",
                    ),
                );
            }
        }
        if tick >= stored.expires_at_tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    format!(
                        "proposal expired at tick {} (current tick {tick})",
                        stored.expires_at_tick
                    ),
                ),
            );
        }
        if stored.preconditions.world_id != self.world_id
            || stored.preconditions.branch_id != self.branch_id
            || stored.preconditions.world_epoch != self.world_epoch
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(
                    SimErrorCode::StaleEpoch,
                    true,
                    "proposal belongs to a different world/branch/epoch",
                ),
            );
        }
        if stored.content_hash != payload.content_hash {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "approval content_hash does not match proposal",
                ),
            );
        }
        let requested = payload.requested_expires_at_tick;
        if let Some(value) = requested
            && value <= tick
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(
                    SimErrorCode::InvalidPayload,
                    false,
                    "requested_expires_at_tick must be greater than the current tick",
                ),
            );
        }
        let expires_at_tick = requested
            .unwrap_or_else(|| tick.saturating_add(DEFAULT_APPROVAL_TTL_TICKS))
            .min(stored.expires_at_tick);
        if expires_at_tick <= tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    "proposal expiry leaves no valid approval window",
                ),
            );
        }
        let approval_id = derive_approval_id(
            self.world_id,
            self.branch_id,
            request.session_id,
            request.request_id,
            payload.proposal_id,
            payload.content_hash,
            &payload.approver,
            tick,
            expires_at_tick,
        );
        let approval = ApprovalV1 {
            approval_id,
            proposal_id: payload.proposal_id,
            content_hash: payload.content_hash,
            approver: payload.approver.clone(),
            issued_at_tick: tick,
            expires_at_tick,
            single_use: true,
        };
        if let Err(error) = approval.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        let context = self.next_sidecar_context(SIDECAR_PHASE_APPROVE);
        if let Err(error) = self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .issue_approval(&context, &approval, true)
        {
            return self.v2_error_reply(request, SimStatus::Failed, map_persistence_to_v2(&error));
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::Approval(Box::new(approval)),
        );
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    fn execute_capabilities(kind: &InterventionKindV1) -> Vec<&'static str> {
        let specific = match kind {
            InterventionKindV1::InjectGenome(_) => CAP_INTERVENTION_EXECUTE_INJECT_GENOME,
            InterventionKindV1::ReplaceGenomeResetVm(_) => CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
            InterventionKindV1::EditEnvironment(_) => CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
        };
        vec![
            specific,
            CAP_INTERVENTION_EXECUTE,
            CAP_INTERVENTION,
            CAP_INTERVENTION_WILDCARD,
            CAP_ALL,
        ]
    }

    fn precheck_approval(
        &self,
        payload: &vitagene_protocol::sim_v2::InterventionExecuteV1,
        tick: u64,
    ) -> Result<(), SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        let stored = persistence
            .repo
            .catalog()
            .get_approval(payload.approval.approval_id)
            .map_err(|error| map_persistence_to_v2(&error))?;
        if stored.context.world_id != self.world_id || stored.context.branch_id != self.branch_id {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval belongs to a different world/branch",
            ));
        }
        match stored.state {
            ApprovalState::Active => {}
            ApprovalState::Consumed => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalAlreadyUsed,
                    false,
                    "approval is single-use and was already consumed",
                ));
            }
            ApprovalState::Revoked => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "approval was revoked",
                ));
            }
            ApprovalState::Expired => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalExpired,
                    false,
                    "approval has expired",
                ));
            }
        }
        let approval = &stored.approval;
        if approval.approval_id != payload.approval.approval_id
            || approval.proposal_id != payload.proposal_id
            || approval.content_hash != payload.content_hash
            || approval.proposal_id != payload.approval.proposal_id
            || approval.content_hash != payload.approval.content_hash
        {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval binding does not match proposal_id/content_hash",
            ));
        }
        if !approval.single_use {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval is not single-use",
            ));
        }
        if tick < approval.issued_at_tick {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                format!(
                    "approval issued_at_tick {} is after current tick {tick}",
                    approval.issued_at_tick
                ),
            ));
        }
        if tick >= approval.expires_at_tick {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalExpired,
                false,
                format!(
                    "approval expired at tick {} (current tick {tick})",
                    approval.expires_at_tick
                ),
            ));
        }
        Ok(())
    }

    fn rollback_branch_to_pre(
        &mut self,
        pre_snapshot: &WorldSnapshotV2,
        expected_head: Option<CheckpointId>,
        capture_tick: u64,
    ) {
        let metrics = self.generation_metrics_v1();
        let cursor = self.journal_cursor_v1();
        let _ = self.commit_snapshot_checkpoint(
            pre_snapshot,
            expected_head,
            capture_tick,
            metrics,
            cursor,
        );
    }

    fn handle_execute_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::InterventionExecuteV1,
        trusted_valid: bool,
    ) -> SimV2Reply {
        if self.state != SimState::Paused {
            let (code, retryable, detail) = match self.state {
                SimState::Running | SimState::Stepping | SimState::Restoring => (
                    SimErrorCode::Busy,
                    true,
                    "v2 interventions apply only at a committed boundary; pause the host first",
                ),
                SimState::Error => (
                    SimErrorCode::InvalidState,
                    false,
                    "v2 interventions cannot apply in error state",
                ),
                SimState::Paused => unreachable!(),
            };
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(code, retryable, detail),
            );
        }
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let tick = self.tick_u64();
        // Durable idempotency replay happens before preconditions/approval/
        // policy spend: same key+content returns the original result.
        match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_idempotency(self.world_id, self.branch_id, &payload.idempotency_key)
        {
            Ok(Some(record)) => {
                let same_binding = record.content_hash == payload.content_hash
                    && record.proposal_id == Some(payload.proposal_id)
                    && record.approval_id == Some(payload.approval.approval_id);
                if !same_binding {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        v2_ext(
                            SimV2ExtensionCode::IdempotencyConflict,
                            false,
                            "idempotency_key was already used with a different intervention content/binding",
                        ),
                    );
                }
                match InterventionAppliedV1::decode(&record.result_payload) {
                    Ok(applied) => {
                        let mut reply = self.v2_result_reply(
                            request,
                            SimStatus::Applied,
                            SimV2ReplyResultV1::InterventionApplied(Box::new(applied)),
                        );
                        reply.accepted_at_tick = Some(record.context.tick);
                        reply.applied_at_tick = Some(record.context.tick);
                        reply.effective_from_tick = Some(record.context.tick);
                        return reply;
                    }
                    Err(error) => {
                        return self.v2_error_reply(
                            request,
                            SimStatus::Failed,
                            v2_core(
                                SimErrorCode::PersistenceFailure,
                                false,
                                format!("cached idempotency result is invalid: {error}"),
                            ),
                        );
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        }
        if let Err(error) = self.check_preconditions(&payload.expected) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let stored_proposal = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_proposal(payload.proposal_id)
        {
            Ok(stored) => stored,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        match stored_proposal.state {
            ProposalState::Open => {}
            ProposalState::Revoked => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_core(SimErrorCode::InvalidState, false, "proposal was revoked"),
                );
            }
            ProposalState::Consumed => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ApprovalAlreadyUsed,
                        false,
                        "proposal was already consumed by another execution",
                    ),
                );
            }
            ProposalState::Expired => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ProposalExpired,
                        false,
                        "proposal has expired",
                    ),
                );
            }
        }
        if tick >= stored_proposal.expires_at_tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    format!(
                        "proposal expired at tick {} (current tick {tick})",
                        stored_proposal.expires_at_tick
                    ),
                ),
            );
        }
        let proposal = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_proposal_payload(payload.proposal_id)
        {
            Ok(proposal) => proposal,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        if proposal.proposal_id != payload.proposal_id
            || proposal.content_hash != payload.content_hash
            || stored_proposal.content_hash != payload.content_hash
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "proposal_id/content_hash does not match stored proposal",
                ),
            );
        }
        let actor = request.claimed_actor.clone();
        let capabilities = Self::execute_capabilities(&proposal.intervention);
        let policy = match self.require_policy(&actor, &capabilities, tick) {
            Ok(policy) => policy,
            Err(error) => return self.v2_error_reply(request, SimStatus::Rejected, error),
        };
        if let Err(error) = self.precheck_approval(payload, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.sim.validate_intervention(&proposal.intervention) {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                map_intervention_to_v2(&error),
            );
        }

        // Also reject hard actor quota before any durable checkpoint/approval
        // consumption.
        {
            let scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{}", actor.as_str());
            let persistence = self.persistence.as_ref().expect("checked");
            match persistence
                .repo
                .catalog()
                .get_quota_account(&scope, QUOTA_UNIT_REQUEST_COUNT)
            {
                Ok(account) => {
                    if let Some(limit) = account.hard_limit {
                        let needed = account
                            .consumed
                            .checked_add(account.reserved)
                            .and_then(|value| value.checked_add(1))
                            .unwrap_or(u64::MAX);
                        if needed > limit {
                            return self.v2_error_reply(
                                request,
                                SimStatus::Rejected,
                                v2_core(
                                    SimErrorCode::QuotaExceeded,
                                    false,
                                    format!(
                                        "actor quota exhausted for {scope}/{QUOTA_UNIT_REQUEST_COUNT}: required {needed}, limit {limit}"
                                    ),
                                ),
                            );
                        }
                    }
                }
                Err(error) => {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        map_persistence_to_v2(&error),
                    );
                }
            }
        }

        let pre_snapshot = match self.sim.to_snapshot_v2(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("failed to capture checkpoint-before snapshot: {error}"),
                    ),
                );
            }
        };
        let metrics = self.generation_metrics_v1();
        let cursor = self.journal_cursor_v1();
        let pre_head = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .branch_head(self.branch_id)
        {
            Ok(head) => head,
            Err(PersistenceError::BranchNotFound { .. }) => None,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_persistence_to_v2(&error),
                );
            }
        };
        let checkpoint_before = match self.commit_snapshot_checkpoint(
            &pre_snapshot,
            pre_head,
            tick,
            metrics.clone(),
            cursor,
        ) {
            Ok(id) => id,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_persistence_to_v2(&error),
                );
            }
        };
        if let Err(error) = self.verify_checkpoint_committed(checkpoint_before) {
            return self.v2_error_reply(request, SimStatus::Failed, error);
        }

        let mut staged = match Simulation::from_snapshot_v2(&pre_snapshot) {
            Ok(sim) => sim,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::Internal,
                        false,
                        format!("failed to stage simulation for intervention: {error}"),
                    ),
                );
            }
        };
        let applied_sim = match staged.apply_intervention(&proposal.intervention) {
            Ok(applied) => applied,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_intervention_to_v2(&error),
                );
            }
        };
        if !staged.audit().balanced {
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    "intervention conservation audit did not close",
                ),
            );
        }
        let outcome = match &applied_sim.outcome {
            AppliedInterventionOutcome::InjectedGenome { cell_id, genome_id } => {
                let Some(genome) = genome_ref_for_id(&staged, *genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "injected genome missing"),
                    );
                };
                InterventionOutcomeV1::InjectedGenome {
                    cell_id: *cell_id,
                    genome,
                }
            }
            AppliedInterventionOutcome::ReplacedGenomeResetVm {
                cell_id,
                previous_genome_id,
                new_genome_id,
            } => {
                let Some(previous_genome) = genome_ref_for_id(&staged, *previous_genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "previous genome missing"),
                    );
                };
                let Some(new_genome) = genome_ref_for_id(&staged, *new_genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "new genome missing"),
                    );
                };
                InterventionOutcomeV1::ReplacedGenomeResetVm {
                    cell_id: *cell_id,
                    previous_genome,
                    new_genome,
                }
            }
            AppliedInterventionOutcome::EditedEnvironment {
                operation_count,
                audit_label,
            } => InterventionOutcomeV1::EditedEnvironment {
                operation_count: *operation_count,
                audit_label: audit_label.clone(),
            },
        };
        let post_snapshot = match staged.to_snapshot_v2(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("failed to capture checkpoint-after snapshot: {error}"),
                    ),
                );
            }
        };
        let post_metrics = {
            let mut depths: Vec<u32> = staged.cells().iter().map(|cell| cell.birth_depth).collect();
            depths.sort_unstable();
            let population = depths.len() as u64;
            let median_birth_depth_q16_16 = if depths.is_empty() {
                None
            } else if depths.len() % 2 == 1 {
                Some(i64::from(depths[depths.len() / 2]) * 65_536)
            } else {
                let left = i64::from(depths[depths.len() / 2 - 1]);
                let right = i64::from(depths[depths.len() / 2]);
                Some((left + right) * 32_768)
            };
            let p95_birth_depth = if depths.is_empty() {
                0
            } else {
                let rank = (depths.len() * 95).div_ceil(100).max(1);
                depths[rank.saturating_sub(1).min(depths.len() - 1)]
            };
            let max_birth_depth = depths.last().copied().unwrap_or(0);
            vitagene_protocol::GenerationMetricsV1 {
                population,
                median_birth_depth_q16_16,
                p95_birth_depth,
                max_birth_depth,
                median_depth_high_water_q16_16: median_birth_depth_q16_16,
                max_depth_high_water: max_birth_depth,
            }
        };
        let post_cursor = {
            let metadata = staged.replay_log().metadata();
            vitagene_protocol::JournalCursorV1 {
                segment_index: metadata.sealed_segment_count,
                record_offset: metadata.active_record_count,
                sequence: metadata.last_seq.unwrap_or(0),
            }
        };
        let checkpoint_after = match self.commit_snapshot_checkpoint(
            &post_snapshot,
            Some(checkpoint_before),
            tick,
            post_metrics,
            post_cursor,
        ) {
            Ok(id) => id,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_persistence_to_v2(&error),
                );
            }
        };
        let new_revision = self.revision.saturating_add(1);
        let provenance_kind = proposal.intervention.provenance_kind();
        let selection_origin = proposal.intervention.selection_origin();
        let applied = InterventionAppliedV1 {
            proposal_id: payload.proposal_id,
            approval_id: payload.approval.approval_id,
            idempotency_key: payload.idempotency_key.clone(),
            provenance_kind,
            selection_origin,
            external_delta: applied_sim.external_delta,
            outcome,
            checkpoint_before,
            checkpoint_after,
            counts_as_natural_mutation: false,
        };
        if let Err(error) = applied.validate() {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    format!("builder produced invalid InterventionAppliedV1: {error}"),
                ),
            );
        }
        let result_payload = match applied.encode() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::Internal,
                        false,
                        format!("failed to encode applied result: {error}"),
                    ),
                );
            }
        };
        let client_identity = if trusted_valid {
            ClientIdentityV1::Verified {
                actor: actor.clone(),
                verifier: ActorId::new("local-ui").expect("static verifier id"),
            }
        } else {
            ClientIdentityV1::Claimed(actor.clone())
        };
        let actor_kind = if trusted_valid {
            ActorKindV1::Human
        } else if request.skill.is_some() {
            ActorKindV1::AiAgent
        } else {
            ActorKindV1::Cli
        };
        let provenance = ProvenanceRecordV1 {
            schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
            provenance_kind,
            actor_id: actor.clone(),
            actor_kind,
            client_identity,
            skill: request.skill.clone(),
            session_id: request.session_id,
            proposal_id: payload.proposal_id,
            approval: ApprovalReferenceV1 {
                approval_id: payload.approval.approval_id,
                proposal_id: payload.proposal_id,
                content_hash: payload.content_hash,
            },
            idempotency_key: payload.idempotency_key.clone(),
            content_hash: payload.content_hash,
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            applied_at_tick: tick,
            revision: new_revision,
            selection_origin,
            external_delta: applied_sim.external_delta,
            counts_as_natural_mutation: false,
        };
        if let Err(error) = provenance.validate() {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    format!("invalid provenance record: {error}"),
                ),
            );
        }

        let execute_context = self.next_sidecar_context(SIDECAR_PHASE_EXECUTE);
        let finalize: Result<(), SimV2ErrorV1> = (|| {
            self.consume_policy(&actor, &policy, tick)?;
            self.consume_request_quota(&actor, &execute_context, tick)?;
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .consume_approval(
                    &execute_context,
                    payload.approval.approval_id,
                    payload.proposal_id,
                    payload.content_hash,
                )
                .map_err(|error| map_persistence_to_v2(&error))?;
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .put_provenance(&execute_context, &provenance)
                .map_err(|error| map_persistence_to_v2(&error))?;
            let input = IdempotencyInput {
                context: execute_context.clone(),
                key: payload.idempotency_key.clone(),
                request_id: None,
                command_id: None,
                content_hash: payload.content_hash,
                proposal_id: Some(payload.proposal_id),
                approval_id: Some(payload.approval.approval_id),
                result_payload,
            };
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .record_idempotency_for_actor(&input, &actor)
                .map(|_| ())
                .map_err(|error| map_persistence_to_v2(&error))
        })();
        if let Err(error) = finalize {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(request, SimStatus::Failed, error);
        }

        self.sim = staged;
        self.revision = new_revision;
        if self.subscription.is_some() {
            self.publish_frame(self.state);
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::InterventionApplied(Box::new(applied)),
        );
        reply.accepted_at_tick = Some(tick);
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    pub(crate) fn handle_admin(&mut self, call: HostAdminCall) {
        match call {
            HostAdminCall::QueryProvenance(filter, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .query_provenance(&filter)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProvenance(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_provenance(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProposal(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_proposal(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProposalPayload(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_proposal_payload(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::ListProposals(world, branch, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .list_proposals(world, branch)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokeProposal(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_proposal(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetApproval(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_approval(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokeApproval(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_approval(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GrantPolicy(grant, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .grant_policy(&grant)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GrantActorCapability {
                actor,
                capability,
                expires_at_tick,
                max_uses,
                reply,
            } => {
                let tick = self.tick_u64();
                let seq = self.sidecar_command_seq;
                self.sidecar_command_seq = self.sidecar_command_seq.saturating_add(1);
                let result = match self.persistence.as_ref() {
                    None => Err(admin_err(
                        SimErrorCode::CheckpointUnavailable,
                        false,
                        "no repository",
                    )),
                    Some(persistence) => match SidecarContext::new(
                        self.world_id,
                        self.branch_id,
                        tick,
                        SIDECAR_PHASE_POLICY,
                        seq,
                    ) {
                        Err(error) => Err(admin_err(
                            SimErrorCode::InvalidArgument,
                            false,
                            error.to_string(),
                        )),
                        Ok(context) => {
                            let grant = PolicyGrant {
                                grant_id: derive_grant_id(
                                    self.world_id,
                                    self.branch_id,
                                    &actor,
                                    &capability,
                                    expires_at_tick,
                                    max_uses,
                                    seq,
                                ),
                                actor_id: actor,
                                capability,
                                context,
                                expires_at_tick,
                                max_uses,
                            };
                            persistence
                                .repo
                                .catalog()
                                .grant_policy(&grant)
                                .map_err(|error| {
                                    persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                                })
                        }
                    },
                };
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokePolicyGrant(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_policy_grant(&id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::ListPolicyGrants(query, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .query_policy_grants(&query)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::SetQuotaLimits {
                scope,
                unit,
                soft_limit,
                hard_limit,
                reply,
            } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .set_quota_limits(&scope, &unit, soft_limit, hard_limit)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetQuotaAccount { scope, unit, reply } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_quota_account(&scope, &unit)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetIdempotency {
                world_id,
                branch_id,
                key,
                reply,
            } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_idempotency(world_id, branch_id, &key)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
        }
    }
}

fn send_admin<T>(
    host: &SimHost,
    make_call: impl FnOnce(SyncSender<Result<T, SimErrorV1>>) -> HostAdminCall,
) -> Result<T, SimErrorV1> {
    let Some(tx) = host.tx.as_ref() else {
        return Err(admin_err(
            SimErrorCode::Internal,
            false,
            "scheduler host is shut down",
        ));
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(HostMessage::Admin {
        call: make_call(reply_tx),
    })
    .map_err(|_| {
        admin_err(
            SimErrorCode::Internal,
            false,
            "scheduler host worker is not running",
        )
    })?;
    reply_rx.recv().map_err(|_| {
        admin_err(
            SimErrorCode::Internal,
            false,
            "scheduler host worker stopped",
        )
    })?
}

impl SimHost {
    /// Mints a trusted local UI context bound to this host instance. This must
    /// only be used by the local trusted UI/approval panel; untrusted wire
    /// clients use [`SimHost::request_v2`] which cannot issue approvals.
    pub fn trusted_ui_context(&self) -> TrustedUiContext {
        TrustedUiContext {
            world_id: self.world_id(),
            token: self.trusted_ui_token,
            _private: (),
        }
    }

    /// Sends a v2 intervention request as an untrusted client (approval
    /// issuance is rejected; policy/approval/idempotency still enforced).
    pub fn request_v2(&self, request: SimV2Request) -> Result<SimV2Reply, SimErrorV1> {
        self.request_v2_inner(request, None)
    }

    /// Sends a v2 request through the explicit trusted local UI path. Only
    /// `ApproveProposal` uses the trusted context; other requests carry it as
    /// verified-local-UI provenance metadata.
    pub fn request_v2_trusted_ui(
        &self,
        context: &TrustedUiContext,
        request: SimV2Request,
    ) -> Result<SimV2Reply, SimErrorV1> {
        if !context.matches(self.world_id(), self.trusted_ui_token) {
            return Err(admin_err(
                SimErrorCode::InvalidArgument,
                false,
                "trusted UI context was not issued by this host",
            ));
        }
        self.request_v2_inner(request, Some(context.clone()))
    }

    fn request_v2_inner(
        &self,
        request: SimV2Request,
        trusted_ui: Option<TrustedUiContext>,
    ) -> Result<SimV2Reply, SimErrorV1> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(admin_err(
                SimErrorCode::Internal,
                false,
                "scheduler host is shut down",
            ));
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(HostMessage::RequestV2 {
            request: Box::new(request),
            trusted_ui,
            reply: reply_tx,
        })
        .map_err(|_| {
            admin_err(
                SimErrorCode::Internal,
                false,
                "scheduler host worker is not running",
            )
        })?;
        reply_rx.recv().map_err(|_| {
            admin_err(
                SimErrorCode::Internal,
                false,
                "scheduler host worker stopped before replying",
            )
        })
    }

    /// Read-only provenance sidecar query (not part of `state_hash`).
    pub fn query_provenance(
        &self,
        filter: ProvenanceFilter,
    ) -> Result<Vec<ProvenanceRecordRow>, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::QueryProvenance(filter, reply))
    }

    /// Read-only single provenance row lookup by audit id.
    pub fn get_provenance(&self, id: i64) -> Result<ProvenanceRecordRow, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::GetProvenance(id, reply))
    }

    /// Read-only proposal metadata lookup for trusted UI review.
    pub fn get_proposal(&self, id: ProposalId) -> Result<StoredProposal, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::GetProposal(id, reply))
    }

    /// Read-only canonical proposal payload lookup for trusted UI diff/review.
    pub fn get_proposal_payload(
        &self,
        id: ProposalId,
    ) -> Result<InterventionProposalV1, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::GetProposalPayload(id, reply))
    }

    /// List proposal metadata for a world/branch.
    pub fn list_proposals(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
    ) -> Result<Vec<StoredProposal>, SimErrorV1> {
        send_admin(self, |reply| {
            HostAdminCall::ListProposals(world_id, branch_id, reply)
        })
    }

    /// Revoke an open proposal (branch/world unchanged; no approval possible).
    pub fn revoke_proposal(&self, id: ProposalId) -> Result<(), SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::RevokeProposal(id, reply))
    }

    /// Read-only approval lookup for trusted UI/audit.
    pub fn get_approval(&self, id: ApprovalId) -> Result<StoredApproval, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::GetApproval(id, reply))
    }

    /// Revoke an active approval before execution.
    pub fn revoke_approval(&self, id: ApprovalId) -> Result<(), SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::RevokeApproval(id, reply))
    }

    /// Install an explicit capability grant (sidecar policy).
    pub fn grant_capability(&self, grant: PolicyGrant) -> Result<StoredPolicyGrant, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::GrantPolicy(grant, reply))
    }

    /// Convenience local-admin helper: grant `actor` a capability valid until
    /// `expires_at_tick`.
    pub fn grant_capability_for_actor(
        &self,
        actor: ActorId,
        capability: impl Into<String>,
        expires_at_tick: u64,
        max_uses: Option<u64>,
    ) -> Result<StoredPolicyGrant, SimErrorV1> {
        let capability = capability.into();
        send_admin(self, |reply| HostAdminCall::GrantActorCapability {
            actor,
            capability,
            expires_at_tick,
            max_uses,
            reply,
        })
    }

    /// Revoke a capability grant.
    pub fn revoke_capability(&self, grant_id: &str) -> Result<(), SimErrorV1> {
        send_admin(self, |reply| {
            HostAdminCall::RevokePolicyGrant(grant_id.to_owned(), reply)
        })
    }

    /// List capability grants (sidecar policy query).
    pub fn list_capabilities(
        &self,
        query: PolicyGrantQuery,
    ) -> Result<Vec<StoredPolicyGrant>, SimErrorV1> {
        send_admin(self, |reply| HostAdminCall::ListPolicyGrants(query, reply))
    }

    /// Set sidecar soft/hard quota limits for `(scope, unit)`.
    pub fn set_quota_limits(
        &self,
        scope: &str,
        unit: &str,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<QuotaAccount, SimErrorV1> {
        let scope = scope.to_owned();
        let unit = unit.to_owned();
        send_admin(self, |reply| HostAdminCall::SetQuotaLimits {
            scope,
            unit,
            soft_limit,
            hard_limit,
            reply,
        })
    }

    /// Read a sidecar quota account.
    pub fn get_quota_account(&self, scope: &str, unit: &str) -> Result<QuotaAccount, SimErrorV1> {
        let scope = scope.to_owned();
        let unit = unit.to_owned();
        send_admin(self, |reply| HostAdminCall::GetQuotaAccount {
            scope,
            unit,
            reply,
        })
    }

    /// Read-only durable idempotency record lookup.
    pub fn get_idempotency(
        &self,
        key: &ProtocolIdempotencyKey,
    ) -> Result<Option<IdempotencyRecord>, SimErrorV1> {
        let world_id = self.world_id();
        let branch_id = self.branch_id();
        let key = key.clone();
        send_admin(self, |reply| HostAdminCall::GetIdempotency {
            world_id,
            branch_id,
            key,
            reply,
        })
    }
}

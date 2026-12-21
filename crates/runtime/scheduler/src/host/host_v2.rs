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
    ApprovalState, IdempotencyRecord, PersistenceError, PolicyGrant, PolicyGrantQuery,
    PolicyGrantState, ProposalState, ProvenanceFilter, ProvenanceRecordRow, QuotaAccount,
    SidecarContext, StoredApproval, StoredPolicyGrant, StoredProposal,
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
use vitagene_protocol::{BranchId, Digest, WorldId};

use crate::host::{
    CancelToken, HOST_ENGINE_BUILD_ID, HostCore, HostMessage, SimHost, persistence_error_to_sim,
    protocol_error, truncate_utf8,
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
    #[cfg(feature = "virtual-cluster")]
    ExpandTerritory {
        side: u8,
        epoch: u64,
        reply: SyncSender<Result<vitagene_protocol::sim::ForkResultV1, SimErrorV1>>,
    },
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
    GetStateHash(SyncSender<Result<Digest, SimErrorV1>>),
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
        InterventionError::ReplayPayload(detail) => {
            v2_core(SimErrorCode::InvalidPayload, false, detail.clone())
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

mod admin;
mod execute;
mod proposals;
mod protocol;
impl HostCore {}

fn send_admin<T>(
    host: &SimHost,
    make_call: impl FnOnce(SyncSender<Result<T, SimErrorV1>>) -> HostAdminCall,
) -> Result<T, SimErrorV1> {
    if host.tx.is_none() {
        return Err(admin_err(
            SimErrorCode::Internal,
            false,
            "scheduler host is shut down",
        ));
    }
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    host.enqueue_message(HostMessage::Admin {
        call: make_call(reply_tx),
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
    /// An explicit local action. No network or MCP command can grow a world.
    #[cfg(feature = "virtual-cluster")]
    pub fn expand_territory(
        &self,
        context: &TrustedUiContext,
        side: u8,
        epoch: u64,
    ) -> Result<vitagene_protocol::sim::ForkResultV1, SimErrorV1> {
        if !context.matches(self.world_id(), self.trusted_ui_token) {
            return Err(admin_err(
                SimErrorCode::InvalidArgument,
                false,
                "Требуется подтверждение ведущего",
            ));
        }
        send_admin(self, |reply| HostAdminCall::ExpandTerritory {
            side,
            epoch,
            reply,
        })
    }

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
        self.request_v2_inner(request, None, CancelToken::new())
    }

    /// Sends a v2 intervention request with cooperative cancellation.
    pub fn request_v2_cancellable(
        &self,
        request: SimV2Request,
        cancel: CancelToken,
    ) -> Result<SimV2Reply, SimErrorV1> {
        self.request_v2_inner(request, None, cancel)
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
        self.request_v2_inner(request, Some(context.clone()), CancelToken::new())
    }

    fn request_v2_inner(
        &self,
        request: SimV2Request,
        trusted_ui: Option<TrustedUiContext>,
        cancel: CancelToken,
    ) -> Result<SimV2Reply, SimErrorV1> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.enqueue_message(HostMessage::RequestV2 {
            request: Box::new(request),
            trusted_ui,
            reply: reply_tx,
            cancel,
        })?;
        reply_rx.recv().map_err(|_| {
            admin_err(
                SimErrorCode::Internal,
                false,
                "scheduler host worker stopped before replying",
            )
        })
    }

    /// Returns the current authoritative simulation state hash without
    /// changing world state, revision or repository contents.
    pub fn state_hash(&self) -> Result<Digest, SimErrorV1> {
        send_admin(self, HostAdminCall::GetStateHash)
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

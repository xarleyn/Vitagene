//! AI Activity / Interventions panel state (VIT-65 desktop UI).
//!
//! Pure, headless-testable UI state for the protocol-v2 intervention workflow:
//! local actor policy/capability grants, draft preparation/review for
//! `InjectGenome`/`ReplaceGenomeResetVm`/`EditEnvironment`, propose → trusted
//! local UI approve → execute, revocation controls, proposal/approval lists
//! and read-only provenance/audit inspection.
//!
//! Nothing here mutates the simulation world directly: every host interaction
//! goes through `SimBridge` v2 transport seams and the host enforces default-deny
//! policy, trusted approval, single-use/expiry, idempotency and checkpoints.

use std::fmt;

use vitagene_persistence::{
    ApprovalState, IdempotencyRecord, PolicyGrantState, ProvenanceRecordRow, QuotaAccount,
    StoredApproval, StoredPolicyGrant, StoredProposal,
};
use vitagene_protocol::sim::SimState;
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ApprovalReferenceV1, ApprovalV1, ApproveProposalV1,
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey,
    InjectGenomeProposalV1, InterventionAppliedV1, InterventionExecuteV1, InterventionKindV1,
    InterventionOutcomeV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposalReceiptV1,
    ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1, SpawnPlacementV1,
    compute_proposal_content_hash,
};
use vitagene_protocol::{CheckpointId, Digest, GenomeV1};
use vitagene_scheduler::{
    CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE,
};

use crate::genome_lab::{
    ApplyWorldContext, LAB_INJECT_DEFAULT_ENERGY_RAW, LAB_INJECT_DEFAULT_MATTER_RAW,
    TRUSTED_UI_ACTOR,
};
use crate::sim_bridge::V2BridgeError;

/// Bind retries to the complete reviewed intent, including its world, epoch,
/// recipient and resources. The fixed namespace is only the input to key
/// derivation. The actual proposal is hashed again with the resulting key.
pub(crate) fn desktop_intervention_key(
    source: &str,
    preconditions: &PreconditionsV1,
    intervention: &InterventionKindV1,
) -> Result<IdempotencyKey, vitagene_protocol::ProtocolError> {
    let namespace = IdempotencyKey::new(format!("desktop/{source}/v1"))?;
    let intent = compute_proposal_content_hash(preconditions, &namespace, intervention)?;
    IdempotencyKey::new(format!("{}/{}", namespace.as_str(), intent.to_hex()))
}

mod flow;
mod model;
mod replies;
mod state;
#[allow(unused_imports)]
use flow::*;
#[allow(unused_imports)]
pub(crate) use model::CAPABILITY_CHOICES;
#[allow(unused_imports)]
pub(crate) use model::CapabilityChoice;
#[allow(unused_imports)]
pub(crate) use model::CapabilityUiStatus;
#[allow(unused_imports)]
pub(crate) use model::EnvironmentOpDraftKind;
#[allow(unused_imports)]
pub(crate) use model::GRANT_TTL_TICKS;
#[allow(unused_imports)]
pub(crate) use model::InterventionBlock;
#[allow(unused_imports)]
pub(crate) use model::InterventionDiff;
#[allow(unused_imports)]
pub(crate) use model::InterventionDraft;
#[allow(unused_imports)]
pub(crate) use model::InterventionField;
#[allow(unused_imports)]
pub(crate) use model::InterventionFocus;
#[allow(unused_imports)]
pub(crate) use model::InterventionKindChoice;
#[allow(unused_imports)]
pub(crate) use model::InterventionPreview;
#[allow(unused_imports)]
pub(crate) use model::LOCAL_ACTOR_ID;
#[allow(unused_imports)]
pub(crate) use model::QUOTA_UNIT;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
pub(crate) use replies::actor_quota_scope;
#[allow(unused_imports)]
use replies::*;
#[allow(unused_imports)]
pub(crate) use state::InterventionOp;
#[allow(unused_imports)]
pub(crate) use state::InterventionsState;
#[allow(unused_imports)]
use state::*;

#[cfg(test)]
#[path = "../tests/unit/interventions_inline_tests.rs"]
mod tests;

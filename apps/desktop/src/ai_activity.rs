//! AI Activity & provenance read-only panel state (VIT-73).
//!
//! Pure, headless-testable UI state for the trusted local AI Activity overlay:
//! - chronological read-only activity track built from immutable sidecar
//!   provenance rows plus known research job/artifact metadata;
//! - approval inbox with payload diff review, content-hash binding, expiry
//!   countdown/tick, single-use markers and trusted-local-UI approve/revoke;
//! - local policy controls backed by the sidecar policy store (list grants,
//!   per-grant revoke, confirmed "pause agent actions" = revoke all active
//!   intervention grants for an actor, resume via explicit re-grant);
//! - research metadata and quota ledger views.
//!
//! Nothing here mutates the simulation world directly and nothing fakes an
//! "online" state: UI status is honest local repository/policy availability.
//! Sidecar schema stores only bounded identifiers/hashes/context and has no
//! prompt/secret/transcript fields; UI/display helpers sanitize text and never
//! render raw opaque payloads or genome bytes.

use std::collections::{BTreeSet, HashMap};

use vitagene_persistence::{
    ApprovalState, PolicyGrantState, ProvenanceRecordRow, ResearchArtifact, ResearchJob,
    StoredApproval, StoredPolicyGrant, StoredProposal,
};
use vitagene_protocol::sim::SimState;
use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalV1, ApproveProposalV1, ClientIdentityV1,
    ExternalConservationDeltaV1, IdempotencyKey, InterventionKindV1, InterventionProposalV1,
    PreconditionsV1, ProposalId, ProvenanceKindV1, SelectionOriginV1,
    compute_proposal_content_hash,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldId};
use vitagene_scheduler::{
    CAP_ALL, CAP_INTERVENTION, CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_WILDCARD, QUOTA_SCOPE_ACTOR_PREFIX,
};

use crate::genome_lab::TRUSTED_UI_ACTOR;
use crate::i18n::sanitize_display;
use crate::interventions::{GRANT_TTL_TICKS, LOCAL_ACTOR_ID, QUOTA_UNIT};
use crate::sim_bridge::{
    AI_ACTIVITY_PROVENANCE_MAX_LIMIT, AiActivityApprovals, AiActivityProvenancePage,
    AiActivityProvenanceQuery, AiActivityQuotaAccount, AiActivityQuotaSnapshot,
    AiActivityResearchJob, AiActivityResearchMetadata, V2BridgeError,
};

mod actions;
mod model;
mod replies;
mod state;
mod views;
#[allow(unused_imports)]
use actions::*;
#[allow(unused_imports)]
pub(crate) use model::AI_ACTIVITY_PAGE_LIMIT;
#[allow(unused_imports)]
pub(crate) use model::ActivityKindFilter;
#[allow(unused_imports)]
pub(crate) use model::AiActivityBlock;
#[allow(unused_imports)]
pub(crate) use model::AiActivityEntry;
#[allow(unused_imports)]
pub(crate) use model::AiActivityEntryKind;
#[allow(unused_imports)]
pub(crate) use model::AiActivityFocus;
#[allow(unused_imports)]
pub(crate) use model::AiActivityPending;
#[allow(unused_imports)]
pub(crate) use model::AiActivityState;
#[allow(unused_imports)]
pub(crate) use model::AiActivityTab;
#[allow(unused_imports)]
pub(crate) use model::AiLoadState;
#[allow(unused_imports)]
pub(crate) use model::ApprovalDisplayStatus;
#[allow(unused_imports)]
pub(crate) use model::PauseBatch;
#[allow(unused_imports)]
pub(crate) use model::ProposalReview;
#[allow(unused_imports)]
pub(crate) use model::TickWindow;
#[allow(unused_imports)]
pub(crate) use model::review_proposal_payload;
#[allow(unused_imports)]
use model::*;
#[allow(unused_imports)]
use replies::*;
#[allow(unused_imports)]
use state::*;
#[allow(unused_imports)]
pub(crate) use views::actor_kind_label_key;
#[allow(unused_imports)]
pub(crate) use views::approval_expiry_countdown;
#[allow(unused_imports)]
pub(crate) use views::client_identity_label;
#[allow(unused_imports)]
pub(crate) use views::provenance_kind_label_key;
#[allow(unused_imports)]
pub(crate) use views::provenance_summary;
#[allow(unused_imports)]
pub(crate) use views::short_hex;
#[allow(unused_imports)]
use views::*;

//! GPUI rendering and desktop wiring for the AI Activity & provenance overlay
//! (VIT-73). Transport requests go through `SimBridge`; state transitions live
//! in [`crate::ai_activity`].

#[allow(unused_imports)]
use super::*;

use vitagene_protocol::sim::SimErrorCode;
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ProposalId, SimV2ReplyBodyV1, SimV2ReplyResultV1,
};
use vitagene_scheduler::{CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_PROPOSE};

use crate::ai_activity::{
    AiActivityBlock, AiActivityEntryKind, AiActivityFocus, AiActivityPending, AiActivityState,
    AiActivityTab, AiLoadState, ProposalReview, approval_expiry_countdown, provenance_summary,
    short_hex,
};
use crate::i18n::{sanitize_display, tr};
use crate::interventions::LOCAL_ACTOR_ID;
use crate::sim_bridge::{AiActivityResult, V2BridgeError, V2BridgeResult, V2Reply};

mod input_reply;
mod overlay;
mod render_agents;
mod render_core;
mod request_actions;
#[allow(unused_imports)]
use input_reply::*;
#[allow(unused_imports)]
use overlay::*;
#[allow(unused_imports)]
use render_agents::*;
#[allow(unused_imports)]
use render_core::*;
#[allow(unused_imports)]
use request_actions::*;

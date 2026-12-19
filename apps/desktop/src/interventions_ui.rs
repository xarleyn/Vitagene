//! GPUI rendering and desktop wiring for the AI Activity / Interventions panel
//! (VIT-65 desktop flow) plus the shared protocol-v2 reply dispatcher used by
//! Genome Lab safe apply (VIT-70).

#[allow(unused_imports)]
use super::*;

use std::time::Instant;

use vitagene_genome_lab::ApplyGate;
use vitagene_persistence::{PolicyGrantQuery, ProvenanceFilter, StoredPolicyGrant};
use vitagene_protocol::sim::{SimErrorCode, SimErrorV1};
use vitagene_protocol::sim_v2::{
    InterventionAppliedV1, InterventionKindV1, InterventionOutcomeV1, ProposalId,
    SelectionOriginV1, SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2RequestPayloadV1,
};
use vitagene_protocol::{Digest, GenomeV1};

use crate::i18n::sanitize_display;
use crate::interventions::{
    CAPABILITY_CHOICES, CapabilityUiStatus, GRANT_TTL_TICKS, InterventionBlock, InterventionField,
    InterventionFocus, InterventionKindChoice, InterventionOp,
};
use crate::sim_bridge::{V2BridgeError, V2BridgeResult, V2Reply};

mod actions;
mod overlay;
mod overlay_flow;
mod overlay_sections;
mod render_helpers;
#[allow(unused_imports)]
use actions::*;
#[allow(unused_imports)]
use overlay::*;
#[allow(unused_imports)]
use overlay_flow::*;
#[allow(unused_imports)]
use overlay_sections::*;
#[allow(unused_imports)]
use render_helpers::*;

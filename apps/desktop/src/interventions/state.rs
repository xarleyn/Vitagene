#[allow(unused_imports)]
use super::*;

/// Correlated protocol-v2 operation tracked while in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionOp {
    LoadCapabilities,
    LoadQuota,
    LoadProposals,
    LoadProvenance,
    GrantCapability { capability: String },
    RevokeCapability { grant_id: String },
    Propose,
    Approve,
    Execute,
    ReplayExecute,
    RevokeProposal(ProposalId),
    RevokeApproval(ApprovalId),
    GetProposal(ProposalId),
    GetProposalPayload(ProposalId),
    GetApproval(ApprovalId),
    GetProvenance(i64),
    GetIdempotency,
}

/// Complete pure UI state for the AI Activity / Interventions panel.
#[derive(Debug, Clone)]
pub struct InterventionsState {
    pub actor_id: ActorId,
    pub focus: InterventionFocus,
    pub active_field: Option<InterventionField>,
    pub context: Option<ApplyWorldContext>,
    pub host_state: SimState,
    pub draft: InterventionDraft,
    pub preview: Option<InterventionPreview>,
    pub proposal: Option<InterventionProposalV1>,
    pub proposal_meta: Option<StoredProposal>,
    pub approve_request: Option<ApproveProposalV1>,
    pub approval: Option<ApprovalV1>,
    pub approval_meta: Option<StoredApproval>,
    pub approval_consumed: bool,
    pub execute_request: Option<InterventionExecuteV1>,
    pub applied: Option<InterventionAppliedV1>,
    pub applied_replayed: bool,
    pub applied_history: Vec<InterventionAppliedV1>,
    pub error: Option<V2BridgeError>,
    pub block: Option<InterventionBlock>,
    pub status_note_key: Option<&'static str>,
    pub capabilities: Vec<StoredPolicyGrant>,
    pub capabilities_loaded: bool,
    pub capabilities_loading: bool,
    pub quota: Option<QuotaAccount>,
    pub proposals: Vec<StoredProposal>,
    pub proposals_loaded: bool,
    pub proposals_loading: bool,
    pub selected_proposal: Option<ProposalId>,
    pub selected_payload: Option<InterventionProposalV1>,
    pub provenance: Vec<ProvenanceRecordRow>,
    pub provenance_loaded: bool,
    pub provenance_loading: bool,
    pub selected_provenance: Option<i64>,
    pub known_approvals: Vec<StoredApproval>,
    pub idempotency_record: Option<IdempotencyRecord>,
    pub(super) pending: Vec<(u128, InterventionOp)>,
}

impl Default for InterventionsState {
    fn default() -> Self {
        Self::new()
    }
}

impl InterventionsState {
    pub fn new() -> Self {
        let actor_id = ActorId::new(LOCAL_ACTOR_ID).expect("static local actor id is valid");
        Self {
            actor_id,
            focus: InterventionFocus::Draft,
            active_field: Some(InterventionField::IdempotencyKey),
            context: None,
            host_state: SimState::Paused,
            draft: InterventionDraft::default(),
            preview: None,
            proposal: None,
            proposal_meta: None,
            approve_request: None,
            approval: None,
            approval_meta: None,
            approval_consumed: false,
            execute_request: None,
            applied: None,
            applied_replayed: false,
            applied_history: Vec::new(),
            error: None,
            block: None,
            status_note_key: None,
            capabilities: Vec::new(),
            capabilities_loaded: false,
            capabilities_loading: false,
            quota: None,
            proposals: Vec::new(),
            proposals_loaded: false,
            proposals_loading: false,
            selected_proposal: None,
            selected_payload: None,
            provenance: Vec::new(),
            provenance_loaded: false,
            provenance_loading: false,
            selected_provenance: None,
            known_approvals: Vec::new(),
            idempotency_record: None,
            pending: Vec::new(),
        }
    }

    // -- keyboard focus ---------------------------------------------------

    pub fn cycle_focus(&mut self, forward: bool) {
        self.focus = self.focus.cycle(forward);
        if self.focus == InterventionFocus::Draft && self.active_field.is_none() {
            self.active_field = InterventionField::for_kind(self.draft.kind)
                .first()
                .copied();
        }
    }

    pub fn set_focus(&mut self, focus: InterventionFocus) {
        self.focus = focus;
        if focus == InterventionFocus::Draft && self.active_field.is_none() {
            self.active_field = InterventionField::for_kind(self.draft.kind)
                .first()
                .copied();
        }
    }

    pub fn visible_fields(&self) -> &'static [InterventionField] {
        InterventionField::for_kind(self.draft.kind)
    }

    pub fn active_field_or_first(&self) -> Option<InterventionField> {
        let fields = self.visible_fields();
        self.active_field
            .filter(|field| fields.contains(field))
            .or_else(|| fields.first().copied())
    }

    pub fn cycle_field(&mut self, delta: i32) {
        let fields = self.visible_fields();
        if fields.is_empty() {
            self.active_field = None;
            return;
        }
        let current = self
            .active_field
            .and_then(|field| fields.iter().position(|item| *item == field))
            .unwrap_or(0) as i32;
        let len = fields.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.active_field = Some(fields[next]);
    }

    // -- context / pending ------------------------------------------------

    pub fn observe_context(&mut self, context: Option<ApplyWorldContext>, host_state: SimState) {
        self.context = context;
        self.host_state = host_state;
    }

    pub fn current_tick(&self) -> u64 {
        self.context
            .as_ref()
            .map(|ctx| ctx.current_tick)
            .unwrap_or(0)
    }

    pub fn begin_pending(&mut self, request_id: u128, op: InterventionOp) {
        match &op {
            InterventionOp::LoadCapabilities => self.capabilities_loading = true,
            InterventionOp::LoadProposals => self.proposals_loading = true,
            InterventionOp::LoadProvenance => self.provenance_loading = true,
            _ => {}
        }
        self.pending.push((request_id, op));
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<InterventionOp> {
        let index = self.pending.iter().position(|(id, _)| *id == request_id)?;
        let (_, op) = self.pending.remove(index);
        Some(op)
    }

    pub fn is_pending(&self, predicate: impl Fn(&InterventionOp) -> bool) -> bool {
        self.pending.iter().any(|(_, op)| predicate(op))
    }

    pub fn has_pending_work(&self) -> bool {
        !self.pending.is_empty()
    }

    // -- draft editing ----------------------------------------------------

    pub(super) fn execution_pending(&self) -> bool {
        self.is_pending(|op| matches!(op, InterventionOp::Execute | InterventionOp::ReplayExecute))
    }

    pub(crate) fn invalidate_review(&mut self) {
        self.preview = None;
        // The host may already have applied this request. Keep its bindings
        // until we can account for the response, even if editing continues.
        if self.execution_pending() {
            return;
        }
        self.proposal = None;
        self.proposal_meta = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_meta = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.status_note_key = None;
        self.clear_error();
    }

    pub fn select_kind(&mut self, kind: InterventionKindChoice) {
        if self.draft.kind != kind {
            self.invalidate_review();
        }
        self.draft.kind = kind;
        if !kind.origin_allowed(self.draft.selection_origin) {
            self.draft.selection_origin = SelectionOriginV1::UserDirected;
        }
        if self
            .active_field
            .is_none_or(|field| !InterventionField::for_kind(kind).contains(&field))
        {
            self.active_field = InterventionField::for_kind(kind).first().copied();
        }
    }

    pub fn select_origin(&mut self, origin: SelectionOriginV1) -> Result<(), InterventionBlock> {
        if !self.draft.kind.origin_allowed(origin) {
            let block = InterventionBlock::Protocol(format!(
                "selection_origin {origin} is not allowed for this intervention kind"
            ));
            self.block = Some(block.clone());
            return Err(block);
        }
        if self.draft.selection_origin != origin {
            self.invalidate_review();
            self.draft.selection_origin = origin;
        }
        self.block = None;
        Ok(())
    }

    pub fn select_env_op(&mut self, op: EnvironmentOpDraftKind) {
        self.invalidate_review();
        self.draft.env_op = op;
        if op == EnvironmentOpDraftKind::ApplyMatterPulse {
            self.draft.env_field_id = "2".to_owned();
            self.draft.env_value = "65536".to_owned();
        } else {
            self.draft.env_field_id = "1".to_owned();
            self.draft.env_value = "65536".to_owned();
        }
    }

    pub fn set_field(&mut self, field: InterventionField, value: impl Into<String>) {
        let value = value.into();
        if self.draft.field(field) != value {
            self.invalidate_review();
            *self.draft.field_mut(field) = value;
        }
    }

    pub fn push_field_char(&mut self, field: InterventionField, ch: char) {
        let max_bytes = match field {
            InterventionField::EnvAuditLabel => {
                vitagene_protocol::sim_v2::SIM_V2_MAX_AUDIT_LABEL_BYTES
            }
            InterventionField::IdempotencyKey => {
                vitagene_protocol::sim_v2::SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES
            }
            _ => 64,
        };
        let target = self.draft.field_mut(field);
        if !ch.is_control() && target.len() + ch.len_utf8() <= max_bytes {
            target.push(ch);
            self.invalidate_review();
        }
    }

    pub fn backspace_field(&mut self, field: InterventionField) {
        if self.draft.field_mut(field).pop().is_some() {
            self.invalidate_review();
        }
    }

    // -- local actor capability policy -----------------------------------

    pub fn grant_usable_at(grant: &StoredPolicyGrant, at_tick: u64) -> bool {
        grant.state == PolicyGrantState::Active
            && grant.grant.expires_at_tick > at_tick
            && grant.grant.max_uses.is_none_or(|max| grant.uses < max)
    }

    pub fn capability_covers(granted: &str, requested: &str) -> bool {
        if granted == requested
            || matches!(
                granted,
                vitagene_scheduler::CAP_ALL
                    | vitagene_scheduler::CAP_INTERVENTION
                    | vitagene_scheduler::CAP_INTERVENTION_WILDCARD
            )
        {
            return true;
        }
        requested.starts_with("intervention.execute.") && granted == CAP_INTERVENTION_EXECUTE
    }

    pub fn matching_grants(&self, requested: &str) -> Vec<&StoredPolicyGrant> {
        self.capabilities
            .iter()
            .filter(|grant| grant.grant.actor_id == self.actor_id)
            .filter(|grant| Self::capability_covers(&grant.grant.capability, requested))
            .collect()
    }

    pub fn capability_status(&self, requested: &str, at_tick: u64) -> CapabilityUiStatus {
        let grants = self.matching_grants(requested);
        if grants
            .iter()
            .any(|grant| Self::grant_usable_at(grant, at_tick))
        {
            return CapabilityUiStatus::Active;
        }
        if grants.iter().any(|grant| {
            grant.state == PolicyGrantState::Active
                && grant.grant.max_uses.is_some_and(|max| grant.uses >= max)
        }) {
            return CapabilityUiStatus::Exhausted;
        }
        if grants.iter().any(|grant| {
            grant.state == PolicyGrantState::Active && grant.grant.expires_at_tick <= at_tick
        }) || grants
            .iter()
            .any(|grant| grant.state == PolicyGrantState::Expired)
        {
            return CapabilityUiStatus::Expired;
        }
        if grants
            .iter()
            .any(|grant| grant.state == PolicyGrantState::Revoked)
        {
            return CapabilityUiStatus::Revoked;
        }
        CapabilityUiStatus::Missing
    }

    pub fn has_capability(&self, requested: &str, at_tick: u64) -> bool {
        self.capability_status(requested, at_tick) == CapabilityUiStatus::Active
    }

    pub fn is_default_deny(&self, at_tick: u64) -> bool {
        CAPABILITY_CHOICES
            .iter()
            .all(|choice| !self.has_capability(choice.capability, at_tick))
    }

    pub fn actor_grants(&self) -> Vec<&StoredPolicyGrant> {
        self.capabilities
            .iter()
            .filter(|grant| grant.grant.actor_id == self.actor_id)
            .collect()
    }
}

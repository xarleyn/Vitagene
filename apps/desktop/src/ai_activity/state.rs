#[allow(unused_imports)]
use super::*;

impl Default for AiActivityState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiActivityState {
    pub fn new() -> Self {
        Self {
            tab: AiActivityTab::Activity,
            focus: AiActivityFocus::Tabs,
            actor_filter: None,
            kind_filter: ActivityKindFilter::All,
            branch_scoped: true,
            tick_window: TickWindow::All,
            world_id: None,
            branch_id: None,
            world_epoch: None,
            current_tick: 0,
            host_state: SimState::Paused,
            repo_available: false,
            unavailable_reason: None,
            activity_index: 0,
            selected_proposal: None,
            selected_approval: None,
            selected_actor: Some(LOCAL_ACTOR_ID.to_owned()),
            selected_grant_index: 0,
            selected_research_index: 0,
            selected_quota_index: 0,
            provenance_state: AiLoadState::Idle,
            provenance: Vec::new(),
            provenance_total: 0,
            provenance_offset: 0,
            provenance_limit: AI_ACTIVITY_PAGE_LIMIT,
            provenance_has_more: false,
            proposals_state: AiLoadState::Idle,
            proposals: Vec::new(),
            payloads: HashMap::new(),
            payload_loading: None,
            payload_error: None,
            approvals_state: AiLoadState::Idle,
            approvals: Vec::new(),
            approval_missing: Vec::new(),
            known_approval_ids: Vec::new(),
            requested_approval_ids: Vec::new(),
            grants_state: AiLoadState::Idle,
            grants: Vec::new(),
            research_state: AiLoadState::Idle,
            research_jobs: Vec::new(),
            research_missing: Vec::new(),
            known_research_job_ids: Vec::new(),
            requested_research_ids: Vec::new(),
            quota_state: AiLoadState::Idle,
            quota_accounts: Vec::new(),
            requested_quota_scopes: Vec::new(),
            session_checkpoints: Vec::new(),
            pending: Vec::new(),
            error: None,
            block: None,
            status_note_key: None,
            pause_confirm: None,
            pause_batch: None,
            refresh_needed: false,
        }
    }

    // -- context / pending ------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn observe_context(
        &mut self,
        world_id: Option<WorldId>,
        branch_id: Option<BranchId>,
        world_epoch: Option<u64>,
        current_tick: u64,
        host_state: SimState,
        repo_available: bool,
        unavailable_reason: Option<String>,
    ) {
        let branch_changed = self.branch_id.is_some() && self.branch_id != branch_id;
        let world_changed = self.world_id.is_some() && self.world_id != world_id;
        self.world_id = world_id;
        self.branch_id = branch_id;
        self.world_epoch = world_epoch;
        self.current_tick = current_tick;
        self.host_state = host_state;
        self.repo_available = repo_available;
        self.unavailable_reason = unavailable_reason;
        if branch_changed || world_changed {
            self.refresh_needed = true;
        }
    }

    pub fn begin_pending(&mut self, request_id: u128, op: AiActivityPending) {
        match &op {
            AiActivityPending::LoadProvenance => self.provenance_state = AiLoadState::Loading,
            AiActivityPending::LoadProposals => self.proposals_state = AiLoadState::Loading,
            AiActivityPending::LoadPayload(proposal_id) => {
                self.payload_loading = Some(*proposal_id);
                self.payload_error = None;
            }
            AiActivityPending::LoadApprovals => self.approvals_state = AiLoadState::Loading,
            AiActivityPending::LoadGrants => self.grants_state = AiLoadState::Loading,
            AiActivityPending::LoadResearch => self.research_state = AiLoadState::Loading,
            AiActivityPending::LoadQuota => self.quota_state = AiLoadState::Loading,
            _ => {}
        }
        self.pending.push((request_id, op));
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<AiActivityPending> {
        let index = self.pending.iter().position(|(id, _)| *id == request_id)?;
        Some(self.pending.remove(index).1)
    }

    pub fn is_pending(&self, request_id: u128) -> bool {
        self.pending.iter().any(|(id, _)| *id == request_id)
    }

    pub fn has_pending_kind(&self, predicate: impl Fn(&AiActivityPending) -> bool) -> bool {
        self.pending.iter().any(|(_, op)| predicate(op))
    }

    pub fn has_pending_work(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn take_refresh_needed(&mut self) -> bool {
        std::mem::take(&mut self.refresh_needed)
    }

    pub fn mark_refresh_needed(&mut self) {
        self.refresh_needed = true;
    }

    pub fn clear_requested_tracking(&mut self) {
        self.requested_approval_ids.clear();
        self.requested_research_ids.clear();
        self.requested_quota_scopes.clear();
    }

    // -- filters / queries ------------------------------------------------

    pub fn active_branch_filter(&self) -> Option<BranchId> {
        if self.branch_scoped {
            self.branch_id
        } else {
            None
        }
    }

    pub fn provenance_query(&self) -> AiActivityProvenanceQuery {
        AiActivityProvenanceQuery {
            world_id: self.world_id,
            branch_id: self.active_branch_filter(),
            tick_min: self.tick_window.tick_min(self.current_tick),
            tick_max: None,
            proposal_id: None,
            approval_id: None,
            actor_id: self.actor_filter.clone(),
            kind: self.kind_filter.provenance_kind(),
            offset: self.provenance_offset.min(u32::MAX as usize) as u32,
            limit: self
                .provenance_limit
                .clamp(1, AI_ACTIVITY_PROVENANCE_MAX_LIMIT as usize) as u32,
        }
    }

    pub fn cycle_actor_filter(&mut self) {
        let actors = self.known_actors();
        let mut options: Vec<Option<String>> = vec![None];
        options.extend(actors.into_iter().map(Some));
        let current = self.actor_filter.as_ref().and_then(|actor| {
            options
                .iter()
                .position(|item| item.as_deref() == Some(actor))
        });
        let next = match current {
            Some(index) if index + 1 < options.len() => index + 1,
            _ => 0,
        };
        self.actor_filter = options[next].clone();
        self.provenance_offset = 0;
    }

    pub fn cycle_kind_filter(&mut self, forward: bool) {
        self.kind_filter = self.kind_filter.cycle(forward);
        self.provenance_offset = 0;
    }

    pub fn toggle_branch_scope(&mut self) {
        self.branch_scoped = !self.branch_scoped;
        self.provenance_offset = 0;
    }

    pub fn cycle_tick_window(&mut self, forward: bool) {
        self.tick_window = self.tick_window.cycle(forward);
        self.provenance_offset = 0;
    }

    pub fn next_page(&mut self) -> bool {
        if !self.provenance_has_more {
            return false;
        }
        self.provenance_offset = self.provenance_offset.saturating_add(self.provenance_limit);
        true
    }

    pub fn prev_page(&mut self) -> bool {
        if self.provenance_offset == 0 {
            return false;
        }
        self.provenance_offset = self.provenance_offset.saturating_sub(self.provenance_limit);
        true
    }

    pub fn known_actors(&self) -> Vec<String> {
        let mut actors = BTreeSet::new();
        actors.insert(LOCAL_ACTOR_ID.to_owned());
        for grant in &self.grants {
            actors.insert(grant.grant.actor_id.as_str().to_owned());
        }
        for row in &self.provenance {
            actors.insert(row.record.actor_id.as_str().to_owned());
        }
        if let Some(selected) = &self.selected_actor {
            actors.insert(selected.clone());
        }
        actors.into_iter().collect()
    }

    pub fn desired_approval_ids(&self) -> Vec<ApprovalId> {
        let mut ids = BTreeSet::new();
        for id in &self.known_approval_ids {
            ids.insert(*id);
        }
        for row in &self.provenance {
            ids.insert(row.record.approval.approval_id);
        }
        ids.into_iter().collect()
    }

    pub fn desired_research_ids(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for id in &self.known_research_job_ids {
            ids.insert(id.clone());
        }
        ids.into_iter().collect()
    }

    pub fn quota_scope_for_actor(actor: &str) -> (String, String) {
        (
            format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor}"),
            QUOTA_UNIT.to_owned(),
        )
    }

    pub fn desired_quota_scopes(&self) -> Vec<(String, String)> {
        let mut scopes = BTreeSet::new();
        for actor in self.known_actors() {
            scopes.insert(Self::quota_scope_for_actor(&actor));
        }
        scopes.into_iter().collect()
    }
}

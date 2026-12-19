#[allow(unused_imports)]
use super::*;

impl AiActivityState {
    // -- selection --------------------------------------------------------

    pub fn select_tab(&mut self, tab: AiActivityTab) {
        self.tab = tab;
        self.focus = AiActivityFocus::Tabs;
        self.block = None;
    }

    pub fn cycle_focus(&mut self, forward: bool) {
        self.focus = self.focus.cycle(forward);
    }

    pub fn cycle_proposal(&mut self, delta: i32) {
        if self.proposals.is_empty() {
            self.selected_proposal = None;
            return;
        }
        let current = self
            .selected_proposal
            .and_then(|id| self.proposals.iter().position(|row| row.proposal_id == id))
            .unwrap_or(0) as i32;
        let len = self.proposals.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_proposal = Some(self.proposals[next].proposal_id);
    }

    pub fn cycle_approval(&mut self, delta: i32) {
        if self.approvals.is_empty() {
            self.selected_approval = None;
            return;
        }
        let current = self
            .selected_approval
            .and_then(|id| {
                self.approvals
                    .iter()
                    .position(|row| row.approval.approval_id == id)
            })
            .unwrap_or(0) as i32;
        let len = self.approvals.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_approval = Some(self.approvals[next].approval.approval_id);
    }

    pub fn cycle_activity(&mut self, delta: i32) {
        let len = self.activity_entries().len() as i32;
        if len == 0 {
            self.activity_index = 0;
        } else {
            let next = (self.activity_index as i32 + delta).rem_euclid(len) as usize;
            self.activity_index = next;
        }
    }

    pub fn cycle_actor_selection(&mut self, delta: i32) {
        let actors = self.known_actors();
        if actors.is_empty() {
            self.selected_actor = None;
            return;
        }
        let current = self
            .selected_actor
            .as_ref()
            .and_then(|actor| actors.iter().position(|item| item == actor))
            .unwrap_or(0) as i32;
        let len = actors.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_actor = Some(actors[next].clone());
        self.selected_grant_index = 0;
        self.pause_confirm = None;
    }

    pub fn cycle_grant(&mut self, delta: i32) {
        let len = self.grants_for_selected_actor().len() as i32;
        if len == 0 {
            self.selected_grant_index = 0;
        } else {
            let next = (self.selected_grant_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_grant_index = next;
        }
    }

    pub fn cycle_research(&mut self, delta: i32) {
        let len = self.research_jobs.len() as i32;
        if len == 0 {
            self.selected_research_index = 0;
        } else {
            let next = (self.selected_research_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_research_index = next;
        }
    }

    pub fn cycle_quota(&mut self, delta: i32) {
        let len = self.quota_accounts.len() as i32;
        if len == 0 {
            self.selected_quota_index = 0;
        } else {
            let next = (self.selected_quota_index as i32 + delta).rem_euclid(len) as usize;
            self.selected_quota_index = next;
        }
    }

    pub fn track_approval_id(&mut self, approval_id: ApprovalId) {
        if !self.known_approval_ids.contains(&approval_id) {
            self.known_approval_ids.push(approval_id);
        }
    }

    pub fn track_research_job_id(&mut self, job_id: impl Into<String>) {
        let job_id = job_id.into();
        if !self.known_research_job_ids.contains(&job_id) {
            self.known_research_job_ids.push(job_id);
        }
    }

    // -- display helpers --------------------------------------------------

    /// Honest local connection/policy-store label (never an "online" state).
    pub const fn policy_store_label_key(repo_available: bool) -> &'static str {
        if repo_available {
            "ai.policy_store.available"
        } else {
            "ai.policy_store.unavailable"
        }
    }
}

/// Short hex prefix for compact UI display.
pub fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

/// Canonical actor-kind label key.
pub const fn actor_kind_label_key(kind: ActorKindV1) -> &'static str {
    match kind {
        ActorKindV1::Human => "ai.actor_kind.human",
        ActorKindV1::AiAgent => "ai.actor_kind.ai_agent",
        ActorKindV1::Cli => "ai.actor_kind.cli",
        ActorKindV1::Scenario => "ai.actor_kind.scenario",
        ActorKindV1::System => "ai.actor_kind.system",
    }
}

/// Canonical provenance-kind label key.
pub const fn provenance_kind_label_key(kind: ProvenanceKindV1) -> &'static str {
    match kind {
        ProvenanceKindV1::ArtificialGenomeInjection => "ai.kind.inject_genome",
        ProvenanceKindV1::ArtificialGenomeReplacement => "ai.kind.replace_genome",
        ProvenanceKindV1::EnvironmentEdit => "ai.kind.environment_edit",
    }
}

/// Canonical client-identity label (safe: bounded actor/verifier ids only).
pub fn client_identity_label(identity: &ClientIdentityV1) -> String {
    match identity {
        ClientIdentityV1::Claimed(actor) => {
            format!("claimed {}", sanitize_display(actor.as_str()))
        }
        ClientIdentityV1::Verified { actor, verifier } => format!(
            "verified {} by {}",
            sanitize_display(actor.as_str()),
            sanitize_display(verifier.as_str())
        ),
    }
}

/// Safe single-line provenance summary. Never includes opaque bytes or payloads
/// and sanitizes every free-text metadata field before display.
pub fn provenance_summary(row: &ProvenanceRecordRow) -> String {
    let record = &row.record;
    let skill = record
        .skill
        .as_ref()
        .map(|skill| {
            format!(
                " · skill {}{}",
                sanitize_display(skill.skill_id.as_str()),
                skill
                    .version
                    .as_deref()
                    .map(|version| format!("@{}", sanitize_display(version)))
                    .unwrap_or_default()
            )
        })
        .unwrap_or_default();
    format!(
        "#{} t{} r{} · {} · actor {} ({}) · {}{} · session {:032x} · proposal {}… · approval {}… · hash {}… · origin {} · delta m{} e{} · natural=false · phase {} · world {}… branch {}… epoch {}",
        row.id,
        row.context.tick,
        record.revision,
        provenance_kind_label_key(record.provenance_kind),
        sanitize_display(record.actor_id.as_str()),
        actor_kind_label_key(record.actor_kind),
        skill,
        client_identity_label(&record.client_identity),
        record.session_id,
        short_hex(&record.proposal_id.to_hex(), 12),
        short_hex(&record.approval.approval_id.to_hex(), 12),
        short_hex(&record.content_hash.to_hex(), 16),
        record.selection_origin.name(),
        record.external_delta.matter_raw,
        record.external_delta.energy_raw,
        sanitize_display(&row.context.phase),
        short_hex(&row.context.world_id.to_hex(), 8),
        short_hex(&row.context.branch_id.to_hex(), 8),
        record.world_epoch,
    )
}

/// Build a deterministic headless test record helper? Kept out: tests construct
/// protocol/persistence rows directly through public APIs.
pub fn approval_expiry_countdown(approval: &ApprovalV1, at_tick: u64) -> u64 {
    approval.expires_at_tick.saturating_sub(at_tick)
}

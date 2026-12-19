#[allow(unused_imports)]
use super::*;

fn ai_unexpected_v2(lang: Language) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: tr(lang, "ai.input.unexpected_reply_payload"),
    })
}

impl VitageneDesktop {
    pub(crate) fn ai_activity_on_reply(&mut self, reply: V2Reply, _now: Instant) {
        let Some(pending) = self.ai_activity.take_pending(reply.request_id) else {
            return;
        };
        let lang = self.ui.language;
        let unexpected = || ai_unexpected_v2(lang);
        match pending {
            AiActivityPending::LoadProvenance => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Provenance(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_provenance_result(mapped);
            }
            AiActivityPending::LoadProposals => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Proposals(list) => Ok(list),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_proposals_result(mapped);
            }
            AiActivityPending::LoadPayload(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::ProposalPayload(payload) => Ok(*payload),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_payload_result(proposal_id, mapped);
            }
            AiActivityPending::LoadApprovals => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Approvals(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_approvals_result(mapped);
            }
            AiActivityPending::LoadGrants => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::PolicyGrants(list) => Ok(list),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_grants_result(mapped);
            }
            AiActivityPending::LoadResearch => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Research(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_research_result(mapped);
            }
            AiActivityPending::LoadQuota => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Quota(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_quota_result(mapped);
            }
            AiActivityPending::ApproveProposal(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                        SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(approval)) => {
                            Ok(*approval)
                        }
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_approve_result(proposal_id, mapped);
            }
            AiActivityPending::RevokeProposal(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_proposal_result(proposal_id, mapped);
                self.ai_activity_request_proposals();
            }
            AiActivityPending::RevokeApproval(approval_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_approval_result(approval_id, mapped);
                self.ai_activity.requested_approval_ids.clear();
            }
            AiActivityPending::RevokeGrant {
                grant_id,
                pause_actor,
            } => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_grant_result(&grant_id, pause_actor.clone(), mapped);
                if pause_actor.is_some() && self.ai_activity.pause_batch.is_none() {
                    self.ai_activity_request_grants();
                }
            }
            AiActivityPending::GrantCapability { actor, capability } => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Grant(grant)) => Ok(*grant),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_grant_capability_result(&actor, &capability, mapped);
            }
        }
        self.poll_requested = true;
        self.ai_activity_persist_prefs();
    }

    pub(super) fn ai_activity_after_filter_change(&mut self) {
        self.ai_activity_persist_prefs();
        self.ai_activity_request_provenance();
    }

    pub(crate) fn ai_activity_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.ai_activity
                .cycle_focus(!event.keystroke.modifiers.shift);
            self.ai_activity_persist_prefs();
            cx.notify();
            return;
        }
        if let Some(index) = key
            .chars()
            .next()
            .filter(|_| key.len() == 1)
            .and_then(|ch| ch.to_digit(10))
            .and_then(|digit| digit.checked_sub(1))
            .and_then(|index| AiActivityTab::from_index(index as usize))
        {
            self.ai_activity.select_tab(index);
            self.ai_activity_persist_prefs();
            cx.notify();
            return;
        }
        match self.ai_activity.tab {
            AiActivityTab::Activity => match key {
                "up" => {
                    self.ai_activity.cycle_activity(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_activity(1);
                    cx.notify();
                }
                "a" => {
                    self.ai_activity.cycle_actor_filter();
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "k" => {
                    self.ai_activity.cycle_kind_filter(true);
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "b" => {
                    self.ai_activity.toggle_branch_scope();
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "t" => {
                    self.ai_activity.cycle_tick_window(true);
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "n" => self.ai_activity_next_page_action(cx),
                "p" => self.ai_activity_prev_page_action(cx),
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Approvals => match key {
                "up" => {
                    self.ai_activity.cycle_proposal(-1);
                    let id = self.ai_activity.selected_proposal;
                    if let Some(id) = id {
                        self.ai_activity_select_proposal_action(id, cx);
                    } else {
                        cx.notify();
                    }
                }
                "down" => {
                    self.ai_activity.cycle_proposal(1);
                    let id = self.ai_activity.selected_proposal;
                    if let Some(id) = id {
                        self.ai_activity_select_proposal_action(id, cx);
                    } else {
                        cx.notify();
                    }
                }
                "left" => {
                    self.ai_activity.cycle_approval(-1);
                    cx.notify();
                }
                "right" => {
                    self.ai_activity.cycle_approval(1);
                    cx.notify();
                }
                "v" => self.ai_activity_review_selected_action(cx),
                "a" => self.ai_activity_approve_selected_action(cx),
                "x" => {
                    if let Some(id) = self.ai_activity.selected_proposal {
                        self.ai_activity_revoke_proposal_action(id, cx);
                    }
                }
                "y" => {
                    if let Some(id) = self.ai_activity.selected_approval {
                        self.ai_activity_revoke_approval_action(id, cx);
                    }
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Agents => match key {
                "up" => {
                    self.ai_activity.cycle_grant(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_grant(1);
                    cx.notify();
                }
                "left" => {
                    self.ai_activity.cycle_actor_selection(-1);
                    cx.notify();
                }
                "right" => {
                    self.ai_activity.cycle_actor_selection(1);
                    cx.notify();
                }
                "p" => self.ai_activity_pause_selected_actor_action(cx),
                "g" => self.ai_activity_regrant_action(CAP_INTERVENTION_PROPOSE, cx),
                "e" => self.ai_activity_regrant_action(CAP_INTERVENTION_EXECUTE, cx),
                "x" => {
                    if let Some(grant) = self.ai_activity.selected_grant() {
                        self.ai_activity_revoke_grant_action(grant.grant.grant_id, cx);
                    }
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Research => match key {
                "up" => {
                    self.ai_activity.cycle_research(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_research(1);
                    cx.notify();
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Quota => match key {
                "up" => {
                    self.ai_activity.cycle_quota(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_quota(1);
                    cx.notify();
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
        }
    }
}

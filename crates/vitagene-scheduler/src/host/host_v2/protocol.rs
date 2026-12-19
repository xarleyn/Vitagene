use super::*;

impl HostCore {
    pub(super) fn next_sidecar_context(&mut self, phase: &str) -> SidecarContext {
        let seq = self.sidecar_command_seq;
        self.sidecar_command_seq = self.sidecar_command_seq.saturating_add(1);
        SidecarContext::new(self.world_id, self.branch_id, self.tick_u64(), phase, seq)
            .expect("host sidecar context is valid")
    }

    pub(super) fn base_v2_reply(&self, request: &SimV2Request, status: SimStatus) -> SimV2Reply {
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

    pub(super) fn v2_error_reply(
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

    pub(super) fn v2_result_reply(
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

    pub(super) fn v2_cache_insert(&mut self, request: &SimV2Request, reply: &SimV2Reply) {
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

    pub(super) fn respond_v2_now(
        &mut self,
        request: &SimV2Request,
        reply_tx: SyncSender<SimV2Reply>,
        reply: SimV2Reply,
    ) {
        debug_assert!(reply.validate().is_ok(), "invalid SimV2Reply built by host");
        self.v2_cache_insert(request, &reply);
        let _ = reply_tx.try_send(reply);
    }

    pub(super) fn check_preconditions(&self, pre: &PreconditionsV1) -> Result<(), SimV2ErrorV1> {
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

    pub(super) fn require_persistence(&self) -> Result<(), SimV2ErrorV1> {
        if self.persistence.is_none() {
            return Err(v2_core(
                SimErrorCode::CheckpointUnavailable,
                false,
                "v2 interventions require a host backed by a persistent repository",
            ));
        }
        Ok(())
    }

    pub(super) fn require_policy(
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

    pub(super) fn consume_policy(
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

    pub(super) fn consume_request_quota(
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

    pub(super) fn commit_snapshot_checkpoint(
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

    pub(super) fn verify_checkpoint_committed(&self, id: CheckpointId) -> Result<(), SimV2ErrorV1> {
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
        if let Err(error) = self.take_rate_limit_slot() {
            let reply = self.v2_error_reply(
                &request,
                SimStatus::Rejected,
                v2_core(error.code, error.retryable, error.detail),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if let Err(error) = self.check_cancelled_v2() {
            let reply = self.v2_error_reply(&request, SimStatus::Rejected, error);
            let _ = reply_tx.try_send(reply);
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
}

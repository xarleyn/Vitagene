use super::*;

impl HostCore {
    pub(crate) fn handle_admin(&mut self, call: HostAdminCall) {
        match call {
            #[cfg(feature = "virtual-cluster")]
            HostAdminCall::ExpandTerritory { side, epoch, reply } => {
                let result = self.expand_territory(side, epoch);
                let _ = reply.try_send(result);
            }
            HostAdminCall::QueryProvenance(filter, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .query_provenance(&filter)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProvenance(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_provenance(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProposal(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_proposal(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetProposalPayload(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_proposal_payload(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::ListProposals(world, branch, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .list_proposals(world, branch)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokeProposal(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_proposal(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetApproval(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_approval(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokeApproval(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_approval(id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GrantPolicy(grant, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .grant_policy(&grant)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GrantActorCapability {
                actor,
                capability,
                expires_at_tick,
                max_uses,
                reply,
            } => {
                let tick = self.tick_u64();
                let seq = self.sidecar_command_seq;
                self.sidecar_command_seq = self.sidecar_command_seq.saturating_add(1);
                let result = match self.persistence.as_ref() {
                    None => Err(admin_err(
                        SimErrorCode::CheckpointUnavailable,
                        false,
                        "no repository",
                    )),
                    Some(persistence) => match SidecarContext::new(
                        self.world_id,
                        self.branch_id,
                        tick,
                        SIDECAR_PHASE_POLICY,
                        seq,
                    ) {
                        Err(error) => Err(admin_err(
                            SimErrorCode::InvalidArgument,
                            false,
                            error.to_string(),
                        )),
                        Ok(context) => {
                            let grant = PolicyGrant {
                                grant_id: derive_grant_id(
                                    self.world_id,
                                    self.branch_id,
                                    &actor,
                                    &capability,
                                    expires_at_tick,
                                    max_uses,
                                    seq,
                                ),
                                actor_id: actor,
                                capability,
                                context,
                                expires_at_tick,
                                max_uses,
                            };
                            persistence
                                .repo
                                .catalog()
                                .grant_policy(&grant)
                                .map_err(|error| {
                                    persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                                })
                        }
                    },
                };
                let _ = reply.try_send(result);
            }
            HostAdminCall::RevokePolicyGrant(id, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .revoke_policy_grant(&id)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::ListPolicyGrants(query, reply) => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .query_policy_grants(&query)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::SetQuotaLimits {
                scope,
                unit,
                soft_limit,
                hard_limit,
                reply,
            } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .set_quota_limits(&scope, &unit, soft_limit, hard_limit)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::InvalidArgument)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetQuotaAccount { scope, unit, reply } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_quota_account(&scope, &unit)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetIdempotency {
                world_id,
                branch_id,
                key,
                reply,
            } => {
                let result = self
                    .persistence
                    .as_ref()
                    .ok_or_else(|| {
                        admin_err(SimErrorCode::CheckpointUnavailable, false, "no repository")
                    })
                    .and_then(|persistence| {
                        persistence
                            .repo
                            .catalog()
                            .get_idempotency(world_id, branch_id, &key)
                            .map_err(|error| {
                                persistence_error_to_sim(&error, SimErrorCode::NotFound)
                            })
                    });
                let _ = reply.try_send(result);
            }
            HostAdminCall::GetStateHash(reply) => {
                let result = Ok(Digest::from_bytes(self.sim.state_hash()));
                let _ = reply.try_send(result);
            }
        }
    }
}

//! Control-mode tool handlers (world lifecycle, time control, genome
//! assembly/injection, environment edits and checkpoint/branch operations).

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Map, Value, json};
use vitagene_genome_lab::{assemble as lab_assemble, validate_bytes};
use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, ControlStateV1, ForkResultV1, JobId, JobStateV1,
    JobStatusV1, RestoreResultV1, SimState, SpeedResultV1, StepResultV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalReferenceV1, ApproveProposalV1, EditEnvironmentProposalV1,
    EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey, InjectGenomeProposalV1,
    InterventionAppliedV1, InterventionExecuteV1, InterventionKindV1, InterventionOutcomeV1,
    PreconditionsV1, ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1,
    SimV2ReplyResultV1, SimV2RequestPayloadV1, SpawnPlacementV1,
};
use vitagene_protocol::{CheckpointId, CheckpointReason};

use crate::adapter::{Adapter, STATE_HASH_UNAVAILABLE_REASON};
use crate::args::{
    expect_arguments, optional_bool, optional_u64, page_request, reject_unknown, required_i32,
    required_u16, required_u64,
};
use crate::assets::AssetResolver;
use crate::error::AdapterError;
use crate::formats::{genome_ref_json, hex_encode, world_summary_json};
use crate::host::{ObservedSnapshot, WorldGateway};
use crate::lab::{WorldSpec, build_control_world};
use crate::limits::{
    DEFAULT_PAGE_LIMIT, MAX_EMBEDDED_ASM_BYTES, MAX_PAGE_LIMIT, MAX_PRE_RUN_TICKS,
};

const MAX_STEP_TICKS_PER_CALL: u32 = 100_000;

fn required_string<'a>(
    args: &'a Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<&'a str, AdapterError> {
    match args.get(key) {
        Some(Value::String(value)) => {
            if value.is_empty() || value.len() > max_len {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` must be 1..={max_len} bytes"
                )));
            }
            Ok(value.as_str())
        }
        Some(_) => Err(AdapterError::invalid_argument(format!(
            "argument `{key}` must be a string"
        ))),
        None => Err(AdapterError::invalid_argument(format!(
            "missing required argument `{key}`"
        ))),
    }
}

fn optional_string(
    args: &Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<Option<String>, AdapterError> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => {
            if value.is_empty() || value.len() > max_len {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` must be 1..={max_len} bytes"
                )));
            }
            Ok(Some(value.clone()))
        }
        Some(_) => Err(AdapterError::invalid_argument(format!(
            "argument `{key}` must be a string"
        ))),
    }
}

fn optional_i32_arg(args: &Map<String, Value>, key: &str) -> Result<Option<i32>, AdapterError> {
    match args.get(key) {
        None => Ok(None),
        Some(value) => {
            let Some(raw) = value.as_i64() else {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` must be a signed 32-bit integer"
                )));
            };
            let parsed = i32::try_from(raw).map_err(|_| {
                AdapterError::invalid_argument(format!(
                    "argument `{key}` is outside the signed 32-bit integer range"
                ))
            })?;
            Ok(Some(parsed))
        }
    }
}

fn optional_u32_arg(
    args: &Map<String, Value>,
    key: &str,
    min: u32,
    max: u32,
) -> Result<Option<u32>, AdapterError> {
    match args.get(key) {
        None => Ok(None),
        Some(value) => {
            let Some(raw) = value.as_u64() else {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` must be an unsigned 32-bit integer"
                )));
            };
            let parsed = u32::try_from(raw).map_err(|_| {
                AdapterError::invalid_argument(format!(
                    "argument `{key}` is outside the unsigned 32-bit integer range"
                ))
            })?;
            if !(min..=max).contains(&parsed) {
                return Err(AdapterError::invalid_argument(format!(
                    "argument `{key}` value {parsed} is outside {min}..={max}"
                )));
            }
            Ok(Some(parsed))
        }
    }
}

fn required_u32_arg(
    args: &Map<String, Value>,
    key: &str,
    min: u32,
    max: u32,
) -> Result<u32, AdapterError> {
    optional_u32_arg(args, key, min, max)?
        .ok_or_else(|| AdapterError::invalid_argument(format!("missing required argument `{key}`")))
}

fn optional_i64_arg(args: &Map<String, Value>, key: &str) -> Result<Option<i64>, AdapterError> {
    match args.get(key) {
        None => Ok(None),
        Some(value) => value.as_i64().map(Some).ok_or_else(|| {
            AdapterError::invalid_argument(format!("argument `{key}` must be a signed integer"))
        }),
    }
}

fn selection_origin(
    args: &Map<String, Value>,
    default: SelectionOriginV1,
) -> Result<SelectionOriginV1, AdapterError> {
    match args.get("selection_origin") {
        None => Ok(default),
        Some(Value::String(text)) => match text.as_str() {
            "UserDirected" => Ok(SelectionOriginV1::UserDirected),
            "Mixed" => Ok(SelectionOriginV1::Mixed),
            "ScenarioDirected" => Ok(SelectionOriginV1::ScenarioDirected),
            other => Err(AdapterError::invalid_argument(format!(
                "unknown selection_origin `{other}`"
            ))),
        },
        Some(_) => Err(AdapterError::invalid_argument(
            "argument `selection_origin` must be a string",
        )),
    }
}

fn checkpoint_id_arg(args: &Map<String, Value>) -> Result<CheckpointId, AdapterError> {
    let text = required_string(args, "checkpoint_id", 64)?;
    if text.len() != 64 {
        return Err(AdapterError::invalid_argument(format!(
            "argument `checkpoint_id` must be exactly 64 hexadecimal characters (got {})",
            text.len()
        )));
    }
    CheckpointId::from_hex(text).map_err(|_| {
        AdapterError::invalid_argument("argument `checkpoint_id` is not valid hex".to_owned())
    })
}

fn sim_state_name(state: SimState) -> &'static str {
    state.name()
}

fn job_status_json(job: &JobStatusV1) -> Value {
    let checkpoint_id = job.checkpoint_id.map(|id| id.to_hex());
    let error = job.error.as_ref().map(|error| {
        json!({
            "code": error.code.name(),
            "retryable": error.retryable,
            "detail": error.detail,
        })
    });
    json!({
        "job_id": job.job_id.as_u64(),
        "state": job.state.name(),
        "capture_tick": job.capture_tick,
        "checkpoint_id": checkpoint_id,
        "error": error,
    })
}

fn checkpoint_summary_json(summary: &CheckpointSummaryV1) -> Value {
    let reasons: Vec<&str> = summary.reasons.iter().map(|reason| reason.name()).collect();
    json!({
        "checkpoint_id": summary.checkpoint_id.to_hex(),
        "world_id": summary.world_id.to_hex(),
        "branch_id": summary.branch_id.to_hex(),
        "tick": summary.tick,
        "sim_time_q32_32": summary.sim_time_q32_32,
        "reasons": reasons,
        "parent_checkpoint_id": summary.parent_checkpoint_id.map(|id| id.to_hex()),
        "engine_build_id": summary.engine_build_id,
        "ruleset_hash": summary.ruleset_hash.to_hex(),
        "isa_version": summary.isa_version,
        "snapshot_schema_version": summary.snapshot_schema_version,
        "determinism_profile": summary.determinism_profile,
        "state_hash": summary.state_hash.to_hex(),
        "section_count": summary.section_count,
        "label": summary.label,
        "pinned": summary.pinned,
    })
}

fn checkpoint_list_json(list: &CheckpointListV1) -> Value {
    let checkpoints: Vec<Value> = list
        .checkpoints
        .iter()
        .map(checkpoint_summary_json)
        .collect();
    json!({
        "branch_id": list.branch_id.to_hex(),
        "checkpoints": checkpoints,
        "next_cursor": list.next_cursor.as_ref().map(|cursor| hex_encode(cursor)),
    })
}

fn control_state_json(state: &ControlStateV1) -> Value {
    json!({
        "state": state.state.name(),
        "state_id": state.state.as_u16(),
        "tick": state.tick,
        "speed_numerator": state.speed_numerator,
        "speed_denominator": state.speed_denominator,
    })
}

fn step_result_json(result: &StepResultV1) -> Value {
    json!({
        "requested_count": result.requested_count,
        "completed_count": result.completed_count,
        "stop_reason": result.stop_reason.name(),
        "tick": result.tick,
        "state": result.state.name(),
    })
}

fn restore_result_json(result: &RestoreResultV1) -> Value {
    json!({
        "checkpoint_id": result.checkpoint_id.to_hex(),
        "branch_id": result.branch_id.to_hex(),
        "world_epoch": result.world_epoch,
        "tick": result.tick,
        "revision": result.revision,
    })
}

fn fork_result_json(result: &ForkResultV1) -> Value {
    json!({
        "checkpoint_id": result.checkpoint_id.to_hex(),
        "branch_id": result.branch_id.to_hex(),
        "world_epoch": result.world_epoch,
        "tick": result.tick,
        "revision": result.revision,
    })
}

fn applied_json(applied: &InterventionAppliedV1) -> Value {
    let outcome = match &applied.outcome {
        InterventionOutcomeV1::InjectedGenome { cell_id, genome } => json!({
            "kind": "injected_genome",
            "cell_id": cell_id,
            "genome": genome_ref_json(genome),
        }),
        InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id,
            previous_genome,
            new_genome,
        } => json!({
            "kind": "replaced_genome_reset_vm",
            "cell_id": cell_id,
            "previous_genome": genome_ref_json(previous_genome),
            "new_genome": genome_ref_json(new_genome),
        }),
        InterventionOutcomeV1::EditedEnvironment {
            operation_count,
            audit_label,
        } => json!({
            "kind": "edited_environment",
            "operation_count": operation_count,
            "audit_label": audit_label,
        }),
    };
    json!({
        "proposal_id": applied.proposal_id.to_hex(),
        "approval_id": applied.approval_id.to_hex(),
        "idempotency_key": applied.idempotency_key.as_str(),
        "provenance_kind": applied.provenance_kind.name(),
        "selection_origin": applied.selection_origin.name(),
        "external_delta": {
            "matter_raw": applied.external_delta.matter_raw,
            "energy_raw": applied.external_delta.energy_raw,
        },
        "outcome": outcome,
        "checkpoint_before": applied.checkpoint_before.to_hex(),
        "checkpoint_after": applied.checkpoint_after.to_hex(),
        "counts_as_natural_mutation": applied.counts_as_natural_mutation,
    })
}

fn genome_v1_from_source(source: &str) -> Result<GenomeV1, AdapterError> {
    let assembled = lab_assemble(source).map_err(|error| {
        AdapterError::invalid_argument(format!("genome assembly failed: {error}"))
    })?;
    if assembled.bytes.is_empty() {
        return Err(AdapterError::invalid_argument(
            "genome assembly produced empty canonical bytes",
        ));
    }
    Ok(GenomeV1::new(assembled.isa_version, assembled.bytes))
}

fn genome_v1_from_args(args: &Map<String, Value>) -> Result<GenomeV1, AdapterError> {
    let assembly = optional_string(args, "assembly", MAX_EMBEDDED_ASM_BYTES)?;
    let genome_path = optional_string(args, "genome", 512)?;
    match (assembly, genome_path) {
        (Some(source), None) => genome_v1_from_source(&source),
        (None, Some(path)) => {
            let resolver = AssetResolver::from_env(None);
            let loaded = resolver.resolve_cli_genome(Some(&path)).map_err(|error| {
                AdapterError::invalid_argument(format!("failed to load genome `{path}`: {error}"))
            })?;
            genome_v1_from_source(&loaded.source)
        }
        (Some(_), Some(_)) => Err(AdapterError::invalid_argument(
            "provide only one of `assembly` or `genome`",
        )),
        (None, None) => Err(AdapterError::invalid_argument(
            "one of `assembly` or `genome` is required",
        )),
    }
}

impl Adapter {
    fn control_ref(&self) -> Result<&crate::adapter::ControlState, AdapterError> {
        self.control.as_ref().ok_or_else(|| {
            AdapterError::policy_denied(
                "control tools require the server to be started with --control".to_owned(),
            )
        })
    }

    fn state_hash_field(gateway: &WorldGateway, control: bool) -> Value {
        if control {
            match gateway.state_hash() {
                Ok(hash) => json!({
                    "available": true,
                    "state_hash": hash.to_hex(),
                }),
                Err(error) => json!({
                    "available": false,
                    "reason": error.message,
                }),
            }
        } else {
            json!({
                "available": false,
                "reason": STATE_HASH_UNAVAILABLE_REASON,
            })
        }
    }

    fn next_idempotency_key(
        &self,
        args: &Map<String, Value>,
    ) -> Result<IdempotencyKey, AdapterError> {
        let explicit = optional_string(args, "idempotency_key", 128)?;
        let key_text = match explicit {
            Some(key) => key,
            None => {
                let control = self.control_ref()?;
                let seq = control.next_idempotency.fetch_add(1, Ordering::AcqRel);
                format!("mcp-lab-{seq}")
            }
        };
        IdempotencyKey::new(key_text).map_err(|error| {
            AdapterError::invalid_argument(format!("invalid idempotency_key: {error}"))
        })
    }

    fn autonomy_actor(
        &self,
        gateway: &WorldGateway,
        observed: &ObservedSnapshot,
    ) -> Result<ActorId, AdapterError> {
        let control = self.control_ref()?;
        if !control.auto_approve {
            return Err(AdapterError::policy_denied(
                "v2 interventions require local autonomy: restart vitagene-mcp with --control --auto-approve".to_owned(),
            )
            .with_hint(
                "This is an explicit operator opt-in for local headless lab worlds; provenance and checkpoints are still recorded.",
            ));
        }
        let actor = self.governance_config().principal.clone();
        let expires_at_tick = observed
            .snapshot
            .tick
            .saturating_add(10_000_000)
            .min(i64::MAX as u64);
        gateway.grant_intervention_capabilities(&actor, expires_at_tick)?;
        Ok(actor)
    }

    fn execute_intervention(
        &self,
        gateway: &WorldGateway,
        observed: &ObservedSnapshot,
        actor: &ActorId,
        args: &Map<String, Value>,
        intervention: InterventionKindV1,
    ) -> Result<Value, AdapterError> {
        let idempotency_key = self.next_idempotency_key(args)?;
        let preconditions = PreconditionsV1 {
            world_id: gateway.world_id(),
            branch_id: observed.snapshot.branch_id,
            world_epoch: observed.snapshot.world_epoch,
            expected_tick: observed.snapshot.tick,
            expected_revision: observed.snapshot.revision,
            expected_state_hash: None,
        };
        let propose = ProposeInterventionV1 {
            preconditions: preconditions.clone(),
            idempotency_key: idempotency_key.clone(),
            intervention,
        };
        let receipt = gateway.request_v2_payload(
            observed,
            actor,
            SimV2RequestPayloadV1::Propose(Box::new(propose)),
        )?;
        let proposal = match receipt {
            SimV2ReplyResultV1::ProposalReceipt(receipt) => receipt.proposal,
            _ => {
                return Err(AdapterError::internal(
                    "ProposeIntervention reply carried an unexpected result variant",
                ));
            }
        };
        let approver = ActorId::new("mcp-local-autonomy").map_err(|error| {
            AdapterError::internal(format!("failed to build local approver actor: {error}"))
        })?;
        let approve = ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver: approver.clone(),
            requested_expires_at_tick: None,
        };
        let approval = gateway.request_v2_trusted(
            observed,
            &approver,
            SimV2RequestPayloadV1::Approve(Box::new(approve)),
        )?;
        let approval = match approval {
            SimV2ReplyResultV1::Approval(approval) => *approval,
            _ => {
                return Err(AdapterError::internal(
                    "ApproveProposal reply carried an unexpected result variant",
                ));
            }
        };
        let execute = InterventionExecuteV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key,
            expected: preconditions,
        };
        let applied = gateway.request_v2_payload(
            observed,
            actor,
            SimV2RequestPayloadV1::Execute(Box::new(execute)),
        )?;
        match applied {
            SimV2ReplyResultV1::InterventionApplied(applied) => {
                self.sync_events_best_effort();
                Ok(applied_json(&applied))
            }
            _ => Err(AdapterError::internal(
                "ExecuteIntervention reply carried an unexpected result variant",
            )),
        }
    }

    pub(crate) fn tool_reset_world(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "label",
                "scenario",
                "scenario_json",
                "genome",
                "genome_asm",
                "seed",
                "pre_run_ticks",
                "initial_cells",
                "max_cells",
                "world_width_cells",
                "world_height_cells",
                "light_q16",
                "nutrients_q16",
                "mutation_enabled",
                "mutation_rate_ppm",
                "ruleset_version",
            ],
        )?;
        let control = self.control_ref()?;
        let spec = WorldSpec {
            scenario: optional_string(&args, "scenario", 512)?,
            scenario_json: optional_string(&args, "scenario_json", 65536)?,
            genome: optional_string(&args, "genome", 512)?,
            genome_asm: optional_string(&args, "genome_asm", MAX_EMBEDDED_ASM_BYTES)?,
            seed: optional_u64(&args, "seed")?,
            pre_run_ticks: Some(
                optional_u64(&args, "pre_run_ticks")?.unwrap_or(control.default_pre_run_ticks),
            ),
            initial_cells: optional_u32_arg(&args, "initial_cells", 1, 65_535)?,
            max_cells: optional_u32_arg(&args, "max_cells", 1, 65_535)?,
            world_width_cells: optional_u32_arg(&args, "world_width_cells", 1, 4096)?,
            world_height_cells: optional_u32_arg(&args, "world_height_cells", 1, 4096)?,
            light_q16: optional_i32_arg(&args, "light_q16")?,
            nutrients_q16: optional_i32_arg(&args, "nutrients_q16")?,
            mutation_enabled: optional_bool(&args, "mutation_enabled")?,
            mutation_rate_ppm: optional_u32_arg(&args, "mutation_rate_ppm", 0, 1_000_000)?,
            ruleset_version: optional_u32_arg(&args, "ruleset_version", 1, 2)?,
            label: optional_string(&args, "label", 120)?,
        };
        let pre_run_ticks = spec.pre_run_ticks.unwrap_or(0);
        if pre_run_ticks > MAX_PRE_RUN_TICKS {
            return Err(AdapterError::invalid_argument(format!(
                "argument `pre_run_ticks` exceeds maximum {MAX_PRE_RUN_TICKS}"
            )));
        }
        let seq = control.next_world_seq.fetch_add(1, Ordering::AcqRel);
        let epoch = self.meta().world_epoch.saturating_add(1);
        let repo_dir = control
            .data_root
            .join(format!("world-{}-{seq}", std::process::id()));
        let built = build_control_world(&spec, control.default_seed, epoch, &repo_dir, true)
            .map_err(AdapterError::invalid_argument)?;
        let observed = built.gateway.observe_snapshot()?;
        let summary = built.gateway.get_world_summary(&observed)?;
        let state_hash = built.gateway.state_hash().ok().map(|hash| hash.to_hex());
        let meta = built.meta.clone();
        let data = json!({
            "world": {
                "label": meta.label,
                "source": meta.source,
                "seed": meta.seed,
                "pre_run_ticks": meta.pre_run_ticks,
                "world_epoch": meta.world_epoch,
                "state": "Paused",
                "state_hash": state_hash,
            },
            "summary": world_summary_json(&summary),
        });
        // Capture any pending events from the old world before replacing it;
        // then let the next sync emit a synthetic world_change to subscribers.
        let _ = self.sync_events();
        self.set_pending_world_change_reason("reset_world");
        {
            let mut guard = self
                .world
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.gateway = std::sync::Arc::new(built.gateway);
            guard.meta = meta;
        }
        self.sync_events_best_effort();
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_step_world(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["ticks", "snapshot_tick", "snapshot_revision"])?;
        let ticks = required_u32_arg(&args, "ticks", 1, MAX_STEP_TICKS_PER_CALL)?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let result = gateway.step(&observed, ticks)?;
        let after = gateway.observe_snapshot()?;
        let summary = gateway.get_world_summary(&after)?;
        let data = json!({
            "step": step_result_json(&result),
            "summary": world_summary_json(&summary),
        });
        self.sync_events_best_effort();
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_play_world(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &[])?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let result = gateway.play(&observed)?;
        let after = gateway.observe_snapshot().unwrap_or(observed);
        let data = json!({
            "control": control_state_json(&result),
            "state_hash": Self::state_hash_field(&gateway, self.control.is_some()),
        });
        self.sync_events_best_effort();
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_pause_world(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &[])?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let result = gateway.pause(&observed)?;
        let after = gateway.observe_snapshot()?;
        let data = json!({
            "control": control_state_json(&result),
            "state_hash": Self::state_hash_field(&gateway, self.control.is_some()),
        });
        self.sync_events_best_effort();
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_set_speed(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["numerator", "denominator"])?;
        let numerator = required_u32_arg(&args, "numerator", 1, u32::MAX)?;
        let denominator = required_u32_arg(&args, "denominator", 1, u32::MAX)?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let result: SpeedResultV1 = gateway.set_speed(&observed, numerator, denominator)?;
        let after = gateway.observe_snapshot()?;
        let data = json!({
            "numerator": result.numerator,
            "denominator": result.denominator,
        });
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_get_state_hash(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["snapshot_tick", "snapshot_revision"])?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let hash = gateway.state_hash()?;
        let data = json!({
            "state_hash": hash.to_hex(),
            "tick": observed.snapshot.tick,
            "revision": observed.snapshot.revision,
        });
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_assemble_genome(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["assembly"])?;
        let assembly = required_string(&args, "assembly", MAX_EMBEDDED_ASM_BYTES)?;
        let assembled = lab_assemble(assembly).map_err(|error| {
            AdapterError::invalid_argument(format!("genome assembly failed: {error}"))
        })?;
        let report = validate_bytes(&assembled.bytes);
        let validation = crate::adapter::validation_json(&report);
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let data = json!({
            "genome": {
                "isa_version": assembled.isa_version,
                "digest": hex_encode(&assembled.digest),
            },
            "byte_length": assembled.bytes.len(),
            "validation": validation,
            "assembly": assembled.disassembly(),
            "assembly_available": true,
        });
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_inject_genome(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "assembly",
                "genome",
                "x_q16_16",
                "y_q16_16",
                "orientation_q16_16",
                "initial_matter_raw",
                "initial_energy_raw",
                "selection_origin",
                "idempotency_key",
            ],
        )?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        if observed.capabilities.message_schema_version == 0 {
            return Err(AdapterError::internal("invalid gateway capabilities"));
        }
        let actor = self.autonomy_actor(&gateway, &observed)?;
        let genome = genome_v1_from_args(&args)?;
        let x_q16_16 = required_i32(&args, "x_q16_16")?;
        let y_q16_16 = required_i32(&args, "y_q16_16")?;
        let orientation_q16_16 = optional_i32_arg(&args, "orientation_q16_16")?.unwrap_or(0);
        let initial_matter_raw = optional_u64(&args, "initial_matter_raw")?
            .unwrap_or(4096)
            .clamp(1, i32::MAX as u64);
        let initial_energy_raw = optional_u64(&args, "initial_energy_raw")?
            .unwrap_or(65_536)
            .clamp(1, i32::MAX as u64);
        let origin = selection_origin(&args, SelectionOriginV1::UserDirected)?;
        let intervention = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome,
            placement: SpawnPlacementV1 {
                x_q16_16,
                y_q16_16,
                orientation_q16_16,
            },
            initial_matter_raw,
            initial_energy_raw,
            selection_origin: origin,
        });
        let applied =
            self.execute_intervention(&gateway, &observed, &actor, &args, intervention)?;
        let after = gateway.observe_snapshot()?;
        Ok(self.success_envelope(&after.snapshot, applied))
    }

    pub(crate) fn tool_replace_genome_reset_vm(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "cell_id",
                "assembly",
                "genome",
                "selection_origin",
                "idempotency_key",
            ],
        )?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let actor = self.autonomy_actor(&gateway, &observed)?;
        let cell_id = required_u64(&args, "cell_id")?;
        let cell = gateway.get_cell(&observed, cell_id)?;
        let replacement = genome_v1_from_args(&args)?;
        let origin = selection_origin(&args, SelectionOriginV1::UserDirected)?;
        let intervention =
            InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
                cell_id,
                expected_current_genome: cell.genome,
                replacement_genome: replacement,
                selection_origin: origin,
            });
        let applied =
            self.execute_intervention(&gateway, &observed, &actor, &args, intervention)?;
        let after = gateway.observe_snapshot()?;
        Ok(self.success_envelope(&after.snapshot, applied))
    }

    pub(crate) fn tool_edit_environment(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "operations",
                "declared_external_delta",
                "audit_label",
                "selection_origin",
                "idempotency_key",
            ],
        )?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let actor = self.autonomy_actor(&gateway, &observed)?;
        let raw_operations = match args.get("operations") {
            Some(Value::Array(items)) if !items.is_empty() && items.len() <= 64 => items,
            _ => {
                return Err(AdapterError::invalid_argument(
                    "argument `operations` must be a non-empty array (max 64 items)",
                ));
            }
        };
        let mut operations = Vec::with_capacity(raw_operations.len());
        for item in raw_operations {
            let object = match item.as_object() {
                Some(object) => object,
                None => {
                    return Err(AdapterError::invalid_argument(
                        "each environment operation must be an object",
                    ));
                }
            };
            let kind = required_string(object, "kind", 64)?;
            let field_id = required_u16(object, "field_id")?;
            let layer = required_u16(object, "layer")?;
            let chunk_x = required_i32(object, "chunk_x")?;
            let chunk_y = required_i32(object, "chunk_y")?;
            match kind {
                "set_light_chunk" => {
                    let target_q16_16 = required_i32(object, "target_q16_16")?;
                    operations.push(EnvironmentOperationV1::SetLightChunk {
                        field_id,
                        layer,
                        chunk_x,
                        chunk_y,
                        target_q16_16,
                    });
                }
                "apply_matter_pulse" => {
                    let delta_q16_16 = match object.get("delta_q16_16") {
                        Some(value) => value.as_i64().ok_or_else(|| {
                            AdapterError::invalid_argument(
                                "apply_matter_pulse.delta_q16_16 must be a signed 64-bit integer",
                            )
                        })?,
                        None => {
                            return Err(AdapterError::invalid_argument(
                                "apply_matter_pulse requires delta_q16_16",
                            ));
                        }
                    };
                    operations.push(EnvironmentOperationV1::ApplyMatterPulse {
                        field_id,
                        layer,
                        chunk_x,
                        chunk_y,
                        delta_q16_16,
                    });
                }
                other => {
                    return Err(AdapterError::invalid_argument(format!(
                        "unknown environment operation kind `{other}`"
                    )));
                }
            }
        }
        let delta_object = match args
            .get("declared_external_delta")
            .and_then(Value::as_object)
        {
            Some(object) => object,
            None => {
                return Err(AdapterError::invalid_argument(
                    "argument `declared_external_delta` must be an object with matter_raw/energy_raw",
                ));
            }
        };
        let matter_raw = optional_i64_arg(delta_object, "matter_raw")?.ok_or_else(|| {
            AdapterError::invalid_argument("declared_external_delta.matter_raw is required")
        })?;
        let energy_raw = optional_i64_arg(delta_object, "energy_raw")?.ok_or_else(|| {
            AdapterError::invalid_argument("declared_external_delta.energy_raw is required")
        })?;
        let audit_label = required_string(&args, "audit_label", 128)?.to_owned();
        let origin = selection_origin(&args, SelectionOriginV1::UserDirected)?;
        let intervention = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations,
            declared_external_delta: ExternalConservationDeltaV1::new(matter_raw, energy_raw),
            audit_label,
            selection_origin: origin,
        });
        let applied =
            self.execute_intervention(&gateway, &observed, &actor, &args, intervention)?;
        let after = gateway.observe_snapshot()?;
        Ok(self.success_envelope(&after.snapshot, applied))
    }

    pub(crate) fn tool_save_checkpoint(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["label", "pin", "reason"])?;
        let label = optional_string(&args, "label", 120)?;
        let pin = optional_bool(&args, "pin")?.unwrap_or(false);
        let reason = match optional_string(&args, "reason", 64)? {
            None => CheckpointReason::Manual,
            Some(name) => CheckpointReason::ALL
                .into_iter()
                .find(|reason| reason.name() == name)
                .ok_or_else(|| {
                    AdapterError::invalid_argument(format!("unknown checkpoint reason `{name}`"))
                })?,
        };
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let mut job = gateway.save_checkpoint(&observed, reason, label, pin)?;
        for _ in 0..200 {
            if matches!(job.state, JobStateV1::Committed | JobStateV1::Failed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            match gateway.get_job(&observed, job.job_id) {
                Ok(next) => job = next,
                Err(_) => break,
            }
        }
        let after = gateway.observe_snapshot()?;
        let checkpoint = match job.checkpoint_id {
            Some(checkpoint_id) => gateway
                .get_checkpoint(&after, checkpoint_id)
                .ok()
                .map(|summary| checkpoint_summary_json(&summary)),
            None => None,
        };
        let data = json!({
            "job": job_status_json(&job),
            "checkpoint": checkpoint,
        });
        self.sync_events_best_effort();
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_list_checkpoints(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["limit", "cursor"])?;
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let list = gateway.get_checkpoints(&observed, page)?;
        let data = checkpoint_list_json(&list);
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_get_checkpoint(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["checkpoint_id"])?;
        let checkpoint_id = checkpoint_id_arg(&args)?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let summary = gateway.get_checkpoint(&observed, checkpoint_id)?;
        let data = checkpoint_summary_json(&summary);
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    pub(crate) fn tool_restore_checkpoint(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["checkpoint_id"])?;
        let checkpoint_id = checkpoint_id_arg(&args)?;
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        self.set_pending_world_change_reason("restore_checkpoint");
        let result = match gateway.restore_checkpoint(&observed, checkpoint_id) {
            Ok(result) => result,
            Err(error) => {
                self.clear_pending_world_change_reason();
                return Err(error);
            }
        };
        let after = gateway.observe_snapshot()?;
        {
            let mut guard = self
                .world
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.meta.world_epoch = result.world_epoch;
        }
        self.sync_events_best_effort();
        let data = json!({
            "restore": restore_result_json(&result),
            "control": {
                "state": sim_state_name(SimState::Paused),
                "tick": after.snapshot.tick,
                "revision": after.snapshot.revision,
            },
        });
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_fork_branch(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["checkpoint_id", "branch_name"])?;
        let checkpoint_id = checkpoint_id_arg(&args)?;
        let branch_name = required_string(&args, "branch_name", 64)?.to_owned();
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        self.set_pending_world_change_reason("fork_branch");
        let result = match gateway.fork_branch(&observed, checkpoint_id, branch_name) {
            Ok(result) => result,
            Err(error) => {
                self.clear_pending_world_change_reason();
                return Err(error);
            }
        };
        let after = gateway.observe_snapshot()?;
        {
            let mut guard = self
                .world
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.meta.world_epoch = result.world_epoch;
        }
        self.sync_events_best_effort();
        let data = json!({
            "fork": fork_result_json(&result),
            "control": {
                "state": sim_state_name(SimState::Paused),
                "tick": after.snapshot.tick,
                "revision": after.snapshot.revision,
            },
        });
        Ok(self.success_envelope(&after.snapshot, data))
    }

    pub(crate) fn tool_get_job(
        &self,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["job_id"])?;
        let job_id = JobId::new(required_u64(&args, "job_id")?);
        let gateway = self.gw();
        let observed = gateway.observe_snapshot()?;
        let job = gateway.get_job(&observed, job_id)?;
        let data = job_status_json(&job);
        Ok(self.success_envelope(&observed.snapshot, data))
    }
}

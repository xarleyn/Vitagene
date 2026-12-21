//! Synchronous adapter core shared by the rmcp server and unit tests.

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};

use rmcp::ErrorData;
use rmcp::model::{CallToolResult, JsonObject, Tool};
use serde_json::{Map, Value, json};
use vitagene_genome_lab::validate_bytes;
use vitagene_protocol::Digest;
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1, SubscriptionId};
use vitagene_protocol::sim_v2_queries::{
    FieldTileRangeV1, GetAnalyticsQueryV1, GetBranchesQueryV1, GetCellVmQueryV1, GetFieldQueryV1,
    GetLineageQueryV1, GetMilestonesQueryV1, GetOrganismQueryV1, GetTraceV2QueryV1,
};

use crate::args::{
    enforce_args_limit, expect_arguments, optional_bool, optional_cell_bounds,
    optional_isa_version, optional_u32_bounded, optional_u64, page_request, reject_unknown,
    required_genome_digest, required_i32, required_u16, required_u64,
};
use crate::error::{AdapterError, ErrorCode};
use crate::events::EventHub;
use crate::formats::{
    capabilities_json, cell_details_json, cell_page_json, disassembly_instruction_json,
    genome_ref_json, snapshot_json, world_summary_json,
};
use crate::governance::{Governance, GovernanceConfig};
use crate::host::WorldGateway;
use crate::lab::{ControlOptions, WorldMeta};
use crate::limits::{
    CLASS_UNTRUSTED_WORLD, DEFAULT_DISASM_LIMIT, DEFAULT_FIELD_PAGE_LIMIT, DEFAULT_PAGE_LIMIT,
    MAX_DISASM_LIMIT, MAX_EMBEDDED_ASM_BYTES, MAX_FIELD_PAGE_LIMIT, MAX_PAGE_LIMIT,
    MAX_RESPONSE_BYTES, MAX_VALIDATION_ISSUES, UNTRUSTED_NOTICE,
};
use crate::resources;
use crate::tools;
use crate::v2_formats::{
    analytics_json, branches_json, cell_vm_json, field_tiles_json, lineage_json, milestones_json,
    organism_json,
};

const RMCP_SDK_VERSION: &str = "3.16.0";
/// Version of the MCP JSON field, independent of the simulation hash domain.
pub(crate) const STATE_HASH_SCHEMA_VERSION: u32 = 1;
const V2_QUERY_DOCS: &str = "docs/protocol/sim-protocol-v2-queries.md#10";
const TRACE_V2_DEPENDENCY: &str = "an existing read-only trace subscription bound to the committed snapshot (SubscribeTrace is a mutating session command and is excluded)";
const CONFIG_SOURCE_NOTE: &str = "Launch metadata describes the initial configuration before offline ticks. Read-only startup supports --scenario, --genome, --assets-dir, --seed and --ticks. Use GetBranches for current host world metadata.";

pub(crate) struct ActiveWorld {
    pub(crate) gateway: Arc<WorldGateway>,
    pub(crate) meta: WorldMeta,
}

pub(crate) struct ControlState {
    pub(crate) auto_approve: bool,
    pub(crate) data_root: PathBuf,
    pub(crate) default_seed: u64,
    pub(crate) default_pre_run_ticks: u64,
    pub(crate) next_world_seq: AtomicU64,
    pub(crate) next_idempotency: AtomicU64,
}

/// Adapter over one in-process active `WorldGateway` (read-only by default;
/// control mode adds mutable lifecycle/intervention tools).
pub struct Adapter {
    pub(crate) route: Option<crate::desktop::Route>,
    pub(crate) world: RwLock<ActiveWorld>,
    pub(crate) control: Option<ControlState>,
    pub(crate) events: EventHub,
    mcp_protocol_versions: Vec<String>,
    governance: Governance,
}

impl Adapter {
    pub fn new(gateway: WorldGateway) -> Self {
        Self::with_config(gateway, GovernanceConfig::default())
            .expect("default governance configuration is valid")
    }

    fn meta_from_gateway(gateway: &WorldGateway) -> WorldMeta {
        let launch = gateway.launch();
        WorldMeta {
            label: launch.founder_genome.clone(),
            source: "launch".to_owned(),
            seed: launch.seed,
            pre_run_ticks: launch.pre_run_ticks,
            world_epoch: gateway.world_epoch(),
            repository_dir: PathBuf::new(),
            control_enabled: launch.control_enabled,
        }
    }

    fn build(
        gateway: WorldGateway,
        meta: WorldMeta,
        config: GovernanceConfig,
        control: Option<ControlState>,
    ) -> Result<Self, String> {
        let governance = Governance::new(config)?;
        let mcp_protocol_versions = rmcp::model::ProtocolVersion::KNOWN_VERSIONS
            .iter()
            .map(|version| version.as_str().to_owned())
            .collect();
        Ok(Self {
            route: None,
            world: RwLock::new(ActiveWorld {
                gateway: Arc::new(gateway),
                meta,
            }),
            control,
            events: EventHub::new(),
            mcp_protocol_versions,
            governance,
        })
    }

    /// Builds a read-only adapter with explicit opt-in governance
    /// configuration (principal/session binding, rate/in-flight limits and
    /// optional sidecar policy/quota enforcement).
    pub fn with_config(gateway: WorldGateway, config: GovernanceConfig) -> Result<Self, String> {
        let meta = Self::meta_from_gateway(&gateway);
        Self::build(gateway, meta, config, None)
    }

    /// Builds a control-mode adapter. `options.enabled` must be true;
    /// `options.auto_approve` additionally enables local-headless automatic
    /// approval for v2 interventions on the active lab world.
    pub fn with_control_config(
        gateway: WorldGateway,
        meta: WorldMeta,
        config: GovernanceConfig,
        options: ControlOptions,
    ) -> Result<Self, String> {
        if !options.enabled {
            return Self::with_config(gateway, config);
        }
        let data_root = options.data_dir.unwrap_or_else(|| {
            std::env::temp_dir().join(format!("vitagene-mcp-lab-{}", std::process::id()))
        });
        std::fs::create_dir_all(&data_root)
            .map_err(|error| format!("failed to create control data root: {error}"))?;
        let mut meta = meta;
        meta.control_enabled = true;
        let control = ControlState {
            auto_approve: options.auto_approve,
            data_root,
            default_seed: options.seed,
            default_pre_run_ticks: options.pre_run_ticks,
            next_world_seq: AtomicU64::new(1),
            next_idempotency: AtomicU64::new(1),
        };
        Self::build(gateway, meta, config, Some(control))
    }

    pub fn control_enabled(&self) -> bool {
        self.control.is_some()
    }

    pub(crate) fn gw(&self) -> Arc<WorldGateway> {
        self.world
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .gateway
            .clone()
    }

    pub(crate) fn meta(&self) -> WorldMeta {
        self.world
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .meta
            .clone()
    }

    /// A reset replaces the host. Never combine a previous host's hash
    /// with the replacement's metadata, even if ticks and revisions match.
    pub(crate) fn meta_for(&self, gateway: &WorldGateway) -> Result<WorldMeta, AdapterError> {
        let world = self
            .world
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !std::ptr::eq(world.gateway.as_ref(), gateway) {
            return Err(AdapterError::stale_snapshot(
                "the active world was replaced while reading state_hash",
            )
            .with_hint("Re-read get_capabilities after reset_world."));
        }
        Ok(world.meta.clone())
    }

    pub fn gateway(&self) -> Arc<WorldGateway> {
        self.gw()
    }

    pub fn tool_definitions(&self) -> Vec<Tool> {
        tools::tool_definitions_for(self.control_enabled())
    }

    pub fn governance_config(&self) -> &GovernanceConfig {
        self.governance.config()
    }

    /// Honest local governance status (no paths/secrets/online claims).
    pub fn governance_status_json(&self) -> Value {
        let gateway = self.gw();
        self.governance.status_json(&gateway)
    }

    /// Handles `tools/call`. Unknown tools are JSON-RPC invalid params; all
    /// domain failures are returned as `isError: true` structured results.
    pub fn call_tool(
        &self,
        name: &str,
        arguments: Option<&JsonObject>,
    ) -> Result<CallToolResult, ErrorData> {
        if !tools::is_known_tool_for(name, self.control_enabled()) {
            return Err(ErrorData::invalid_params(
                format!("tool not found: {name}"),
                None,
            ));
        }
        let result = enforce_args_limit(arguments).and_then(|()| self.invoke_tool(name, arguments));
        Ok(match result {
            Ok(value) => {
                let bytes = match serde_json::to_vec(&value) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return Ok(self.error_result(AdapterError::internal(format!(
                            "failed to serialize tool response: {error}"
                        ))));
                    }
                };
                if bytes.len() > MAX_RESPONSE_BYTES {
                    self.error_result(
                        AdapterError::response_too_large(format!(
                            "serialized tool response is {} bytes, exceeding limit {MAX_RESPONSE_BYTES}",
                            bytes.len()
                        ))
                        .with_hint(
                            "Reduce `limit`/`max_samples`, narrow bounds or field chunk ranges, or paginate with `cursor`.",
                        ),
                    )
                } else if value["ok"] == false {
                    CallToolResult::structured_error(value)
                } else {
                    CallToolResult::structured(value)
                }
            }
            Err(error) => self.error_result(error),
        })
    }

    fn error_result(&self, mut error: AdapterError) -> CallToolResult {
        if self.route.is_none()
            && error.code == ErrorCode::StaleSnapshot
            && error.snapshot.is_none()
            && let Ok(observed) = self.gw().observe_snapshot()
        {
            error = error.with_snapshot(observed.snapshot);
        }
        let world_id = self.route.is_none().then(|| self.gw().world_id_hex());
        CallToolResult::structured_error(error.to_json(world_id.as_deref()))
    }

    /// Dispatches a known read-only tool behind pre-gateway governance. Used
    /// by tools and resources alike.
    pub(crate) fn invoke_tool(
        &self,
        name: &str,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        let gateway = self.gw();
        self.governance.run(&gateway, name, || {
            if let Some(route) = &self.route {
                return route.invoke(name, arguments, || {
                    self.dispatch_tool(&gateway, name, arguments)
                });
            }
            self.dispatch_tool(&gateway, name, arguments)
        })
    }

    fn dispatch_tool(
        &self,
        gateway: &WorldGateway,
        name: &str,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        match name {
            "get_capabilities" => self.tool_get_capabilities(gateway, arguments),
            "get_world_summary" => self.tool_get_world_summary(gateway, arguments),
            "get_cell" => self.tool_get_cell(arguments),
            "get_cells" => self.tool_get_cells(arguments),
            "get_genome" => self.tool_get_genome(arguments),
            "disassemble_genome" => self.tool_disassemble_genome(arguments),
            "get_cell_vm" => self.tool_get_cell_vm(arguments),
            "get_field" => self.tool_get_field(arguments),
            "get_organism" => self.tool_get_organism(arguments),
            "get_lineage" => self.tool_get_lineage(arguments),
            "get_analytics" => self.tool_get_analytics(arguments),
            "get_milestones" => self.tool_get_milestones(arguments),
            "get_branches" => self.tool_get_branches(arguments),
            "get_trace_v2" => self.tool_get_trace_v2(arguments),
            "reset_world" if self.control.is_some() => self.tool_reset_world(arguments),
            "step_world" if self.control.is_some() => self.tool_step_world(arguments),
            "play_world" if self.control.is_some() => self.tool_play_world(arguments),
            "pause_world" if self.control.is_some() => self.tool_pause_world(arguments),
            "set_speed" if self.control.is_some() => self.tool_set_speed(arguments),
            "get_state_hash" if self.control.is_some() => {
                self.tool_get_state_hash(gateway, arguments)
            }
            "assemble_genome" if self.control.is_some() => self.tool_assemble_genome(arguments),
            "inject_genome" if self.control.is_some() => self.tool_inject_genome(arguments),
            "replace_genome_reset_vm" if self.control.is_some() => {
                self.tool_replace_genome_reset_vm(arguments)
            }
            "edit_environment" if self.control.is_some() => self.tool_edit_environment(arguments),
            "save_checkpoint" if self.control.is_some() => self.tool_save_checkpoint(arguments),
            "list_checkpoints" if self.control.is_some() => self.tool_list_checkpoints(arguments),
            "get_checkpoint" if self.control.is_some() => self.tool_get_checkpoint(arguments),
            "restore_checkpoint" if self.control.is_some() => {
                self.tool_restore_checkpoint(arguments)
            }
            "fork_branch" if self.control.is_some() => self.tool_fork_branch(arguments),
            "get_job" if self.control.is_some() => self.tool_get_job(arguments),
            "subscribe_events" if self.control.is_some() => self.tool_subscribe_events(arguments),
            "list_event_subscriptions" if self.control.is_some() => {
                self.tool_list_event_subscriptions(arguments)
            }
            "unsubscribe_events" if self.control.is_some() => {
                self.tool_unsubscribe_events(arguments)
            }
            "poll_events" if self.control.is_some() => self.tool_poll_events(arguments),
            "wait_events" if self.control.is_some() => self.tool_wait_events(arguments),
            _ => Err(AdapterError::invalid_argument(format!(
                "unknown tool `{name}`"
            ))),
        }
    }

    pub(crate) fn success_envelope(&self, snapshot: &SnapshotRefV1, data: Value) -> Value {
        Self::success_envelope_for(&self.gw(), snapshot, data)
    }

    pub(crate) fn success_envelope_for(
        gateway: &WorldGateway,
        snapshot: &SnapshotRefV1,
        data: Value,
    ) -> Value {
        json!({
            "ok": true,
            "data_classification": CLASS_UNTRUSTED_WORLD,
            "notice": UNTRUSTED_NOTICE,
            "world_id": gateway.world_id_hex(),
            "snapshot": snapshot_json(snapshot),
            "data": data,
        })
    }

    pub(crate) fn check_expected_snapshot(
        &self,
        args: &Map<String, Value>,
        snapshot: &SnapshotRefV1,
    ) -> Result<(), AdapterError> {
        if let Some(expected_tick) = optional_u64(args, "snapshot_tick")?
            && expected_tick != snapshot.tick
        {
            return Err(AdapterError::stale_snapshot(format!(
                "expected snapshot tick {expected_tick} does not match current tick {}",
                snapshot.tick
            ))
            .with_hint(
                "Re-read get_capabilities/get_world_summary for the current snapshot_tick/snapshot_revision, discard stale cursors and retry.",
            )
            .with_snapshot(snapshot.clone()));
        }
        if let Some(expected_revision) = optional_u64(args, "snapshot_revision")?
            && expected_revision != snapshot.revision
        {
            return Err(AdapterError::stale_snapshot(format!(
                "expected snapshot revision {expected_revision} does not match current revision {}",
                snapshot.revision
            ))
            .with_hint(
                "Re-read get_capabilities/get_world_summary for the current snapshot_tick/snapshot_revision, discard stale cursors and retry.",
            )
            .with_snapshot(snapshot.clone()));
        }
        Ok(())
    }

    /// A moving world can invalidate a read. Do not silently mix snapshot
    /// metadata and a digest from another tick or branch.
    pub(crate) fn state_hash_field(result: Result<Digest, AdapterError>) -> Value {
        match result {
            Ok(hash) => json!({
                "schema_version": STATE_HASH_SCHEMA_VERSION,
                "available": true,
                "state_hash": hash.to_hex(),
            }),
            Err(error) => json!({
                "schema_version": STATE_HASH_SCHEMA_VERSION,
                "available": false,
                "reason": error.message,
            }),
        }
    }

    fn observed_hash(
        gateway: &WorldGateway,
        observed: &crate::host::ObservedSnapshot,
    ) -> Result<Value, AdapterError> {
        if gateway.tap.is_some() {
            return Ok(
                json!({"schema_version": STATE_HASH_SCHEMA_VERSION, "available": false,
                "reason": "Live desktop. Pause and request get_state_hash for a stable comparison."}),
            );
        }
        match gateway.state_hash_at(observed) {
            Err(error) if error.code == ErrorCode::StaleSnapshot => Err(error),
            result => Ok(Self::state_hash_field(result)),
        }
    }

    fn tool_get_capabilities(
        &self,
        gateway: &WorldGateway,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["expected_schema_hash"])?;
        let expected = args
            .get("expected_schema_hash")
            .map(|value| {
                value.as_str().filter(|hex| {
                    hex.len() == Digest::LEN * 2
                        && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }).ok_or_else(|| AdapterError::invalid_argument(
                    "expected_schema_hash must contain exactly 64 lowercase hexadecimal characters",
                ))
            })
            .transpose()?;
        let observed = gateway.observe_snapshot()?;
        let control_enabled = self.control.is_some();
        let auto_approve = self
            .control
            .as_ref()
            .is_some_and(|control| control.auto_approve);
        let state_hash = Self::observed_hash(gateway, &observed)?;
        let meta = self.meta_for(gateway)?;
        let control = json!({
            "enabled": control_enabled,
            "read_only": !control_enabled,
            "auto_approve": auto_approve,
            "world_label": meta.label,
            "world_source": meta.source,
            "world_epoch": observed.snapshot.world_epoch,
            "ticks_advance_via_mcp": control_enabled,
        });
        let mut adapter_json = json!({
            "name": "vitagene-mcp",
            "version": env!("CARGO_PKG_VERSION"),
            "build": crate::build_info::build_info(control_enabled, expected),
            "transport": "stdio",
            "topology": if gateway.tap.is_some() { "local_desktop_simhost" } else { "local_headless_in_process_simhost" },
            "read_only": !control_enabled,
            "mcp_sdk": {
                "name": "rmcp",
                "version": RMCP_SDK_VERSION,
            },
            "mcp_protocol_versions": self.mcp_protocol_versions,
            "launch": gateway.launch().to_json(),
            "limits": crate::limits::limits_json(),
            "tools": tools::tool_names_for(control_enabled),
            "tool_availability": tools::tool_availability_json_for(control_enabled),
            "v2_queries": tools::v2_queries_json(),
            "unsupported_queries": tools::unsupported_queries_json(),
            "resources": resources::resource_uris(),
            "unavailable_views": tools::unavailable_views_json(),
            "governance": self.governance.status_json(gateway),
            "control": control,
        });
        if let Some(tap) = &gateway.tap {
            tap.confirm(&observed.snapshot);
            if let Some(names) = adapter_json["tools"].as_array_mut() {
                names.retain(|name| name.as_str().is_some_and(crate::desktop::allowed));
            }
            if let Some(entries) = adapter_json["tool_availability"].as_array_mut() {
                entries.retain(|entry| entry["tool"].as_str().is_some_and(crate::desktop::allowed));
            }
        }
        if control_enabled && let Value::Object(map) = &mut adapter_json {
            map.insert(
                "events".to_owned(),
                crate::events::events_capabilities_json(),
            );
        }
        let data = json!({
            "adapter": adapter_json,
            "gateway": {
                "protocol": "Simulation Gateway v1 + v2.1 read-only queries",
                "world_id": gateway.world_id_hex(),
                "branch_id": observed.snapshot.branch_id.to_hex(),
                "world_epoch": observed.snapshot.world_epoch,
                "capabilities": capabilities_json(&observed.capabilities),
            },
            "state_hash": state_hash,
            "config_source": CONFIG_SOURCE_NOTE,
        });
        Ok(Self::success_envelope_for(
            gateway,
            &observed.snapshot,
            data,
        ))
    }

    fn tool_get_world_summary(
        &self,
        gateway: &WorldGateway,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["snapshot_tick", "snapshot_revision"])?;
        let (observed, summary) = if gateway.tap.is_some() && args.is_empty() {
            gateway.latest_summary()?
        } else {
            let observed = gateway.observe_snapshot()?;
            self.check_expected_snapshot(&args, &observed.snapshot)?;
            let summary = gateway.get_world_summary(&observed)?;
            (observed, summary)
        };
        let mut data = world_summary_json(&summary);
        let state_hash = Self::observed_hash(gateway, &observed)?;
        let meta = self.meta_for(gateway)?;
        if let Value::Object(map) = &mut data {
            map.insert("launch".to_owned(), gateway.launch().to_json());
            map.insert("state_hash".to_owned(), state_hash);
            map.insert(
                "world_meta".to_owned(),
                json!({
                    "label": meta.label,
                    "source": meta.source,
                    "seed": meta.seed,
                    "pre_run_ticks": meta.pre_run_ticks,
                    "world_epoch": summary.snapshot.world_epoch,
                    "control_enabled": meta.control_enabled,
                }),
            );
            map.insert(
                "config_source".to_owned(),
                Value::String(CONFIG_SOURCE_NOTE.to_owned()),
            );
        }
        if let Some(tap) = &gateway.tap {
            tap.confirm(&summary.snapshot);
        }
        Ok(Self::success_envelope_for(gateway, &summary.snapshot, data))
    }

    fn tool_get_cell(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["cell_id", "snapshot_tick", "snapshot_revision"])?;
        let cell_id = required_u64(&args, "cell_id")?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let cell = self.gw().get_cell(&observed, cell_id)?;
        let data = cell_details_json(&cell);
        Ok(self.success_envelope(&cell.snapshot, data))
    }

    fn tool_get_cells(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "bounds",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let bounds = optional_cell_bounds(&args)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let result = self.gw().get_cells(&observed, bounds, page)?;
        let data = cell_page_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn genome_reference(&self, args: &Map<String, Value>) -> Result<GenomeRefV1, AdapterError> {
        let digest: Digest = required_genome_digest(args)?;
        let isa_version = optional_isa_version(args)?;
        Ok(GenomeRefV1::new(isa_version, digest))
    }

    fn tool_get_genome(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "genome_digest",
                "isa_version",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let genome_ref = self.genome_reference(&args)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let result = self.gw().get_genome(&observed, genome_ref)?;
        let report = validate_bytes(&result.genome_bytes);
        let validation = validation_json(&report);

        let (assembly, omitted_reason) = match vitagene_genome_lab::disassemble_bytes(
            &result.genome_bytes,
        ) {
            Ok(text) if text.len() <= MAX_EMBEDDED_ASM_BYTES => (Some(text), None),
            Ok(text) => (
                None,
                Some(format!(
                    "assembly text is {} bytes, exceeding embedded limit {MAX_EMBEDDED_ASM_BYTES}; use disassemble_genome or vitagene://genome/{{id}}/disasm with offset/limit",
                    text.len()
                )),
            ),
            Err(error) => (
                None,
                Some(format!(
                    "genome bytes could not be decoded for assembly: {error}"
                )),
            ),
        };

        let data = json!({
            "genome": genome_ref_json(&result.genome),
            "byte_length": result.genome_bytes.len(),
            "validation": validation,
            "assembly_available": assembly.is_some(),
            "assembly": match assembly {
                Some(text) => Value::String(text),
                None => Value::Null,
            },
            "assembly_omitted_reason": match omitted_reason {
                Some(reason) => Value::String(reason),
                None => Value::Null,
            },
        });
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    fn disassembly_page(
        &self,
        genome_ref: GenomeRefV1,
        offset: u64,
        limit: u32,
    ) -> Result<Value, AdapterError> {
        let observed = self.gw().observe_snapshot()?;
        let result = self.gw().disassemble_genome(&observed, genome_ref)?;
        let total = result.instructions.len();
        let offset_usize = usize::try_from(offset).map_err(|_| {
            AdapterError::invalid_argument(
                "argument `offset` is too large for this host".to_owned(),
            )
        })?;
        let limit_usize = limit as usize;
        let page: Vec<Value> = result
            .instructions
            .iter()
            .skip(offset_usize)
            .take(limit_usize)
            .map(disassembly_instruction_json)
            .collect();
        let consumed = offset_usize.saturating_add(page.len());
        let next_offset = if consumed < total {
            Some(consumed as u64)
        } else {
            None
        };
        let data = json!({
            "genome": genome_ref_json(&result.genome),
            "total_instructions": total,
            "offset": offset,
            "limit": limit,
            "returned": page.len(),
            "next_offset": match next_offset {
                Some(next) => json!(next),
                None => Value::Null,
            },
            "instructions": page,
        });
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    fn tool_disassemble_genome(
        &self,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "genome_digest",
                "isa_version",
                "offset",
                "limit",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let genome_ref = self.genome_reference(&args)?;
        let offset = optional_u64(&args, "offset")?.unwrap_or(0);
        let limit =
            optional_u32_bounded(&args, "limit", DEFAULT_DISASM_LIMIT, 1, MAX_DISASM_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        self.disassembly_page(genome_ref, offset, limit)
    }

    fn protocol_validation_error(view: &str, error: impl std::fmt::Display) -> AdapterError {
        AdapterError::invalid_argument(format!("invalid {view} query arguments: {error}"))
    }

    fn tool_get_cell_vm(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["cell_id", "snapshot_tick", "snapshot_revision"])?;
        let cell_id = required_u64(&args, "cell_id")?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetCellVmQueryV1 {
            snapshot: observed.snapshot.clone(),
            cell_id,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("cell_vm", error))?;
        let view = self.gw().get_cell_vm(&observed, query)?;
        let data = cell_vm_json(&view);
        Ok(self.success_envelope(&view.snapshot, data))
    }

    fn tool_get_field(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "field_id",
                "layer",
                "min_chunk_x",
                "min_chunk_y",
                "max_chunk_x",
                "max_chunk_y",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let field_id = required_u16(&args, "field_id")?;
        let layer = required_u16(&args, "layer")?;
        let min_chunk_x = required_i32(&args, "min_chunk_x")?;
        let min_chunk_y = required_i32(&args, "min_chunk_y")?;
        let max_chunk_x = required_i32(&args, "max_chunk_x")?;
        let max_chunk_y = required_i32(&args, "max_chunk_y")?;
        let page = page_request(&args, DEFAULT_FIELD_PAGE_LIMIT, MAX_FIELD_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetFieldQueryV1 {
            snapshot: observed.snapshot.clone(),
            range: FieldTileRangeV1 {
                field_id,
                layer,
                min_chunk_x,
                min_chunk_y,
                max_chunk_x,
                max_chunk_y,
            },
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("field", error))?;
        let result = self.gw().get_field(&observed, query)?;
        let data = field_tiles_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn tool_get_organism(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "anchor_cell_id",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let anchor_cell_id = required_u64(&args, "anchor_cell_id")?;
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetOrganismQueryV1 {
            snapshot: observed.snapshot.clone(),
            anchor_cell_id,
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("organism", error))?;
        let result = self.gw().get_organism(&observed, query)?;
        let data = organism_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn tool_get_lineage(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "start_lineage_id",
                "include_events",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let start_lineage_id = optional_u64(&args, "start_lineage_id")?;
        let include_events = optional_bool(&args, "include_events")?.unwrap_or(false);
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetLineageQueryV1 {
            snapshot: observed.snapshot.clone(),
            start_lineage_id,
            include_events,
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("lineage", error))?;
        let result = self.gw().get_lineage(&observed, query)?;
        let data = lineage_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn tool_get_analytics(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "from_tick",
                "to_tick",
                "max_samples",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let from_tick = required_u64(&args, "from_tick")?;
        let to_tick = required_u64(&args, "to_tick")?;
        let max_samples_raw = required_u64(&args, "max_samples")?;
        let max_samples = u32::try_from(max_samples_raw).map_err(|_| {
            AdapterError::invalid_argument(
                "argument `max_samples` is outside the unsigned 32-bit integer range".to_owned(),
            )
        })?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetAnalyticsQueryV1 {
            snapshot: observed.snapshot.clone(),
            from_tick,
            to_tick,
            max_samples,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("analytics", error))?;
        let result = self.gw().get_analytics(&observed, query)?;
        let data = analytics_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn tool_get_milestones(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "include_detector_state",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let include_detector_state =
            optional_bool(&args, "include_detector_state")?.unwrap_or(false);
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetMilestonesQueryV1 {
            snapshot: observed.snapshot.clone(),
            include_detector_state,
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("milestones", error))?;
        let result = self.gw().get_milestones(&observed, query)?;
        let data = milestones_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn tool_get_branches(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &["limit", "cursor", "snapshot_tick", "snapshot_revision"],
        )?;
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetBranchesQueryV1 {
            snapshot: observed.snapshot.clone(),
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("branches", error))?;
        let result = self.gw().get_branches(&observed, query)?;
        let data = branches_json(&result);
        Ok(self.success_envelope(&result.snapshot, data))
    }

    fn unavailable_trace_v2(&self, snapshot: &SnapshotRefV1) -> AdapterError {
        AdapterError::unavailable(
            format!(
                "GetTraceV2 is unavailable: no read-only trace source is available. {}",
                tools::TRACE_V2_UNAVAILABLE_REASON
            ),
            "trace_v2",
            "0x4008",
            TRACE_V2_DEPENDENCY,
            V2_QUERY_DOCS,
        )
        .with_hint(
            "Trace observation requires a trace subscription created outside the read-only adapter; no subscription or breakpoint command is exposed.",
        )
        .with_snapshot(snapshot.clone())
    }

    fn tool_get_trace_v2(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(
            &args,
            &[
                "subscription_id",
                "limit",
                "cursor",
                "snapshot_tick",
                "snapshot_revision",
            ],
        )?;
        let subscription_id = SubscriptionId::new(required_u64(&args, "subscription_id")?);
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gw().observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetTraceV2QueryV1 {
            snapshot: observed.snapshot.clone(),
            subscription_id,
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("trace_v2", error))?;
        Err(self.unavailable_trace_v2(&observed.snapshot))
    }
}

pub(crate) fn validation_json(report: &vitagene_genome_lab::ValidationReport) -> Value {
    let stats = report.stats.as_ref().map(|stats| {
        json!({
            "gene_count": stats.gene_count,
            "instruction_count": stats.instruction_count,
            "constant_count": stats.constant_count,
            "noncoding_bytes": stats.noncoding_bytes,
            "founder_sized": stats.founder_sized,
        })
    });
    let digest = report
        .digest
        .map(|digest| crate::formats::hex_encode(&digest));
    let issues_json = |issues: &[vitagene_genome_lab::ValidationIssue]| -> Vec<Value> {
        issues
            .iter()
            .take(MAX_VALIDATION_ISSUES)
            .map(|issue| {
                json!({
                    "category": format!("{:?}", issue.category),
                    "severity": format!("{:?}", issue.severity),
                    "message": issue.message,
                })
            })
            .collect()
    };
    json!({
        "valid": report.is_valid(),
        "digest": match digest {
            Some(value) => Value::String(value),
            None => Value::Null,
        },
        "stats": match stats {
            Some(value) => value,
            None => Value::Null,
        },
        "error_count": report.errors.len(),
        "warning_count": report.warnings.len(),
        "errors": issues_json(&report.errors),
        "warnings": issues_json(&report.warnings),
        "issues_truncated": report.errors.len() > MAX_VALIDATION_ISSUES
            || report.warnings.len() > MAX_VALIDATION_ISSUES,
    })
}

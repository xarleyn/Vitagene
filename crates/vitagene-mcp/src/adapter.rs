//! Synchronous adapter core shared by the rmcp server and unit tests.

use rmcp::ErrorData;
use rmcp::model::{CallToolResult, JsonObject};
use serde_json::{Map, Value, json};
use vitagene_genome_lab::validate_bytes;
use vitagene_protocol::Digest;
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    FieldTileRangeV1, GetAnalyticsQueryV1, GetFieldQueryV1, GetLineageQueryV1, GetMilestonesQueryV1,
};

use crate::args::{
    enforce_args_limit, expect_arguments, optional_bool, optional_cell_bounds,
    optional_isa_version, optional_u32_bounded, optional_u64, page_request, reject_unknown,
    required_genome_digest, required_i32, required_u16, required_u64,
};
use crate::error::{AdapterError, ErrorCode};
use crate::formats::{
    capabilities_json, cell_details_json, cell_page_json, disassembly_instruction_json,
    genome_ref_json, snapshot_json, world_summary_json,
};
use crate::host::WorldGateway;
use crate::limits::{
    CLASS_UNTRUSTED_WORLD, DEFAULT_DISASM_LIMIT, DEFAULT_PAGE_LIMIT, MAX_DISASM_LIMIT,
    MAX_EMBEDDED_ASM_BYTES, MAX_PAGE_LIMIT, MAX_RESPONSE_BYTES, MAX_VALIDATION_ISSUES,
    UNTRUSTED_NOTICE,
};
use crate::resources;
use crate::tools::{self, TOOL_NAMES};

const RMCP_SDK_VERSION: &str = "3.16.0";
pub(crate) const STATE_HASH_UNAVAILABLE_REASON: &str =
    "Simulation Gateway v1 GetCapabilities/GetWorldSummary DTOs do not expose state_hash.";
const V2_QUERY_DEPENDENCY: &str =
    "vitagene-scheduler SimHost execution of Simulation Gateway v2.1 read-only queries";
const V2_QUERY_DOCS: &str = "docs/protocol/sim-protocol-v2-queries.md#10";
const CONFIG_SOURCE_NOTE: &str = "Adapter launch configuration captured at startup (deterministic default with optional --seed/--ticks); Simulation Gateway v1 GetWorldSummary has no ruleset/seed DTO fields.";

/// Read-only adapter over one in-process `WorldGateway`.
pub struct Adapter {
    gateway: WorldGateway,
    mcp_protocol_versions: Vec<String>,
}

impl Adapter {
    pub fn new(gateway: WorldGateway) -> Self {
        let mcp_protocol_versions = rmcp::model::ProtocolVersion::KNOWN_VERSIONS
            .iter()
            .map(|version| version.as_str().to_owned())
            .collect();
        Self {
            gateway,
            mcp_protocol_versions,
        }
    }

    pub fn gateway(&self) -> &WorldGateway {
        &self.gateway
    }

    /// Handles `tools/call`. Unknown tools are JSON-RPC invalid params; all
    /// domain failures are returned as `isError: true` structured results.
    pub fn call_tool(
        &self,
        name: &str,
        arguments: Option<&JsonObject>,
    ) -> Result<CallToolResult, ErrorData> {
        if !tools::is_known_tool(name) {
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
                        .with_hint("Reduce `limit`, narrow bounds, or use disassemble_genome pagination."),
                    )
                } else {
                    CallToolResult::structured(value)
                }
            }
            Err(error) => self.error_result(error),
        })
    }

    fn error_result(&self, mut error: AdapterError) -> CallToolResult {
        if error.code == ErrorCode::StaleSnapshot
            && error.snapshot.is_none()
            && let Ok(observed) = self.gateway.observe_snapshot()
        {
            error = error.with_snapshot(observed.snapshot);
        }
        let world_id = self.gateway.world_id_hex();
        CallToolResult::structured_error(error.to_json(Some(&world_id)))
    }

    /// Dispatches a known read-only tool and returns its success envelope or a
    /// domain error. Used by tools and resources alike.
    pub(crate) fn invoke_tool(
        &self,
        name: &str,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        match name {
            "get_capabilities" => self.tool_get_capabilities(arguments),
            "get_world_summary" => self.tool_get_world_summary(arguments),
            "get_cell" => self.tool_get_cell(arguments),
            "get_cells" => self.tool_get_cells(arguments),
            "get_genome" => self.tool_get_genome(arguments),
            "disassemble_genome" => self.tool_disassemble_genome(arguments),
            "get_analytics" => self.tool_get_analytics(arguments),
            "get_lineage" => self.tool_get_lineage(arguments),
            "get_milestones" => self.tool_get_milestones(arguments),
            "get_field" => self.tool_get_field(arguments),
            _ => Err(AdapterError::invalid_argument(format!(
                "unknown tool `{name}`"
            ))),
        }
    }

    fn success_envelope(&self, snapshot: &SnapshotRefV1, data: Value) -> Value {
        json!({
            "ok": true,
            "data_classification": CLASS_UNTRUSTED_WORLD,
            "notice": UNTRUSTED_NOTICE,
            "world_id": self.gateway.world_id_hex(),
            "snapshot": snapshot_json(snapshot),
            "data": data,
        })
    }

    fn check_expected_snapshot(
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
                "Re-read get_capabilities/get_world_summary for the current snapshot_tick/snapshot_revision and retry.",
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
                "Re-read get_capabilities/get_world_summary for the current snapshot_tick/snapshot_revision and retry.",
            )
            .with_snapshot(snapshot.clone()));
        }
        Ok(())
    }

    fn tool_get_capabilities(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &[])?;
        let observed = self.gateway.observe_snapshot()?;
        let data = json!({
            "adapter": {
                "name": "vitagene-mcp",
                "version": env!("CARGO_PKG_VERSION"),
                "transport": "stdio",
                "topology": "local_headless_in_process_simhost",
                "read_only": true,
                "mcp_sdk": {
                    "name": "rmcp",
                    "version": RMCP_SDK_VERSION,
                },
                "mcp_protocol_versions": self.mcp_protocol_versions,
                "launch": self.gateway.launch().to_json(),
                "limits": crate::limits::limits_json(),
                "tools": TOOL_NAMES,
                "resources": resources::resource_uris(),
                "unavailable_views": tools::unavailable_views_json(),
            },
            "gateway": {
                "protocol": "Simulation Gateway v1",
                "world_id": self.gateway.world_id_hex(),
                "branch_id": self.gateway.branch_id().to_hex(),
                "world_epoch": self.gateway.world_epoch(),
                "capabilities": capabilities_json(&observed.capabilities),
            },
            "state_hash": {
                "available": false,
                "reason": STATE_HASH_UNAVAILABLE_REASON,
            },
            "config_source": CONFIG_SOURCE_NOTE,
        });
        Ok(self.success_envelope(&observed.snapshot, data))
    }

    fn tool_get_world_summary(
        &self,
        arguments: Option<&JsonObject>,
    ) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["snapshot_tick", "snapshot_revision"])?;
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let summary = self.gateway.get_world_summary(&observed)?;
        let mut data = world_summary_json(&summary);
        if let Value::Object(map) = &mut data {
            map.insert("launch".to_owned(), self.gateway.launch().to_json());
            map.insert(
                "state_hash".to_owned(),
                json!({
                    "available": false,
                    "reason": STATE_HASH_UNAVAILABLE_REASON,
                }),
            );
            map.insert(
                "config_source".to_owned(),
                Value::String(CONFIG_SOURCE_NOTE.to_owned()),
            );
        }
        Ok(self.success_envelope(&summary.snapshot, data))
    }

    fn tool_get_cell(&self, arguments: Option<&JsonObject>) -> Result<Value, AdapterError> {
        let args = expect_arguments(arguments)?;
        reject_unknown(&args, &["cell_id", "snapshot_tick", "snapshot_revision"])?;
        let cell_id = required_u64(&args, "cell_id")?;
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let cell = self.gateway.get_cell(&observed, cell_id)?;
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
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let result = self.gateway.get_cells(&observed, bounds, page)?;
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
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let result = self.gateway.get_genome(&observed, genome_ref)?;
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
        let observed = self.gateway.observe_snapshot()?;
        let result = self.gateway.disassemble_genome(&observed, genome_ref)?;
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
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        self.disassembly_page(genome_ref, offset, limit)
    }

    fn unavailable_view(
        &self,
        view: &str,
        query_id: &str,
        snapshot: &SnapshotRefV1,
    ) -> AdapterError {
        let message = format!(
            "{view} is unavailable: the read-only protocol v2.1 DTO/codec exists in vitagene-protocol::sim_v2_queries, but host execution in vitagene-scheduler/SimHost is deferred."
        );
        AdapterError::unavailable(message, view, query_id, V2_QUERY_DEPENDENCY, V2_QUERY_DOCS)
            .with_snapshot(snapshot.clone())
    }

    fn protocol_validation_error(view: &str, error: impl std::fmt::Display) -> AdapterError {
        AdapterError::invalid_argument(format!("invalid {view} query arguments: {error}"))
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
        let observed = self.gateway.observe_snapshot()?;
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
        Err(self.unavailable_view("analytics", "0x4005", &observed.snapshot))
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
        let observed = self.gateway.observe_snapshot()?;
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
        Err(self.unavailable_view("lineage", "0x4004", &observed.snapshot))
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
        let observed = self.gateway.observe_snapshot()?;
        self.check_expected_snapshot(&args, &observed.snapshot)?;
        let query = GetMilestonesQueryV1 {
            snapshot: observed.snapshot.clone(),
            include_detector_state,
            page,
        };
        query
            .validate()
            .map_err(|error| Self::protocol_validation_error("milestones", error))?;
        Err(self.unavailable_view("milestones", "0x4006", &observed.snapshot))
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
        let page = page_request(&args, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT)?;
        let observed = self.gateway.observe_snapshot()?;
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
        Err(self.unavailable_view("field", "0x4002", &observed.snapshot))
    }
}

fn validation_json(report: &vitagene_genome_lab::ValidationReport) -> Value {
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

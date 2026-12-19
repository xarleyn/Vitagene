//! MCP resources: static ISA/schema views and a genome disassembly template.

use rmcp::model::{Resource, ResourceTemplate};
use serde_json::{Map, Value, json};
use vitagene_genevm::{
    DEFAULT_INSTRUCTIONS_PER_TICK, DEFAULT_MAX_ACTIONS_PER_TICK, DEFAULT_TRACE_CAPACITY, U_RAW,
    VmConfig, default_opcode_cost_u,
};
use vitagene_genome::isa::{IMM14_MASK, OPCODE_MASK, REG_MASK};
use vitagene_genome::{
    Channel, FOUNDER_MAX_INSTRUCTIONS, FOUNDER_MIN_INSTRUCTIONS, IMM14_MAX, IMM14_MIN, ISA_VERSION,
    MAX_CONSTANTS, MAX_GENE_NAME_LEN, MAX_GENES, MAX_GENOME_BYTES, MAX_INSTRUCTIONS,
    MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, MEMORY_BYTES, MEMORY_WORDS, OPCODE_COUNT,
    OPCODE_DESCRIPTORS, OpcodeCategory, Q16_FRACTIONAL_BITS, Q16_ONE, REGISTER_COUNT, ScanChannel,
};
use vitagene_protocol::Digest;

use crate::adapter::{Adapter, STATE_HASH_UNAVAILABLE_REASON};
use crate::error::AdapterError;
use crate::limits::{
    CLASS_STATIC_METADATA, CLASS_UNTRUSTED_WORLD, DEFAULT_DISASM_LIMIT, MAX_DISASM_LIMIT,
    UNTRUSTED_NOTICE,
};
use crate::tools::{
    CONTROL_TOOL_NAMES, EXCLUDED_MUTATING_COMMANDS, TRACE_V2_UNAVAILABLE_REASON,
    unavailable_views_json, unsupported_queries_json,
};

pub const URI_ISA_V1: &str = "vitagene://isa/v1";
pub const URI_WORLD_SUMMARY: &str = "vitagene://world/summary";
pub const URI_SCHEMAS_TOOLS: &str = "vitagene://schemas/tools";
pub const URI_SCHEMAS_RESOURCES: &str = "vitagene://schemas/resources";
pub const URI_SCHEMAS_LIMITATIONS: &str = "vitagene://schemas/limitations";
pub const URI_GENOME_DISASM_TEMPLATE: &str = "vitagene://genome/{id}/disasm{?offset,limit}";

/// Maximum URI length accepted by `resources/read`.
pub const MAX_RESOURCE_URI_CHARS: usize = 2048;

/// Static resource URI list reported by `get_capabilities`.
pub fn resource_uris() -> Vec<&'static str> {
    vec![
        URI_ISA_V1,
        URI_WORLD_SUMMARY,
        URI_SCHEMAS_TOOLS,
        URI_SCHEMAS_RESOURCES,
        URI_SCHEMAS_LIMITATIONS,
        URI_GENOME_DISASM_TEMPLATE,
    ]
}

/// Concrete resources listed by `resources/list` in deterministic order.
pub fn resource_definitions() -> Vec<Resource> {
    vec![
        Resource::new(URI_ISA_V1, "isa-v1")
            .with_title("Vitagene ISA v1")
            .with_description(
                "ISA v1 instruction table, 45 opcode descriptors and default GeneVM cost/budget configuration generated from vitagene-genome and vitagene-genevm APIs.",
            )
            .with_mime_type("application/json"),
        Resource::new(URI_WORLD_SUMMARY, "world-summary")
            .with_title("World summary")
            .with_description(
                "Committed world summary and deterministic launch configuration bound to the current snapshot, read through Simulation Gateway v1 GetWorldSummary; world ruleset/seed metadata is available via the get_branches tool (v2.1 GetBranches).",
            )
            .with_mime_type("application/json"),
        Resource::new(URI_SCHEMAS_TOOLS, "tool-schemas")
            .with_title("Tool schemas")
            .with_description(
                "Read-only tool names, descriptions, annotations and JSON input schemas.",
            )
            .with_mime_type("application/json"),
        Resource::new(URI_SCHEMAS_RESOURCES, "resource-schemas")
            .with_title("Resource catalog")
            .with_description("Resource URIs, templates and their descriptions.")
            .with_mime_type("application/json"),
        Resource::new(URI_SCHEMAS_LIMITATIONS, "limitations")
            .with_title("Adapter limitations")
            .with_description(
                "Honest list of unavailable views, excluded mutating commands, adapter limits and read-only lifecycle.",
            )
            .with_mime_type("application/json"),
    ]
}

/// Resource templates listed by `resources/templates/list`.
pub fn resource_templates() -> Vec<ResourceTemplate> {
    vec![
        ResourceTemplate::new(URI_GENOME_DISASM_TEMPLATE, "genome-disasm")
            .with_title("Genome disassembly page")
            .with_description(
                "Disassembly of an interned genome by 64-character hex digest (ISA v1); supports ?offset=<u64>&limit=<1..512>. Returns a JSON page with next_offset.",
            )
            .with_mime_type("application/json"),
    ]
}

fn category_name(category: OpcodeCategory) -> &'static str {
    match category {
        OpcodeCategory::Arithmetic => "Arithmetic",
        OpcodeCategory::Logic => "Logic",
        OpcodeCategory::Control => "Control",
        OpcodeCategory::Memory => "Memory",
        OpcodeCategory::Perception => "Perception",
        OpcodeCategory::Movement => "Movement",
        OpcodeCategory::Metabolism => "Metabolism",
        OpcodeCategory::Signal => "Signal",
        OpcodeCategory::Cooperation => "Cooperation",
        OpcodeCategory::Reproduction => "Reproduction",
        OpcodeCategory::Regulation => "Regulation",
        OpcodeCategory::Defense => "Defense",
        OpcodeCategory::Attack => "Attack",
        OpcodeCategory::Genetics => "Genetics",
    }
}

fn isa_v1_json() -> Value {
    let opcodes: Vec<Value> = OPCODE_DESCRIPTORS
        .iter()
        .map(|descriptor| {
            json!({
                "opcode": descriptor.opcode.as_u8(),
                "mnemonic": descriptor.mnemonic,
                "category": category_name(descriptor.category),
                "operands": descriptor.operands,
                "encoding": descriptor.encoding,
                "description": descriptor.description,
                "flags": descriptor.flags.name(),
                "memory": descriptor.memory.name(),
                "control_flow": descriptor.control_flow.name(),
                "can_fault": descriptor.can_fault(),
                "reads_flags": descriptor.reads_flags(),
                "writes_flags": descriptor.writes_flags(),
                "default_cost_u": default_opcode_cost_u(descriptor.opcode),
            })
        })
        .collect();

    let channels: Vec<Value> = Channel::ALL
        .iter()
        .map(|channel| json!({"index": channel.as_u8(), "name": channel.name()}))
        .collect();
    let scan_channels: Vec<Value> = ScanChannel::ALL
        .iter()
        .map(|channel| json!({"index": channel.as_u8(), "name": channel.name()}))
        .collect();
    let vm = VmConfig::default();

    json!({
        "data_classification": CLASS_STATIC_METADATA,
        "notice": UNTRUSTED_NOTICE,
        "isa_version": ISA_VERSION,
        "opcode_count": OPCODE_COUNT,
        "word_bits": 32,
        "opcode_mask": OPCODE_MASK,
        "reg_mask": REG_MASK,
        "imm14_mask": IMM14_MASK,
        "imm14_min": IMM14_MIN,
        "imm14_max": IMM14_MAX,
        "register_count": REGISTER_COUNT,
        "memory_bytes": MEMORY_BYTES,
        "memory_words": MEMORY_WORDS,
        "q16_fractional_bits": Q16_FRACTIONAL_BITS,
        "q16_one": Q16_ONE,
        "limits": {
            "max_instructions": MAX_INSTRUCTIONS,
            "founder_min_instructions": FOUNDER_MIN_INSTRUCTIONS,
            "founder_max_instructions": FOUNDER_MAX_INSTRUCTIONS,
            "max_genes": MAX_GENES,
            "max_constants": MAX_CONSTANTS,
            "max_noncoding_bytes": MAX_NONCODING_BYTES,
            "max_gene_name_len": MAX_GENE_NAME_LEN,
            "max_promoter_conditions": MAX_PROMOTER_CONDITIONS,
            "max_genome_bytes": MAX_GENOME_BYTES,
        },
        "channels": channels,
        "scan_channels": scan_channels,
        "opcodes": opcodes,
        "genevm_defaults": {
            "instructions_per_tick": DEFAULT_INSTRUCTIONS_PER_TICK,
            "vm_config_instructions_per_tick": vm.instructions_per_tick,
            "max_actions_per_tick": DEFAULT_MAX_ACTIONS_PER_TICK,
            "vm_config_max_actions_per_tick": vm.max_actions_per_tick,
            "default_trace_capacity": DEFAULT_TRACE_CAPACITY,
            "vm_config_trace_capacity": vm.trace_capacity,
            "u_raw": U_RAW,
            "gene_activation_base_cost": vm.gene_activation_base_cost,
            "fault_cost": vm.fault_cost,
            "opcode_cost_raw": vm.opcode_cost_for(vitagene_genome::Opcode::Add),
        },
        "genome_lab": {
            "public_read_only_apis": [
                "validate_bytes",
                "disassemble_bytes",
                "compare_bytes",
                "genome_digest"
            ],
            "note": "MCP adapter exposes read-only genome reads/disassembly only; draft mutation and sandbox apply are not exposed.",
        },
    })
}

fn schema_tools_json(adapter: &Adapter) -> Result<Value, AdapterError> {
    let definitions = adapter.tool_definitions();
    let tools: Vec<Value> = definitions
        .iter()
        .map(|tool| {
            serde_json::to_value(tool).map_err(|error| {
                AdapterError::internal(format!("failed to serialize tool definition: {error}"))
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(json!({
        "data_classification": CLASS_STATIC_METADATA,
        "notice": UNTRUSTED_NOTICE,
        "tool_count": tools.len(),
        "tools": tools,
    }))
}

fn schema_resources_json() -> Result<Value, AdapterError> {
    let resources: Vec<Value> = resource_definitions()
        .iter()
        .map(|resource| {
            serde_json::to_value(resource).map_err(|error| {
                AdapterError::internal(format!("failed to serialize resource definition: {error}"))
            })
        })
        .collect::<Result<_, _>>()?;
    let templates: Vec<Value> = resource_templates()
        .iter()
        .map(|template| {
            serde_json::to_value(template).map_err(|error| {
                AdapterError::internal(format!(
                    "failed to serialize resource template definition: {error}"
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(json!({
        "data_classification": CLASS_STATIC_METADATA,
        "notice": UNTRUSTED_NOTICE,
        "resources": resources,
        "resource_templates": templates,
    }))
}

fn limitations_json(adapter: &Adapter) -> Value {
    let control_enabled = adapter.control_enabled();
    let excluded: &[&str] = if control_enabled {
        &[
            "SubscribeFrames",
            "RequestKeyframe",
            "SubscribeTrace",
            "UnsubscribeTrace",
            "SetBreakpoint",
            "RemoveBreakpoint",
        ]
    } else {
        EXCLUDED_MUTATING_COMMANDS
    };
    let world_lifecycle = if control_enabled {
        "A deterministic lab world is created at startup and replaced by reset_world; control tools can advance time (step/play/pause), inject/replace genomes, edit the environment and save/restore/fork checkpoints through SimHost v1/v2 protocols with a WorldRepository."
    } else {
        "A deterministic world (default seed 42; optional CLI --seed and offline --ticks) is created at startup, spawned as an in-process SimHost in Paused state, and never advanced through MCP because no mutating or control tools exist."
    };
    let (state_hash_status, state_hash_reason) = if control_enabled {
        (
            "Available",
            "Control mode exposes committed state_hash via get_state_hash and capabilities/world_summary.",
        )
    } else {
        ("Unavailable", STATE_HASH_UNAVAILABLE_REASON)
    };
    let (checkpoint_status, checkpoint_reason) = if control_enabled {
        (
            "Available",
            "Control mode attaches a WorldRepository and exposes Save/GetCheckpoints/GetCheckpoint/GetJob/Restore/Fork tools.",
        )
    } else {
        (
            "Unavailable",
            "Read-only mode has no repository and exposes no persistence tools.",
        )
    };
    json!({
        "data_classification": CLASS_STATIC_METADATA,
        "notice": UNTRUSTED_NOTICE,
        "read_only": !control_enabled,
        "transport": "stdio",
        "topology": "local_headless_in_process_simhost",
        "network_listener": false,
        "stdout_policy": "protocol JSON-RPC only; diagnostics go to stderr",
        "world_lifecycle": world_lifecycle,
        "excluded_mutating_commands": excluded,
        "control_tools": if control_enabled { json!(CONTROL_TOOL_NAMES) } else { json!([]) },
        "unavailable_views": unavailable_views_json(),
        "unsupported_queries": unsupported_queries_json(),
        "governance": adapter.governance_status_json(),
        "gateway_limitations": [
            {
                "capability": "state_hash",
                "status": state_hash_status,
                "reason": state_hash_reason,
            },
            {
                "capability": "v2_1_queries_cell_vm_field_organism_lineage_analytics_milestones_branches",
                "status": "Available",
                "reason": "SimHost executes all seven read-only v2.1 queries via SimHost::request_v2_query using committed state; each tool binds a SnapshotRefV1 and maps v2 errors to stable adapter codes.",
            },
            {
                "capability": "v2_1_trace_v2",
                "status": "Unavailable",
                "reason": TRACE_V2_UNAVAILABLE_REASON,
            },
            {
                "capability": "sensors_action_resolution",
                "status": "Unavailable",
                "reason": "No Sensors or ActionResolution query/DTO is defined in protocol v2.1; they are not exposed and values are never fabricated.",
            },
            {
                "capability": "checkpoints_jobs",
                "status": checkpoint_status,
                "reason": checkpoint_reason,
            },
            {
                "capability": "trace_v1",
                "status": "Unavailable",
                "reason": "GetTrace requires a trace subscription created by the SubscribeTrace command; the adapter does not expose SubscribeTrace or breakpoint commands.",
            },
            {
                "capability": "frames",
                "status": "Unavailable",
                "reason": "SubscribeFrames/RequestKeyframe are not exposed; frames are derived UI data (up to 32 MiB) and not part of the tool set.",
            },
            {
                "capability": "world_config_seed_rules",
                "status": "Available",
                "reason": "v2.1 GetBranches returns host world metadata (seed, cadence, geometry, topology, ruleset, determinism profile); v1 GetWorldSummary still has no such fields and the adapter's launch summary remains captured at startup.",
            },
            {
                "capability": "stale_snapshot",
                "status": "FailClosed",
                "reason": "Snapshot-bound tools accept optional snapshot_tick/snapshot_revision; mismatches and gateway StaleSnapshot/StaleEpoch/RevisionConflict errors are returned as code StaleSnapshot with a hint to re-read current snapshot and discard stale cursors.",
            },
        ],
        "limits": crate::limits::limits_json(),
    })
}

enum GenomeUri {
    Exact(&'static str),
    Disasm {
        digest: Digest,
        offset: u64,
        limit: u32,
    },
}

fn parse_digits(text: &str, field: &str) -> Result<u64, String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "query parameter `{field}` must be a non-negative decimal integer"
        ));
    }
    text.parse::<u64>()
        .map_err(|_| format!("query parameter `{field}` is out of range"))
}

fn parse_uri(uri: &str) -> Result<GenomeUri, AdapterError> {
    match uri {
        URI_ISA_V1 => return Ok(GenomeUri::Exact(URI_ISA_V1)),
        URI_WORLD_SUMMARY => return Ok(GenomeUri::Exact(URI_WORLD_SUMMARY)),
        URI_SCHEMAS_TOOLS => return Ok(GenomeUri::Exact(URI_SCHEMAS_TOOLS)),
        URI_SCHEMAS_RESOURCES => return Ok(GenomeUri::Exact(URI_SCHEMAS_RESOURCES)),
        URI_SCHEMAS_LIMITATIONS => return Ok(GenomeUri::Exact(URI_SCHEMAS_LIMITATIONS)),
        _ => {}
    }
    if uri.len() > MAX_RESOURCE_URI_CHARS {
        return Err(AdapterError::invalid_argument(format!(
            "resource URI exceeds {MAX_RESOURCE_URI_CHARS} characters"
        )));
    }
    let Some(rest) = uri.strip_prefix("vitagene://genome/") else {
        return Err(AdapterError::not_found(format!(
            "unknown resource URI: {uri}"
        )));
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let Some(id) = path.strip_suffix("/disasm") else {
        return Err(AdapterError::not_found(format!(
            "unknown resource URI: {uri}"
        )));
    };
    if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AdapterError::invalid_argument(
            "genome resource id must be a 64-character hexadecimal genome digest".to_owned(),
        ));
    }
    let digest = Digest::from_hex(id)
        .map_err(|_| AdapterError::invalid_argument("invalid genome digest".to_owned()))?;

    let mut offset = 0u64;
    let mut limit = DEFAULT_DISASM_LIMIT;
    if let Some(query) = query
        && !query.is_empty()
    {
        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                return Err(AdapterError::invalid_argument(
                    "resource query parameters must use key=value form".to_owned(),
                ));
            };
            match key {
                "offset" => {
                    offset =
                        parse_digits(value, "offset").map_err(AdapterError::invalid_argument)?;
                }
                "limit" => {
                    let raw =
                        parse_digits(value, "limit").map_err(AdapterError::invalid_argument)?;
                    let parsed = u32::try_from(raw).map_err(|_| {
                        AdapterError::invalid_argument(
                            "query parameter `limit` is out of range".to_owned(),
                        )
                    })?;
                    if !(1..=MAX_DISASM_LIMIT).contains(&parsed) {
                        return Err(AdapterError::invalid_argument(format!(
                            "query parameter `limit` value {parsed} is out of range 1..={MAX_DISASM_LIMIT}"
                        )));
                    }
                    limit = parsed;
                }
                other => {
                    return Err(AdapterError::invalid_argument(format!(
                        "unknown resource query parameter `{other}`"
                    )));
                }
            }
        }
    }
    Ok(GenomeUri::Disasm {
        digest,
        offset,
        limit,
    })
}

/// Reads one resource and returns its JSON payload.
pub fn read_resource(adapter: &Adapter, uri: &str) -> Result<Value, AdapterError> {
    match parse_uri(uri)? {
        GenomeUri::Exact(URI_ISA_V1) => Ok(isa_v1_json()),
        GenomeUri::Exact(URI_WORLD_SUMMARY) => adapter.invoke_tool("get_world_summary", None),
        GenomeUri::Exact(URI_SCHEMAS_TOOLS) => schema_tools_json(adapter),
        GenomeUri::Exact(URI_SCHEMAS_RESOURCES) => schema_resources_json(),
        GenomeUri::Exact(URI_SCHEMAS_LIMITATIONS) => Ok(limitations_json(adapter)),
        GenomeUri::Exact(_) => Err(AdapterError::not_found(format!(
            "unknown resource URI: {uri}"
        ))),
        GenomeUri::Disasm {
            digest,
            offset,
            limit,
        } => {
            let mut args = Map::new();
            args.insert("genome_digest".to_owned(), json!(digest.to_hex()));
            args.insert("offset".to_owned(), json!(offset));
            args.insert("limit".to_owned(), json!(limit));
            let value = adapter.invoke_tool("disassemble_genome", Some(&args))?;
            if let Value::Object(mut map) = value {
                map.insert(
                    "data_classification".to_owned(),
                    Value::String(CLASS_UNTRUSTED_WORLD.to_owned()),
                );
                Ok(Value::Object(map))
            } else {
                Ok(value)
            }
        }
    }
}

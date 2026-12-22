// ---------------------------------------------------------------------------
// Versions, namespaces and limits
// ---------------------------------------------------------------------------

/// Protocol major version carried by [`SimV2QueryRequest`].
pub const SIM_V2_QUERY_PROTOCOL_MAJOR: u16 = 2;
/// Protocol minor version carried by [`SimV2QueryRequest`] (strict: additive
/// query/DTO round on top of v2.0 intervention extension).
pub const SIM_V2_QUERY_PROTOCOL_MINOR: u16 = 1;
/// Protocol minor version of the additive energy-ledger round (VIT-29).
pub const ENERGY_LEDGER_MINOR: u16 = 3;
/// Top-level [`SimV2QueryMessage`] framing schema version.
pub const SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION: u16 = 1;
/// Embedded [`DetectorStateV1`] schema version.
pub const SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION: u16 = 1;

/// First query ID implemented by this codec.
pub const SIM_V2_QUERY_ID_START: u16 = 0x4001;
/// Last query ID implemented by the original v2.1 query round.
pub const SIM_V2_QUERY_ID_V1_END: u16 = 0x4008;
/// Last query ID implemented by this codec (includes the additive phenotype
/// extension `GetPhenotype = 0x4009`, `GetPhenotypeTable = 0x400A`, the
/// VIT-140 leaderboard extension `GetCellScorecard = 0x400B`,
/// `GetGenomeLeaderboard = 0x400C`, `GetGenomeScorecard = 0x400D`,
/// the VIT-29 energy ledger query `GetEnergyLedger = 0x400E` and the VIT-252
/// lineage explorer queries `GetLineageMap = 0x400F`,
/// `GetLineageJournal = 0x4010`, `CompareGenomes = 0x4011`,
/// `EvaluatePromoters = 0x4012`, `GetLineageRelationship = 0x4013`,
/// `GetLineageHead = 0x4014`).
pub const SIM_V2_QUERY_ID_IMPLEMENTED_END: u16 = 0x4014;
/// Last query ID in the reserved query namespace.
pub const SIM_V2_QUERY_ID_END: u16 = 0x4FFF;
/// First result type ID implemented by this codec.
pub const SIM_V2_QUERY_RESULT_ID_START: u16 = 0x5001;
/// Last result type ID implemented by the original v2.1 query round.
pub const SIM_V2_QUERY_RESULT_ID_V1_END: u16 = 0x5008;
/// Last result type ID implemented by this codec (includes the additive
/// phenotype extension `Phenotype = 0x5009`, `PhenotypeTable = 0x500A`, the
/// VIT-140 leaderboard results `CellScorecard = 0x500B`,
/// `GenomeLeaderboard = 0x500C`, `GenomeScorecard = 0x500D`, the VIT-29
/// `EnergyLedger = 0x500E` result and the VIT-252 lineage explorer results
/// `LineageMap = 0x500F`, `LineageJournal = 0x5010`,
/// `GenomeComparison = 0x5011`, `PromoterEvaluation = 0x5012`,
/// `LineageRelationship = 0x5013`, `LineageHead = 0x5014`).
pub const SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END: u16 = 0x5014;
/// Last result type ID in the reserved result namespace.
pub const SIM_V2_QUERY_RESULT_ID_END: u16 = 0x5FFF;

/// Number of GeneVM registers in ISA v1 (`R0..R15`).
pub const SIM_V2_QUERY_REGISTER_COUNT: usize = 16;
/// GeneVM memory size in bytes (16 little-endian 32-bit words).
pub const SIM_V2_QUERY_MEMORY_BYTES: usize = 64;
/// Maximum genes per genome (VGEN v1).
pub const SIM_V2_QUERY_MAX_GENES: usize = 256;
/// Maximum canonical epigenome bitmask bytes (`ceil(256 / 8)`).
pub const SIM_V2_QUERY_MAX_EPIGENOME_BYTES: usize = SIM_V2_QUERY_MAX_GENES.div_ceil(8);
/// Maximum field tiles in one [`FieldTilesResultV1`].
pub const SIM_V2_QUERY_MAX_FIELD_TILES: usize = 256;
/// Maximum UTF-8 byte length of optional field units metadata.
pub const SIM_V2_QUERY_MAX_UNITS_BYTES: usize = 32;
/// Maximum cells in one [`OrganismViewV1`] page.
pub const SIM_V2_QUERY_MAX_ORGANISM_CELLS: usize = 4096;
/// Maximum lineage DAG nodes in one [`LineageViewV1`] page.
pub const SIM_V2_QUERY_MAX_LINEAGE_NODES: usize = 4096;
/// Maximum typed lineage events in one [`LineageViewV1`] page.
pub const SIM_V2_QUERY_MAX_LINEAGE_EVENTS: usize = 4096;
/// Maximum analytics samples in one [`AnalyticsViewV1`].
pub const SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES: usize = 1024;
/// Maximum field totals attached to one analytics sample.
pub const SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS: usize = 256;
/// Maximum milestone events in one [`MilestonesResultV1`] page.
pub const SIM_V2_QUERY_MAX_MILESTONE_EVENTS: usize = 1024;
/// Maximum coalesced reasons on one milestone event.
pub const SIM_V2_QUERY_MAX_MILESTONE_REASONS: usize = 32;
/// Maximum branches in one [`BranchesViewV1`] page.
pub const SIM_V2_QUERY_MAX_BRANCHES: usize = 1024;
/// Maximum entries in one detector state map (lineage high-water,
/// thresholds, streaks).
pub const SIM_V2_QUERY_MAX_DETECTOR_ENTRIES: usize = 4096;
/// Maximum crash detector samples.
pub const SIM_V2_QUERY_MAX_CRASH_SAMPLES: usize = 4096;
/// Maximum emitted-lineage IDs in the new-lineage detector state.
pub const SIM_V2_QUERY_MAX_EMITTED_LINEAGES: usize = 65_536;
/// Maximum canonical byte length of any query message body.
pub const SIM_V2_QUERY_MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum field catalog entries attached to [`FieldTilesResultV1`].
pub const SIM_V2_QUERY_MAX_FIELD_CATALOG: usize = 256;
/// Maximum scenario identifier bytes in world metadata.
pub const SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES: usize = 128;
/// Maximum determinism profile bytes in world metadata.
pub const SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES: usize = 128;
/// GeneVM CMP flag mask: bit 0 `eq`, bit 1 `lt`, bit 2 `gt`.
pub const SIM_V2_QUERY_FLAG_MASK: u8 = 0x07;
/// Flag bit for `CMP eq`.
pub const SIM_V2_QUERY_FLAG_EQ: u8 = 0x01;
/// Flag bit for `CMP lt`.
pub const SIM_V2_QUERY_FLAG_LT: u8 = 0x02;
/// Flag bit for `CMP gt`.
pub const SIM_V2_QUERY_FLAG_GT: u8 = 0x04;

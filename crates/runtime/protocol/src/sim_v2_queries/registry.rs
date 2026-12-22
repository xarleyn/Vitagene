use super::*;

// ---------------------------------------------------------------------------
// Permanent v2 query registries
// ---------------------------------------------------------------------------

macro_rules! v2_query_u16_registry {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $value:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant = $value,
            )+
        }

        impl $name {
            /// All defined values of this registry.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Numeric wire/registry ID.
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Permanent registry name for diagnostics/spec tables.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// Resolve a numeric ID; unknown IDs are a typed decode error.
            pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }

        impl TryFrom<u16> for $name {
            type Error = ProtocolError;

            fn try_from(value: u16) -> Result<Self, ProtocolError> {
                Self::from_u16(value)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.as_u16()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

v2_query_u16_registry! {
    /// Top-level framed message kinds for the v2 query namespace.
    ///
    /// Permanently disjoint from v1 [`crate::sim::SimMessageKindV1`]
    /// (`1..=4`) and from v2 intervention kinds (`0x0201`, `0x0202`).
    pub enum SimV2QueryMessageKind {
        Request = 0x0203,
        Reply = 0x0204,
    }
}

v2_query_u16_registry! {
    /// Read-only observation query IDs (`0x4001..=0x4FFF`;
    /// `0x400E..=0x4FFF` reserved, never reused).
    pub enum SimV2QueryId {
        GetCellVm = 0x4001,
        GetField = 0x4002,
        GetOrganism = 0x4003,
        GetLineage = 0x4004,
        GetAnalytics = 0x4005,
        GetMilestones = 0x4006,
        GetBranches = 0x4007,
        GetTraceV2 = 0x4008,
        GetPhenotype = 0x4009,
        GetPhenotypeTable = 0x400A,
        GetCellScorecard = 0x400B,
        GetGenomeLeaderboard = 0x400C,
        GetGenomeScorecard = 0x400D,
        GetEnergyLedger = 0x400E,
        GetLineageMap = 0x400F,
        GetLineageJournal = 0x4010,
        CompareGenomes = 0x4011,
        EvaluatePromoters = 0x4012,
        GetLineageRelationship = 0x4013,
        GetLineageHead = 0x4014,
    }
}

v2_query_u16_registry! {
    /// Typed query result IDs (`0x5001..=0x5FFF`;
    /// `0x500E..=0x5FFF` reserved, never reused).
    pub enum SimV2QueryResultType {
        CellVm = 0x5001,
        FieldTiles = 0x5002,
        Organism = 0x5003,
        Lineage = 0x5004,
        Analytics = 0x5005,
        Milestones = 0x5006,
        Branches = 0x5007,
        TraceV2 = 0x5008,
        Phenotype = 0x5009,
        PhenotypeTable = 0x500A,
        CellScorecard = 0x500B,
        GenomeLeaderboard = 0x500C,
        GenomeScorecard = 0x500D,
        EnergyLedger = 0x500E,
        LineageMap = 0x500F,
        LineageJournal = 0x5010,
        GenomeComparison = 0x5011,
        PromoterEvaluation = 0x5012,
        LineageRelationship = 0x5013,
        LineageHead = 0x5014,
    }
}

v2_query_u16_registry! {
    /// Typed GeneVM fault reasons (mirrors `FaultKind` in `vitagene-genevm`).
    pub enum SimV2VmFault {
        DivisionByZero = 1,
        UnknownOpcode = 2,
        InvalidAddress = 3,
        InvalidJump = 4,
        InvalidOperand = 5,
    }
}

v2_query_u16_registry! {
    /// Per-gene execution state within a tick (docs/13 §13.6).
    pub enum SimV2GeneState {
        Silenced = 1,
        PromoterFalse = 2,
        NotReached = 3,
        Executing = 4,
        Halted = 5,
        CutOff = 6,
    }
}

v2_query_u16_registry! {
    /// Why a gene's promoter/epigenome gate passed or failed.
    pub enum SimV2PromoterReason {
        AllConditionsSatisfied = 1,
        AnyConditionSatisfied = 2,
        NoConditions = 3,
        ConditionsUnsatisfied = 4,
        SilencedByEpigenome = 5,
        NotEvaluated = 6,
    }
}

v2_query_u16_registry! {
    /// All 21 `ActionIntent` kinds in ISA v1 / docs order.
    pub enum SimV2IntentKind {
        Move = 1,
        Rotate = 2,
        Thrust = 3,
        Absorb = 4,
        Synthesize = 5,
        Convert = 6,
        Emit = 7,
        Receive = 8,
        Attach = 9,
        Detach = 10,
        Transfer = 11,
        Replicate = 12,
        Divide = 13,
        Express = 14,
        Silence = 15,
        Repair = 16,
        Reinforce = 17,
        Digest = 18,
        Puncture = 19,
        Exchange = 20,
        Integrate = 21,
    }
}

v2_query_u16_registry! {
    /// Scalar field channels (mirrors `FieldChannel` in `vitagene-world`).
    pub enum SimV2FieldChannel {
        Light = 1,
        Nutrients = 2,
        Temperature = 3,
        Toxins = 4,
        Oxygen = 5,
        CarbonDioxide = 6,
        Signal = 7,
    }
}

v2_query_u16_registry! {
    /// Field display scale (mirrors `FieldScale` in `vitagene-render`).
    pub enum SimV2FieldScale {
        Absolute = 1,
        Relative = 2,
        Log = 3,
    }
}

v2_query_u16_registry! {
    /// Milestone detector categories (mirrors `MilestoneCategory` in
    /// `vitagene-analytics`).
    pub enum SimV2MilestoneCategory {
        Generation = 1,
        PopulationCrash = 2,
        Extinction = 3,
        Multicellular = 4,
        NewLineage = 5,
    }
}

v2_query_u16_registry! {
    /// Structured milestone reason kinds (mirrors `MilestoneReason` in
    /// `vitagene-analytics`).
    pub enum SimV2MilestoneReasonKind {
        GenerationThreshold = 1,
        PopulationCrash = 2,
        Extinction = 3,
        FirstStableMulticellularLineage = 4,
        NewLineage = 5,
    }
}

v2_query_u16_registry! {
    /// GeneVM tick stop reasons (mirrors `StopReason` in `vitagene-genevm`).
    pub enum SimV2StopReason {
        BudgetExhausted = 1,
        OutOfFuel = 2,
        AllGenesDone = 3,
        NoActiveGenes = 4,
        Breakpoint = 5,
    }
}

v2_query_u16_registry! {
    /// Typed lineage event tags for [`LineageEventPayloadV1`].
    pub enum SimV2LineageEventKind {
        Birth = 1,
        Division = 2,
        Death = 3,
        Mutation = 4,
        HorizontalTransfer = 5,
    }
}

v2_query_u16_registry! {
    /// World topology (mirrors `TopologyV1` in `crate::dto`).
    pub enum SimV2Topology {
        Toroidal = 1,
        Bounded = 2,
    }
}

impl SimV2QueryId {
    pub const fn protocol_minor(self) -> u16 {
        match self {
            Self::GetCellScorecard | Self::GetGenomeLeaderboard | Self::GetGenomeScorecard => {
                LEADERBOARD_MINOR
            }
            Self::GetEnergyLedger => ENERGY_LEDGER_MINOR,
            Self::GetLineageMap
            | Self::GetLineageJournal
            | Self::CompareGenomes
            | Self::EvaluatePromoters
            | Self::GetLineageRelationship
            | Self::GetLineageHead => LINEAGE_EXPLORER_MINOR,
            _ => SIM_V2_QUERY_PROTOCOL_MINOR,
        }
    }
    /// Typed result kind that may answer this query.
    pub const fn expected_result_type(self) -> SimV2QueryResultType {
        match self {
            Self::GetCellVm => SimV2QueryResultType::CellVm,
            Self::GetField => SimV2QueryResultType::FieldTiles,
            Self::GetOrganism => SimV2QueryResultType::Organism,
            Self::GetLineage => SimV2QueryResultType::Lineage,
            Self::GetAnalytics => SimV2QueryResultType::Analytics,
            Self::GetMilestones => SimV2QueryResultType::Milestones,
            Self::GetBranches => SimV2QueryResultType::Branches,
            Self::GetTraceV2 => SimV2QueryResultType::TraceV2,
            Self::GetPhenotype => SimV2QueryResultType::Phenotype,
            Self::GetPhenotypeTable => SimV2QueryResultType::PhenotypeTable,
            Self::GetCellScorecard => SimV2QueryResultType::CellScorecard,
            Self::GetGenomeLeaderboard => SimV2QueryResultType::GenomeLeaderboard,
            Self::GetGenomeScorecard => SimV2QueryResultType::GenomeScorecard,
            Self::GetEnergyLedger => SimV2QueryResultType::EnergyLedger,
            Self::GetLineageMap => SimV2QueryResultType::LineageMap,
            Self::GetLineageJournal => SimV2QueryResultType::LineageJournal,
            Self::CompareGenomes => SimV2QueryResultType::GenomeComparison,
            Self::EvaluatePromoters => SimV2QueryResultType::PromoterEvaluation,
            Self::GetLineageRelationship => SimV2QueryResultType::LineageRelationship,
            Self::GetLineageHead => SimV2QueryResultType::LineageHead,
        }
    }
}

impl SimV2QueryResultType {
    /// Query ID this result kind answers.
    pub const fn query_id(self) -> SimV2QueryId {
        match self {
            Self::CellVm => SimV2QueryId::GetCellVm,
            Self::FieldTiles => SimV2QueryId::GetField,
            Self::Organism => SimV2QueryId::GetOrganism,
            Self::Lineage => SimV2QueryId::GetLineage,
            Self::Analytics => SimV2QueryId::GetAnalytics,
            Self::Milestones => SimV2QueryId::GetMilestones,
            Self::Branches => SimV2QueryId::GetBranches,
            Self::TraceV2 => SimV2QueryId::GetTraceV2,
            Self::Phenotype => SimV2QueryId::GetPhenotype,
            Self::PhenotypeTable => SimV2QueryId::GetPhenotypeTable,
            Self::CellScorecard => SimV2QueryId::GetCellScorecard,
            Self::GenomeLeaderboard => SimV2QueryId::GetGenomeLeaderboard,
            Self::GenomeScorecard => SimV2QueryId::GetGenomeScorecard,
            Self::EnergyLedger => SimV2QueryId::GetEnergyLedger,
            Self::LineageMap => SimV2QueryId::GetLineageMap,
            Self::LineageJournal => SimV2QueryId::GetLineageJournal,
            Self::GenomeComparison => SimV2QueryId::CompareGenomes,
            Self::PromoterEvaluation => SimV2QueryId::EvaluatePromoters,
            Self::LineageRelationship => SimV2QueryId::GetLineageRelationship,
            Self::LineageHead => SimV2QueryId::GetLineageHead,
        }
    }
}

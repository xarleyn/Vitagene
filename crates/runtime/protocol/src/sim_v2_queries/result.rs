use super::*;

// ---------------------------------------------------------------------------
// Typed result enum
// ---------------------------------------------------------------------------

/// Typed result payload of a v2 query reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryResultV1 {
    CellVm(Box<CellVmViewV1>),
    FieldTiles(Box<FieldTilesResultV1>),
    Organism(Box<OrganismViewV1>),
    Lineage(Box<LineageViewV1>),
    Analytics(Box<AnalyticsViewV1>),
    Milestones(Box<MilestonesResultV1>),
    Branches(Box<BranchesViewV1>),
    TraceV2(Box<TracePageV2>),
    Phenotype(Box<PhenotypeResultV1>),
    PhenotypeTable(Box<PhenotypeTableV1>),
    CellScorecard(Box<LeaderboardPageV1>),
    GenomeLeaderboard(Box<LeaderboardPageV1>),
    GenomeScorecard(Box<LeaderboardPageV1>),
    EnergyLedger(Box<EnergyLedgerViewV1>),
    LineageMap(Box<LineageMapViewV1>),
    LineageJournal(Box<LineageJournalViewV1>),
    GenomeComparison(Box<LineageGenomeComparisonViewV1>),
    PromoterEvaluation(Box<LineagePromoterEvaluationViewV1>),
    LineageRelationship(Box<LineageRelationshipViewV1>),
    LineageHead(Box<LineageHeadViewV1>),
}

impl SimV2QueryResultV1 {
    /// Permanent typed result ID.
    pub const fn result_type(&self) -> SimV2QueryResultType {
        match self {
            Self::CellVm(_) => SimV2QueryResultType::CellVm,
            Self::FieldTiles(_) => SimV2QueryResultType::FieldTiles,
            Self::Organism(_) => SimV2QueryResultType::Organism,
            Self::Lineage(_) => SimV2QueryResultType::Lineage,
            Self::Analytics(_) => SimV2QueryResultType::Analytics,
            Self::Milestones(_) => SimV2QueryResultType::Milestones,
            Self::Branches(_) => SimV2QueryResultType::Branches,
            Self::TraceV2(_) => SimV2QueryResultType::TraceV2,
            Self::Phenotype(_) => SimV2QueryResultType::Phenotype,
            Self::PhenotypeTable(_) => SimV2QueryResultType::PhenotypeTable,
            Self::CellScorecard(_) => SimV2QueryResultType::CellScorecard,
            Self::GenomeLeaderboard(_) => SimV2QueryResultType::GenomeLeaderboard,
            Self::GenomeScorecard(_) => SimV2QueryResultType::GenomeScorecard,
            Self::EnergyLedger(_) => SimV2QueryResultType::EnergyLedger,
            Self::LineageMap(_) => SimV2QueryResultType::LineageMap,
            Self::LineageJournal(_) => SimV2QueryResultType::LineageJournal,
            Self::GenomeComparison(_) => SimV2QueryResultType::GenomeComparison,
            Self::PromoterEvaluation(_) => SimV2QueryResultType::PromoterEvaluation,
            Self::LineageRelationship(_) => SimV2QueryResultType::LineageRelationship,
            Self::LineageHead(_) => SimV2QueryResultType::LineageHead,
        }
    }

    /// Whether this result may answer the supplied query ID.
    pub fn is_compatible_with(&self, query_id: SimV2QueryId) -> bool {
        self.result_type() == query_id.expected_result_type()
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::CellVm(v) => v.validate(),
            Self::FieldTiles(v) => v.validate(),
            Self::Organism(v) => v.validate(),
            Self::Lineage(v) => v.validate(),
            Self::Analytics(v) => v.validate(),
            Self::Milestones(v) => v.validate(),
            Self::Branches(v) => v.validate(),
            Self::TraceV2(v) => v.validate(),
            Self::Phenotype(v) => v.validate(),
            Self::PhenotypeTable(v) => v.validate(),
            Self::GenomeLeaderboard(v) => v.validate(),
            Self::CellScorecard(v) | Self::GenomeScorecard(v) => {
                if v.total != 1 {
                    return Err(ProtocolError::InvalidPayload(
                        "expected one scorecard".into(),
                    ));
                }
                v.validate()
            }
            Self::EnergyLedger(v) => v.validate(),
            Self::LineageMap(v) => v.validate(),
            Self::LineageJournal(v) => v.validate(),
            Self::GenomeComparison(v) => v.validate(),
            Self::PromoterEvaluation(v) => v.validate(),
            Self::LineageRelationship(v) => v.validate(),
            Self::LineageHead(v) => v.validate(),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.result_type().as_u16());
        match self {
            Self::CellVm(v) => v.encode_into(enc),
            Self::FieldTiles(v) => v.encode_into(enc),
            Self::Organism(v) => v.encode_into(enc),
            Self::Lineage(v) => v.encode_into(enc),
            Self::Analytics(v) => v.encode_into(enc),
            Self::Milestones(v) => v.encode_into(enc),
            Self::Branches(v) => v.encode_into(enc),
            Self::TraceV2(v) => v.encode_into(enc),
            Self::Phenotype(v) => v.encode_into(enc),
            Self::PhenotypeTable(v) => v.encode_into(enc),
            Self::CellScorecard(v) | Self::GenomeLeaderboard(v) | Self::GenomeScorecard(v) => {
                v.encode_into(enc)
            }
            Self::EnergyLedger(v) => v.encode_into(enc),
            Self::LineageMap(v) => v.encode_into(enc),
            Self::LineageJournal(v) => v.encode_into(enc),
            Self::GenomeComparison(v) => v.encode_into(enc),
            Self::PromoterEvaluation(v) => v.encode_into(enc),
            Self::LineageRelationship(v) => v.encode_into(enc),
            Self::LineageHead(v) => v.encode_into(enc),
        }
    }

    pub(crate) fn decode_for(
        dec: &mut Decoder<'_>,
        result_type: SimV2QueryResultType,
    ) -> Result<Self, ProtocolError> {
        match result_type {
            SimV2QueryResultType::CellVm => {
                Ok(Self::CellVm(Box::new(CellVmViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::FieldTiles => Ok(Self::FieldTiles(Box::new(
                FieldTilesResultV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Organism => {
                Ok(Self::Organism(Box::new(OrganismViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::Lineage => {
                Ok(Self::Lineage(Box::new(LineageViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::Analytics => Ok(Self::Analytics(Box::new(
                AnalyticsViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Milestones => Ok(Self::Milestones(Box::new(
                MilestonesResultV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Branches => {
                Ok(Self::Branches(Box::new(BranchesViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::TraceV2 => {
                Ok(Self::TraceV2(Box::new(TracePageV2::decode_from(dec)?)))
            }
            SimV2QueryResultType::Phenotype => Ok(Self::Phenotype(Box::new(
                PhenotypeResultV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::PhenotypeTable => Ok(Self::PhenotypeTable(Box::new(
                PhenotypeTableV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::CellScorecard => Ok(Self::CellScorecard(Box::new(
                LeaderboardPageV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::GenomeLeaderboard => Ok(Self::GenomeLeaderboard(Box::new(
                LeaderboardPageV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::GenomeScorecard => Ok(Self::GenomeScorecard(Box::new(
                LeaderboardPageV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::EnergyLedger => Ok(Self::EnergyLedger(Box::new(
                EnergyLedgerViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::LineageMap => Ok(Self::LineageMap(Box::new(
                LineageMapViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::LineageJournal => Ok(Self::LineageJournal(Box::new(
                LineageJournalViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::GenomeComparison => Ok(Self::GenomeComparison(Box::new(
                LineageGenomeComparisonViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::PromoterEvaluation => Ok(Self::PromoterEvaluation(Box::new(
                LineagePromoterEvaluationViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::LineageRelationship => Ok(Self::LineageRelationship(Box::new(
                LineageRelationshipViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::LineageHead => Ok(Self::LineageHead(Box::new(
                LineageHeadViewV1::decode_from(dec)?,
            ))),
        }
    }

    /// Canonical standalone result bytes (`result_type: u16` + payload).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.result")?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone result bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.result")?;
        let mut dec = Decoder::new(bytes);
        let result_type_raw = dec.read_u16()?;
        let result_type = SimV2QueryResultType::from_u16(result_type_raw)?;
        let result = Self::decode_for(&mut dec, result_type)?;
        dec.finish()?;
        result.validate()?;
        Ok(result)
    }
}

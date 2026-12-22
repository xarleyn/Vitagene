use super::*;

// ---------------------------------------------------------------------------
// Query payloads
// ---------------------------------------------------------------------------

/// Request for [`SimV2QueryId::GetCellVm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellVmQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
}

impl GetCellVmQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            cell_id: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Inclusive chunk-coordinate range of one field/layer for [`SimV2QueryId::GetField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldTileRangeV1 {
    pub field_id: u16,
    pub layer: u16,
    pub min_chunk_x: i32,
    pub min_chunk_y: i32,
    pub max_chunk_x: i32,
    pub max_chunk_y: i32,
}

impl FieldTileRangeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.min_chunk_x > self.max_chunk_x || self.min_chunk_y > self.max_chunk_y {
            return Err(ProtocolError::InvalidPayload(
                "field tile range requires min <= max on both axes".to_owned(),
            ));
        }
        let width = i64::from(self.max_chunk_x) - i64::from(self.min_chunk_x) + 1;
        let height = i64::from(self.max_chunk_y) - i64::from(self.min_chunk_y) + 1;
        let count = width
            .checked_mul(height)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if count <= 0 || count > SIM_V2_QUERY_MAX_FIELD_TILES as i64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.tile_count",
                actual: count.max(0) as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_TILES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_i32(self.min_chunk_x);
        enc.write_i32(self.min_chunk_y);
        enc.write_i32(self.max_chunk_x);
        enc.write_i32(self.max_chunk_y);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            field_id: dec.read_u16()?,
            layer: dec.read_u16()?,
            min_chunk_x: dec.read_i32()?,
            min_chunk_y: dec.read_i32()?,
            max_chunk_x: dec.read_i32()?,
            max_chunk_y: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetFieldQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub range: FieldTileRangeV1,
    pub page: PageRequestV1,
}

impl GetFieldQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.range.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.range.encode_into(enc)?;
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            range: FieldTileRangeV1::decode_from(dec)?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetOrganism`]. The organism is the connected
/// component that contains `anchor_cell_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetOrganismQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub anchor_cell_id: u64,
    pub page: PageRequestV1,
}

impl GetOrganismQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.anchor_cell_id);
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            anchor_cell_id: dec.read_u64()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetLineage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub start_lineage_id: Option<u64>,
    pub include_events: bool,
    pub page: PageRequestV1,
}

impl GetLineageQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_option_u64(enc, self.start_lineage_id);
        enc.write_bool(self.include_events);
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            start_lineage_id: read_option_u64(dec)?,
            include_events: dec.read_bool()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetAnalytics`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetAnalyticsQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub from_tick: u64,
    pub to_tick: u64,
    pub max_samples: u32,
}

impl GetAnalyticsQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.from_tick > self.to_tick {
            return Err(ProtocolError::InvalidPayload(
                "analytics window requires from_tick <= to_tick".to_owned(),
            ));
        }
        if !(1..=SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES as u32).contains(&self.max_samples) {
            return Err(ProtocolError::InvalidPayload(format!(
                "analytics max_samples {} out of range 1..={}",
                self.max_samples, SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.from_tick);
        enc.write_u64(self.to_tick);
        enc.write_u32(self.max_samples);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            from_tick: dec.read_u64()?,
            to_tick: dec.read_u64()?,
            max_samples: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetMilestones`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetMilestonesQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub include_detector_state: bool,
    pub page: PageRequestV1,
}

impl GetMilestonesQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_bool(self.include_detector_state);
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            include_detector_state: dec.read_bool()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetBranches`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetBranchesQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub page: PageRequestV1,
}

impl GetBranchesQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetTraceV2`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetTraceV2QueryV1 {
    pub snapshot: SnapshotRefV1,
    pub subscription_id: SubscriptionId,
    pub page: PageRequestV1,
}

impl GetTraceV2QueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.subscription_id.as_u64());
        write_page_request(enc, &self.page)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            subscription_id: SubscriptionId(dec.read_u64()?),
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed v2 query payload; the variant determines the wire `query_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryPayloadV1 {
    GetCellVm(Box<GetCellVmQueryV1>),
    GetField(Box<GetFieldQueryV1>),
    GetOrganism(Box<GetOrganismQueryV1>),
    GetLineage(Box<GetLineageQueryV1>),
    GetAnalytics(Box<GetAnalyticsQueryV1>),
    GetMilestones(Box<GetMilestonesQueryV1>),
    GetBranches(Box<GetBranchesQueryV1>),
    GetTraceV2(Box<GetTraceV2QueryV1>),
    GetPhenotype(Box<GetPhenotypeQueryV1>),
    GetPhenotypeTable(Box<GetPhenotypeTableQueryV1>),
    GetCellScorecard(Box<LeaderboardQueryV1>),
    GetGenomeLeaderboard(Box<LeaderboardQueryV1>),
    GetGenomeScorecard(Box<LeaderboardQueryV1>),
    GetEnergyLedger(Box<GetEnergyLedgerQueryV1>),
    GetLineageMap(Box<GetLineageMapQueryV1>),
    GetLineageJournal(Box<GetLineageJournalQueryV1>),
    CompareGenomes(Box<CompareLineageGenomesQueryV1>),
    EvaluatePromoters(Box<EvaluateLineagePromotersQueryV1>),
    GetLineageRelationship(Box<GetLineageRelationshipQueryV1>),
    GetLineageHead(Box<GetLineageHeadQueryV1>),
}

impl SimV2QueryPayloadV1 {
    /// Permanent query ID of this payload.
    pub const fn query_id(&self) -> SimV2QueryId {
        match self {
            Self::GetCellVm(_) => SimV2QueryId::GetCellVm,
            Self::GetField(_) => SimV2QueryId::GetField,
            Self::GetOrganism(_) => SimV2QueryId::GetOrganism,
            Self::GetLineage(_) => SimV2QueryId::GetLineage,
            Self::GetAnalytics(_) => SimV2QueryId::GetAnalytics,
            Self::GetMilestones(_) => SimV2QueryId::GetMilestones,
            Self::GetBranches(_) => SimV2QueryId::GetBranches,
            Self::GetTraceV2(_) => SimV2QueryId::GetTraceV2,
            Self::GetPhenotype(_) => SimV2QueryId::GetPhenotype,
            Self::GetPhenotypeTable(_) => SimV2QueryId::GetPhenotypeTable,
            Self::GetCellScorecard(_) => SimV2QueryId::GetCellScorecard,
            Self::GetGenomeLeaderboard(_) => SimV2QueryId::GetGenomeLeaderboard,
            Self::GetGenomeScorecard(_) => SimV2QueryId::GetGenomeScorecard,
            Self::GetEnergyLedger(_) => SimV2QueryId::GetEnergyLedger,
            Self::GetLineageMap(_) => SimV2QueryId::GetLineageMap,
            Self::GetLineageJournal(_) => SimV2QueryId::GetLineageJournal,
            Self::CompareGenomes(_) => SimV2QueryId::CompareGenomes,
            Self::EvaluatePromoters(_) => SimV2QueryId::EvaluatePromoters,
            Self::GetLineageRelationship(_) => SimV2QueryId::GetLineageRelationship,
            Self::GetLineageHead(_) => SimV2QueryId::GetLineageHead,
        }
    }

    /// Snapshot binding carried by every query payload.
    pub fn snapshot(&self) -> &SnapshotRefV1 {
        match self {
            Self::GetCellVm(q) => &q.snapshot,
            Self::GetField(q) => &q.snapshot,
            Self::GetOrganism(q) => &q.snapshot,
            Self::GetLineage(q) => &q.snapshot,
            Self::GetAnalytics(q) => &q.snapshot,
            Self::GetMilestones(q) => &q.snapshot,
            Self::GetBranches(q) => &q.snapshot,
            Self::GetTraceV2(q) => &q.snapshot,
            Self::GetPhenotype(q) => &q.snapshot,
            Self::GetPhenotypeTable(q) => &q.snapshot,
            Self::GetCellScorecard(q)
            | Self::GetGenomeLeaderboard(q)
            | Self::GetGenomeScorecard(q) => &q.snapshot,
            Self::GetEnergyLedger(q) => &q.snapshot,
            Self::GetLineageMap(q) => &q.snapshot,
            Self::GetLineageJournal(q) => &q.snapshot,
            Self::CompareGenomes(q) => &q.snapshot,
            Self::EvaluatePromoters(q) => &q.snapshot,
            Self::GetLineageRelationship(q) => &q.snapshot,
            Self::GetLineageHead(q) => &q.snapshot,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::GetCellVm(q) => q.validate(),
            Self::GetField(q) => q.validate(),
            Self::GetOrganism(q) => q.validate(),
            Self::GetLineage(q) => q.validate(),
            Self::GetAnalytics(q) => q.validate(),
            Self::GetMilestones(q) => q.validate(),
            Self::GetBranches(q) => q.validate(),
            Self::GetTraceV2(q) => q.validate(),
            Self::GetPhenotype(q) => q.validate(),
            Self::GetPhenotypeTable(q) => q.validate(),
            Self::GetCellScorecard(q)
            | Self::GetGenomeLeaderboard(q)
            | Self::GetGenomeScorecard(q) => q.validate(self.query_id()),
            Self::GetEnergyLedger(q) => q.validate(),
            Self::GetLineageMap(q) => q.validate(),
            Self::GetLineageJournal(q) => q.validate(),
            Self::CompareGenomes(q) => q.validate(),
            Self::EvaluatePromoters(q) => q.validate(),
            Self::GetLineageRelationship(q) => q.validate(),
            Self::GetLineageHead(q) => q.validate(),
        }
    }

    pub(crate) fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::GetCellVm(q) => q.encode_into(enc),
            Self::GetField(q) => q.encode_into(enc),
            Self::GetOrganism(q) => q.encode_into(enc),
            Self::GetLineage(q) => q.encode_into(enc),
            Self::GetAnalytics(q) => q.encode_into(enc),
            Self::GetMilestones(q) => q.encode_into(enc),
            Self::GetBranches(q) => q.encode_into(enc),
            Self::GetTraceV2(q) => q.encode_into(enc),
            Self::GetPhenotype(q) => q.encode_into(enc),
            Self::GetPhenotypeTable(q) => q.encode_into(enc),
            Self::GetCellScorecard(q)
            | Self::GetGenomeLeaderboard(q)
            | Self::GetGenomeScorecard(q) => q.encode_into(enc),
            Self::GetEnergyLedger(q) => q.encode_into(enc),
            Self::GetLineageMap(q) => q.encode_into(enc),
            Self::GetLineageJournal(q) => q.encode_into(enc),
            Self::CompareGenomes(q) => q.encode_into(enc),
            Self::EvaluatePromoters(q) => q.encode_into(enc),
            Self::GetLineageRelationship(q) => q.encode_into(enc),
            Self::GetLineageHead(q) => q.encode_into(enc),
        }
    }

    pub(crate) fn decode_payload(
        dec: &mut Decoder<'_>,
        query_id: SimV2QueryId,
    ) -> Result<Self, ProtocolError> {
        match query_id {
            SimV2QueryId::GetCellVm => Ok(Self::GetCellVm(Box::new(
                GetCellVmQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetField => {
                Ok(Self::GetField(Box::new(GetFieldQueryV1::decode_from(dec)?)))
            }
            SimV2QueryId::GetOrganism => Ok(Self::GetOrganism(Box::new(
                GetOrganismQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineage => Ok(Self::GetLineage(Box::new(
                GetLineageQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetAnalytics => Ok(Self::GetAnalytics(Box::new(
                GetAnalyticsQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetMilestones => Ok(Self::GetMilestones(Box::new(
                GetMilestonesQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetBranches => Ok(Self::GetBranches(Box::new(
                GetBranchesQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetTraceV2 => Ok(Self::GetTraceV2(Box::new(
                GetTraceV2QueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetPhenotype => Ok(Self::GetPhenotype(Box::new(
                GetPhenotypeQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetPhenotypeTable => Ok(Self::GetPhenotypeTable(Box::new(
                GetPhenotypeTableQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetCellScorecard => Ok(Self::GetCellScorecard(Box::new(
                LeaderboardQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetGenomeLeaderboard => Ok(Self::GetGenomeLeaderboard(Box::new(
                LeaderboardQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetGenomeScorecard => Ok(Self::GetGenomeScorecard(Box::new(
                LeaderboardQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetEnergyLedger => Ok(Self::GetEnergyLedger(Box::new(
                GetEnergyLedgerQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineageMap => Ok(Self::GetLineageMap(Box::new(
                GetLineageMapQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineageJournal => Ok(Self::GetLineageJournal(Box::new(
                GetLineageJournalQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::CompareGenomes => Ok(Self::CompareGenomes(Box::new(
                CompareLineageGenomesQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::EvaluatePromoters => Ok(Self::EvaluatePromoters(Box::new(
                EvaluateLineagePromotersQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineageRelationship => Ok(Self::GetLineageRelationship(Box::new(
                GetLineageRelationshipQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineageHead => Ok(Self::GetLineageHead(Box::new(
                GetLineageHeadQueryV1::decode_from(dec)?,
            ))),
        }
    }
}

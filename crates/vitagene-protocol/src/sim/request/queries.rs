use super::*;

// ---------------------------------------------------------------------------
// Query payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetWorldSummaryQueryV1 {
    pub snapshot: SnapshotRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellsQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub bounds: Option<CellBoundsV1>,
    pub page: PageRequestV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetGenomeQueryV1 {
    pub genome: GenomeRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassembleGenomeQueryV1 {
    pub genome: GenomeRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCheckpointsQueryV1 {
    pub branch_id: BranchId,
    pub page: PageRequestV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCheckpointQueryV1 {
    pub checkpoint_id: CheckpointId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetJobQueryV1 {
    pub job_id: JobId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetTraceQueryV1 {
    pub subscription_id: SubscriptionId,
    pub page: PageRequestV1,
}

/// Typed query payload; the variant determines the wire `message_type`
/// ([`QueryId`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimQueryV1 {
    GetWorldSummary(GetWorldSummaryQueryV1),
    GetCell(GetCellQueryV1),
    GetCells(GetCellsQueryV1),
    GetGenome(GetGenomeQueryV1),
    DisassembleGenome(DisassembleGenomeQueryV1),
    GetCheckpoints(GetCheckpointsQueryV1),
    GetCheckpoint(GetCheckpointQueryV1),
    GetJob(GetJobQueryV1),
    GetCapabilities,
    GetTrace(GetTraceQueryV1),
}

impl SimQueryV1 {
    pub const fn id(&self) -> QueryId {
        match self {
            Self::GetWorldSummary(_) => QueryId::GetWorldSummary,
            Self::GetCell(_) => QueryId::GetCell,
            Self::GetCells(_) => QueryId::GetCells,
            Self::GetGenome(_) => QueryId::GetGenome,
            Self::DisassembleGenome(_) => QueryId::DisassembleGenome,
            Self::GetCheckpoints(_) => QueryId::GetCheckpoints,
            Self::GetCheckpoint(_) => QueryId::GetCheckpoint,
            Self::GetJob(_) => QueryId::GetJob,
            Self::GetCapabilities => QueryId::GetCapabilities,
            Self::GetTrace(_) => QueryId::GetTrace,
        }
    }

    pub(crate) fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::GetWorldSummary(q) => q.snapshot.encode_into(enc)?,
            Self::GetCell(q) => {
                q.snapshot.encode_into(enc)?;
                enc.write_u64(q.cell_id);
            }
            Self::GetCells(q) => {
                q.snapshot.encode_into(enc)?;
                match q.bounds {
                    Some(bounds) => {
                        enc.write_option_tag(true);
                        bounds.encode_into(enc)?;
                    }
                    None => enc.write_option_tag(false),
                }
                q.page.encode_into(enc)?;
            }
            Self::GetGenome(q) => q.genome.encode_into(enc),
            Self::DisassembleGenome(q) => q.genome.encode_into(enc),
            Self::GetCheckpoints(q) => {
                enc.write_raw(q.branch_id.as_bytes());
                q.page.encode_into(enc)?;
            }
            Self::GetCheckpoint(q) => {
                enc.write_digest(q.checkpoint_id.as_digest());
            }
            Self::GetJob(q) => {
                enc.write_u64(q.job_id.as_u64());
            }
            Self::GetCapabilities => {}
            Self::GetTrace(q) => {
                enc.write_u64(q.subscription_id.as_u64());
                q.page.encode_into(enc)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn decode_query_payload(
    dec: &mut Decoder<'_>,
    id: QueryId,
) -> Result<SimQueryV1, ProtocolError> {
    Ok(match id {
        QueryId::GetWorldSummary => SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot: SnapshotRefV1::decode_from(dec)?,
        }),
        QueryId::GetCell => {
            let snapshot = SnapshotRefV1::decode_from(dec)?;
            let cell_id = dec.read_u64()?;
            SimQueryV1::GetCell(GetCellQueryV1 { snapshot, cell_id })
        }
        QueryId::GetCells => {
            let snapshot = SnapshotRefV1::decode_from(dec)?;
            let bounds = if dec.read_option_tag()? {
                Some(CellBoundsV1::decode_from(dec)?)
            } else {
                None
            };
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot,
                bounds,
                page,
            })
        }
        QueryId::GetGenome => SimQueryV1::GetGenome(GetGenomeQueryV1 {
            genome: GenomeRefV1::decode_from(dec)?,
        }),
        QueryId::DisassembleGenome => SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
            genome: GenomeRefV1::decode_from(dec)?,
        }),
        QueryId::GetCheckpoints => {
            let branch_id = read_branch_id(dec)?;
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 { branch_id, page })
        }
        QueryId::GetCheckpoint => SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 {
            checkpoint_id: read_checkpoint_id(dec)?,
        }),
        QueryId::GetJob => SimQueryV1::GetJob(GetJobQueryV1 {
            job_id: JobId(dec.read_u64()?),
        }),
        QueryId::GetCapabilities => SimQueryV1::GetCapabilities,
        QueryId::GetTrace => {
            let subscription_id = SubscriptionId(dec.read_u64()?);
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id,
                page,
            })
        }
    })
}

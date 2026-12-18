//! Read-only gateway client over an in-process `SimHost`.
//!
//! Every request constructed here is a `SimRequestV1` carrying a
//! `SimQueryV1`; commands are never constructed by this crate.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;

use vitagene_protocol::sim::{
    CapabilitiesV1, CellBoundsV1, CellDetailsV1, CellPageResultV1, DisassembleGenomeQueryV1,
    DisassemblyResultV1, GenomeRefV1, GenomeResultV1, GetCellQueryV1, GetCellsQueryV1,
    GetGenomeQueryV1, GetWorldSummaryQueryV1, PageRequestV1, SimErrorV1, SimQueryV1,
    SimReplyBodyV1, SimReplyResultV1, SimReplyV1, SimRequestV1, SnapshotRefV1, WorldSummaryV1,
};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_scheduler::SimHost;

use crate::error::AdapterError;
use crate::limits::{LaunchInfo, REQUEST_TIMEOUT};

/// Fixed gateway session ID used by the adapter's internal read-only requests.
/// Requests are serialized per adapter, so a deterministic session ID plus a
/// monotonically increasing request ID keeps `request_id` unique.
pub const GATEWAY_SESSION_ID: u128 = 1;

/// Result of the discovery query used to bind subsequent queries to the
/// current committed snapshot.
#[derive(Debug, Clone)]
pub struct ObservedSnapshot {
    pub snapshot: SnapshotRefV1,
    pub capabilities: CapabilitiesV1,
}

/// Thread-safe read-only client around `SimHost`.
pub struct WorldGateway {
    host: Arc<SimHost>,
    launch: LaunchInfo,
    next_request_id: Mutex<u128>,
}

impl WorldGateway {
    /// Wraps an in-process host together with its launch configuration summary.
    pub fn new(host: SimHost, launch: LaunchInfo) -> Self {
        Self {
            host: Arc::new(host),
            launch,
            next_request_id: Mutex::new(1),
        }
    }

    pub fn launch(&self) -> &LaunchInfo {
        &self.launch
    }

    pub fn world_id(&self) -> WorldId {
        self.host.world_id()
    }

    pub fn world_id_hex(&self) -> String {
        self.host.world_id().to_hex()
    }

    pub fn branch_id(&self) -> BranchId {
        self.host.branch_id()
    }

    pub fn world_epoch(&self) -> u64 {
        self.host.world_epoch()
    }

    fn next_request_id(&self) -> u128 {
        let mut guard = self
            .next_request_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = *guard;
        *guard = guard.wrapping_add(1);
        if *guard == 0 {
            *guard = 1;
        }
        id
    }

    fn request_with_timeout(&self, request: SimRequestV1) -> Result<SimReplyV1, AdapterError> {
        let host = Arc::clone(&self.host);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("vitagene-mcp-query".to_owned())
            .spawn(move || {
                let result = host.request(request);
                let _ = reply_tx.send(result);
            })
            .map_err(|error| {
                AdapterError::internal(format!("failed to spawn query worker: {error}"))
            })?;

        match reply_rx.recv_timeout(REQUEST_TIMEOUT) {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(error)) => Err(AdapterError::from_sim_error(error)),
            Err(RecvTimeoutError::Timeout) => Err(AdapterError::timeout(format!(
                "Simulation Gateway did not reply within {} ms",
                REQUEST_TIMEOUT.as_millis()
            ))),
            Err(RecvTimeoutError::Disconnected) => {
                Err(AdapterError::internal("query worker disconnected"))
            }
        }
    }

    fn send_query_reply(
        &self,
        query: SimQueryV1,
        envelope_revision: u64,
    ) -> Result<SimReplyV1, AdapterError> {
        let request = SimRequestV1::query(
            self.next_request_id(),
            GATEWAY_SESSION_ID,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            envelope_revision,
            query,
        );
        let reply = self.request_with_timeout(request)?;
        match &reply.body {
            SimReplyBodyV1::Result(_) => Ok(reply),
            SimReplyBodyV1::Error(error) => Err(AdapterError::from_sim_error(error.clone())),
            SimReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a read-only query",
            )),
        }
    }

    fn send_query(
        &self,
        query: SimQueryV1,
        envelope_revision: u64,
    ) -> Result<SimReplyResultV1, AdapterError> {
        match self.send_query_reply(query, envelope_revision)?.body {
            SimReplyBodyV1::Result(result) => Ok(result),
            SimReplyBodyV1::Error(error) => Err(AdapterError::from_sim_error(error)),
            SimReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a read-only query",
            )),
        }
    }

    /// Reads current gateway capabilities and derives the committed snapshot
    /// binding from the reply envelope (which carries `revision` and the tick
    /// at which the query was accepted).
    pub fn observe_snapshot(&self) -> Result<ObservedSnapshot, AdapterError> {
        let reply = self.send_query_reply(SimQueryV1::GetCapabilities, 0)?;
        let Some(tick) = reply.accepted_at_tick else {
            return Err(AdapterError::internal(
                "GetCapabilities reply is missing accepted_at_tick",
            ));
        };
        let snapshot = SnapshotRefV1 {
            world_epoch: reply.world_epoch,
            branch_id: reply.branch_id,
            tick,
            revision: reply.revision,
            snapshot_token: None,
        };
        let SimReplyBodyV1::Result(result) = reply.body else {
            return Err(AdapterError::internal(
                "GetCapabilities reply does not carry a result",
            ));
        };
        let SimReplyResultV1::Capabilities(capabilities) = result else {
            return Err(AdapterError::internal(
                "GetCapabilities reply carried an unexpected result variant",
            ));
        };
        Ok(ObservedSnapshot {
            snapshot,
            capabilities,
        })
    }

    pub fn get_world_summary(
        &self,
        observed: &ObservedSnapshot,
    ) -> Result<WorldSummaryV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: observed.snapshot.clone(),
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::WorldSummary(summary) => Ok(summary),
            _ => Err(AdapterError::internal(
                "GetWorldSummary reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_cell(
        &self,
        observed: &ObservedSnapshot,
        cell_id: u64,
    ) -> Result<CellDetailsV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: observed.snapshot.clone(),
                cell_id,
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Cell(cell) => Ok(cell),
            _ => Err(AdapterError::internal(
                "GetCell reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_cells(
        &self,
        observed: &ObservedSnapshot,
        bounds: Option<CellBoundsV1>,
        page: PageRequestV1,
    ) -> Result<CellPageResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: observed.snapshot.clone(),
                bounds,
                page,
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Cells(page) => Ok(page),
            _ => Err(AdapterError::internal(
                "GetCells reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_genome(
        &self,
        observed: &ObservedSnapshot,
        genome: GenomeRefV1,
    ) -> Result<GenomeResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetGenome(GetGenomeQueryV1 { genome }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Genome(genome) => Ok(genome),
            _ => Err(AdapterError::internal(
                "GetGenome reply carried an unexpected result variant",
            )),
        }
    }

    pub fn disassemble_genome(
        &self,
        observed: &ObservedSnapshot,
        genome: GenomeRefV1,
    ) -> Result<DisassemblyResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 { genome }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Disassembly(disassembly) => Ok(disassembly),
            _ => Err(AdapterError::internal(
                "DisassembleGenome reply carried an unexpected result variant",
            )),
        }
    }
}

/// Maps a transport-level `SimErrorV1` returned by `SimHost::request` into an
/// adapter error (kept for tests and future host adapters).
pub fn gateway_transport_error(error: SimErrorV1) -> AdapterError {
    AdapterError::from_sim_error(error)
}

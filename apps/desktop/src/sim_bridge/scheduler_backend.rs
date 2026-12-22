#[allow(unused_imports)]
use super::*;

/// Honest label for the real scheduler-backed source.
pub const SCHEDULER_SOURCE_LABEL: &str = "VITAGENE SCHEDULER · HEADLESS CORE";

/// Default per-user checkpoint repository directory for the desktop app.
///
/// Windows: `%LOCALAPPDATA%/Vitagene/worlds/<world-id-hex>`.
/// Linux: `$XDG_DATA_HOME/vitagene/worlds/<world-id-hex>` or
/// `~/.local/share/vitagene/worlds/<world-id-hex>`.
/// `VITAGENE_DATA_DIR` overrides the data root exactly. The directory is
/// checked/created as writable; there is no silent temp fallback (temp is only
/// used with the explicit `VITAGENE_ALLOW_TEMP_DATA_DIR=1` test flag).
pub fn default_repository_dir() -> Result<PathBuf, crate::data_dir::DataDirError> {
    let env = crate::data_dir::DataDirEnv::current();
    let dir =
        crate::data_dir::resolve_repository_dir(&env, &vitagene_scheduler::HOST_WORLD_ID.to_hex())?;
    crate::data_dir::ensure_writable_dir(&dir)?;
    Ok(dir)
}

#[allow(dead_code)]
pub(super) fn default_repository_dir_from(
    platform: crate::data_dir::DataPlatform,
    local_app_data: Option<std::ffi::OsString>,
    xdg_data_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    temp_dir: PathBuf,
    allow_temp_for_tests: bool,
) -> Result<PathBuf, crate::data_dir::DataDirError> {
    let env = crate::data_dir::DataDirEnv {
        platform: Some(platform),
        explicit_data_dir: None,
        local_app_data,
        xdg_data_home,
        home,
        allow_temp_for_tests,
        temp_dir,
    };
    crate::data_dir::resolve_repository_dir(&env, &vitagene_scheduler::HOST_WORLD_ID.to_hex())
}

/// Real frame-source adapter over a [`SimHost`] worker thread.
///
/// Commands and queries are forwarded as protocol [`SimRequestV1`] envelopes;
/// replies become protocol results/errors and full frames are drained from the
/// host's coalesced latest-frame slot. All blocking waits happen on the bridge
/// worker thread (never on the UI thread); the host worker owns the
/// [`vitagene_scheduler::Simulation`].
pub struct SchedulerBackend {
    pub(super) host: Arc<SimHost>,
    desktop_link: Option<vitagene_mcp::desktop::DesktopLink>,
    last_publication: FramePublicationStats,
    pub(super) world_id: WorldId,
    pub(super) branch_id: BranchId,
    pub(super) world_epoch: u64,
    pub(super) revision: u64,
    pub(super) session_id: u128,
    pub(super) next_request_id: u128,
    pub(super) checkpoint_support: CheckpointSupport,
    /// Read-only diagnostics handle on the repository directory supplied to
    /// the host (VIT-71 World Browser). `None` for hosts without a repository.
    pub(super) diagnostics_repo: Option<WorldRepository>,
}

impl SchedulerBackend {
    /// Spawns the real scheduler host with the default Genesis G0 world and
    /// **no** checkpoint repository (kept for tests/diagnostics; checkpoint
    /// commands fail honestly with `CheckpointUnavailable`).
    #[allow(dead_code)]
    pub fn connect() -> Result<Self, SimErrorV1> {
        let host = SimHost::spawn_default()?;
        Ok(Self::from_host(host))
    }

    /// Spawns the real scheduler host backed by a `WorldRepository` opened at
    /// `dir`. If the catalog/directory cannot be opened, falls back to the
    /// same real host without a repository and records an honest
    /// `CheckpointSupport::Unavailable` reason (never panics).
    pub fn connect_with_repository_dir(dir: &Path) -> Result<Self, SimErrorV1> {
        match WorldRepository::open(dir) {
            Ok(repository) => {
                // Second read-only handle for World Browser diagnostics. If
                // it cannot be opened the host still runs; diagnostics report
                // an honest CheckpointUnavailable instead of faking data.
                let diagnostics_repo = WorldRepository::open(dir).ok();
                let host = SimHost::spawn_default_with_repository(repository)?;
                Ok(Self::from_host(host)
                    .with_checkpoint_support(CheckpointSupport::Available {
                        directory: dir.display().to_string(),
                    })
                    .with_diagnostics_repo(diagnostics_repo))
            }
            Err(error) => {
                let host = SimHost::spawn_default()?;
                Ok(
                    Self::from_host(host).with_checkpoint_support(CheckpointSupport::Unavailable(
                        format!(
                            "checkpoint repository open failed at {}: {error}",
                            dir.display()
                        ),
                    )),
                )
            }
        }
    }

    /// Connects the real host to the desktop "living world" startup preset
    /// with a mixed roster and periodic light. Checkpoint repository handling mirrors
    /// [`Self::connect_with_repository_dir`], including honest `Unavailable`
    /// fallback when the catalog cannot be opened.
    pub fn connect_living_with_repository_dir(dir: &Path) -> Result<Self, SimErrorV1> {
        let plan = crate::scenario_launch::PreparedScenarioLaunch::startup()
            .map_err(|detail| sim_error(SimErrorCode::InvalidPayload, false, detail))?;
        let sim = plan
            .build_simulation()
            .map_err(|detail| sim_error(SimErrorCode::InvalidPayload, false, detail))?;
        if sim.config().ruleset.uses_gas_cycle()
            || plan.scenario_id == crate::game_modes::ScenarioId::GuardedLagoon
        {
            eprintln!(
                "[vitagene-desktop] scenario={} ruleset={} founders={} tick={} start_paused={}",
                plan.scenario_id.id(),
                sim.config().ruleset as u32,
                sim.config().initial_cells,
                sim.tick().get(),
                crate::scenario_launch::StartupOptions::current().start_paused,
            );
        }
        match WorldRepository::open(dir) {
            Ok(repository) => {
                let diagnostics_repo = WorldRepository::open(dir).ok();
                let host = SimHost::spawn_with_repository(
                    sim,
                    vitagene_scheduler::HOST_WORLD_ID,
                    vitagene_scheduler::HOST_BRANCH_ID,
                    vitagene_scheduler::HOST_WORLD_EPOCH,
                    repository,
                )?;
                Ok(Self::from_host(host)
                    .with_checkpoint_support(CheckpointSupport::Available {
                        directory: dir.display().to_string(),
                    })
                    .with_diagnostics_repo(diagnostics_repo))
            }
            Err(error) => {
                let host = SimHost::spawn(sim)?;
                Ok(
                    Self::from_host(host).with_checkpoint_support(CheckpointSupport::Unavailable(
                        format!(
                            "checkpoint repository open failed at {}: {error}",
                            dir.display()
                        ),
                    )),
                )
            }
        }
    }

    /// Wraps a host that was just spawned over an opened checkpoint
    /// repository directory (new-world launch flow), attaching both the
    /// checkpoint support label and the read-only diagnostics repository.
    pub fn from_host_with_repository_dir(host: SimHost, dir: &Path) -> Self {
        let diagnostics_repo = WorldRepository::open(dir).ok();
        Self::from_host(host)
            .with_checkpoint_support(CheckpointSupport::Available {
                directory: dir.display().to_string(),
            })
            .with_diagnostics_repo(diagnostics_repo)
    }

    /// Wraps an already-spawned host (tests/custom worlds). Reports
    /// checkpoint persistence as Unavailable unless overridden with
    /// [`SchedulerBackend::with_checkpoint_support`].
    pub fn from_host(host: SimHost) -> Self {
        host.enable_extinction_watch();
        let host = Arc::new(host);
        crate::lan::attach(&host);
        let world_id = host.world_id();
        let branch_id = host.branch_id();
        let world_epoch = host.world_epoch();
        Self {
            desktop_link: vitagene_mcp::desktop::DesktopLink::publish(&host),
            host,
            last_publication: FramePublicationStats::default(),
            world_id,
            branch_id,
            world_epoch,
            revision: 0,
            session_id: 0x5649_5441_4745_4E45,
            next_request_id: 1,
            checkpoint_support: CheckpointSupport::Unavailable(
                "scheduler host was started without a checkpoint repository".to_owned(),
            ),
            diagnostics_repo: None,
        }
    }

    /// Explicit checkpoint support metadata (for tests that build a host with
    /// a custom repository configuration).
    pub fn with_checkpoint_support(mut self, support: CheckpointSupport) -> Self {
        self.checkpoint_support = support;
        self
    }

    pub(super) fn with_diagnostics_repo(mut self, repo: Option<WorldRepository>) -> Self {
        self.diagnostics_repo = repo;
        self
    }

    pub(super) fn world_diagnostics(
        &mut self,
        op: WorldDiagnosticsOp,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let Some(repo) = self.diagnostics_repo.as_ref() else {
            let detail = self
                .checkpoint_support
                .unavailable_reason()
                .unwrap_or("repository diagnostics handle is unavailable")
                .to_owned();
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                detail,
            )));
        };
        run_world_diagnostics(repo, &op)
    }

    pub(super) fn ai_activity(
        &mut self,
        op: AiActivityOp,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let Some(repo) = self.diagnostics_repo.as_ref() else {
            let detail = self
                .checkpoint_support
                .unavailable_reason()
                .unwrap_or("repository diagnostics handle is unavailable")
                .to_owned();
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                detail,
            )));
        };
        run_ai_activity(repo, op).map(|result| V2BridgeResult::AiActivity(Box::new(result)))
    }

    pub(super) fn checkpoint_unavailable_error(&self) -> Option<SimErrorV1> {
        match &self.checkpoint_support {
            CheckpointSupport::Available { .. } => None,
            CheckpointSupport::Unavailable(reason) => Some(sim_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                reason.clone(),
            )),
        }
    }

    pub(super) fn next_request_id(&mut self) -> u128 {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        request_id
    }

    pub(super) fn observe_frame(&mut self, frame: &SimFrameV1) {
        self.world_id = frame.world_id;
        self.branch_id = frame.branch_id;
        self.world_epoch = frame.world_epoch;
        if frame.revision >= self.revision {
            self.revision = frame.revision;
        }
    }

    pub(super) fn update_reply_context(&mut self, reply: &SimReplyV1) {
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
    }

    pub(super) fn interpret_reply(
        &mut self,
        reply: SimReplyV1,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        self.update_reply_context(&reply);
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match reply.body {
                SimReplyBodyV1::Error(error) => Err(error),
                other => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed reply without error body: {other:?}"),
                )),
            },
            _ => match reply.body {
                SimReplyBodyV1::Result(result) => Ok(result),
                SimReplyBodyV1::Empty => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!(
                        "reply status {:?} carried an empty body for message_type 0x{:04x}",
                        reply.status, reply.message_type
                    ),
                )),
                SimReplyBodyV1::Error(error) => Err(error),
            },
        }
    }

    pub(super) fn interpret_reply_optional(
        &mut self,
        reply: SimReplyV1,
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        self.update_reply_context(&reply);
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match reply.body {
                SimReplyBodyV1::Error(error) => Err(error),
                other => Err(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed reply without error body: {other:?}"),
                )),
            },
            _ => match reply.body {
                SimReplyBodyV1::Result(result) => Ok(Some(result)),
                SimReplyBodyV1::Empty => Ok(None),
                SimReplyBodyV1::Error(error) => Err(error),
            },
        }
    }

    pub(super) fn drain_frame(&mut self, emit: &mut dyn FnMut(SourceOutput)) {
        let (frame, stats, observations) = self.host.take_latest_frame_with_observations();
        if self.last_publication != stats {
            self.last_publication = stats;
            emit(SourceOutput::HostPublicationStats(stats));
        }
        if let Some(frame) = frame {
            self.observe_frame(&frame);
            emit(match observations {
                Some(report) => SourceOutput::FrameWithObservations(frame, report),
                None => SourceOutput::Frame(frame),
            });
        }
    }

    pub(super) fn drain_events(&mut self, emit: &mut dyn FnMut(SourceOutput)) {
        let events = self.host.drain_events();
        if let Some(link) = &self.desktop_link {
            link.broadcast(&events);
        }
        for event in events {
            emit(SourceOutput::Event(event));
        }
    }

    pub(super) fn v2_envelope(
        &self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
    ) -> SimV2Request {
        SimV2Request {
            protocol_major: 2,
            protocol_minor: 0,
            request_id,
            session_id: self.session_id,
            claimed_actor,
            skill,
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            revision: self.revision,
            payload,
        }
    }

    pub(super) fn interpret_v2_reply(
        &mut self,
        reply: SimV2Reply,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        if let Err(error) = reply.validate() {
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                format!("host produced an invalid SimV2Reply: {error}"),
            )));
        }
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match &reply.body {
                SimV2ReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                other => Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed v2 reply without error body: {other:?}"),
                ))),
            },
            _ => match &reply.body {
                SimV2ReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                _ => Ok(V2BridgeResult::Host(Box::new(reply))),
            },
        }
    }

    pub(super) fn interpret_v2_query_reply(
        &mut self,
        reply: SimV2QueryReply,
    ) -> Result<V2BridgeResult, V2BridgeError> {
        if let Err(error) = reply.validate() {
            return Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                format!("host produced an invalid SimV2QueryReply: {error}"),
            )));
        }
        if reply.branch_id == self.branch_id && reply.world_epoch == self.world_epoch {
            if reply.revision >= self.revision {
                self.revision = reply.revision;
            }
        } else {
            self.branch_id = reply.branch_id;
            self.world_epoch = reply.world_epoch;
            self.revision = reply.revision;
        }
        match reply.status {
            SimStatus::Rejected | SimStatus::Failed => match &reply.body {
                SimV2QueryReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                other => Err(V2BridgeError::Sim(sim_error(
                    SimErrorCode::Internal,
                    false,
                    format!("rejected/failed v2 query reply without error body: {other:?}"),
                ))),
            },
            _ => match &reply.body {
                SimV2QueryReplyBodyV1::Error(error) => Err(V2BridgeError::V2(error.clone())),
                SimV2QueryReplyBodyV1::Empty => Ok(V2BridgeResult::V2Query(Box::new(reply))),
                SimV2QueryReplyBodyV1::Result(result) => match result {
                    SimV2QueryResultV1::Analytics(view) => {
                        Ok(V2BridgeResult::Analytics(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Milestones(view) => {
                        Ok(V2BridgeResult::Milestones(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Lineage(view) => {
                        Ok(V2BridgeResult::Lineage(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Branches(view) => {
                        Ok(V2BridgeResult::Branches(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Organism(view) => {
                        Ok(V2BridgeResult::Organism(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::FieldTiles(view) => {
                        Ok(V2BridgeResult::FieldTiles(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::CellVm(view) => {
                        Ok(V2BridgeResult::CellVm(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::TraceV2(view) => {
                        Ok(V2BridgeResult::TraceV2(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::Phenotype(view) => {
                        Ok(V2BridgeResult::Phenotype(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::PhenotypeTable(view) => {
                        Ok(V2BridgeResult::PhenotypeTable(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::CellScorecard(page)
                    | SimV2QueryResultV1::GenomeLeaderboard(page)
                    | SimV2QueryResultV1::GenomeScorecard(page) => {
                        Ok(V2BridgeResult::Leaderboard(Box::new((**page).clone())))
                    }
                    SimV2QueryResultV1::LineageHead(view) => {
                        Ok(V2BridgeResult::LineageHead(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::LineageMap(view) => {
                        Ok(V2BridgeResult::LineageMap(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::LineageJournal(view) => {
                        Ok(V2BridgeResult::LineageJournal(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::GenomeComparison(view) => {
                        Ok(V2BridgeResult::GenomeComparison(Box::new((**view).clone())))
                    }
                    SimV2QueryResultV1::PromoterEvaluation(view) => Ok(
                        V2BridgeResult::PromoterEvaluation(Box::new((**view).clone())),
                    ),
                    SimV2QueryResultV1::LineageRelationship(view) => Ok(
                        V2BridgeResult::LineageRelationship(Box::new((**view).clone())),
                    ),
                    other => Err(V2BridgeError::Sim(sim_error(
                        SimErrorCode::Internal,
                        false,
                        format!("unsupported v2 query result: {other:?}"),
                    ))),
                },
            },
        }
    }
}

impl FrameSource for SchedulerBackend {
    fn expand_territory(&mut self, side: u8, epoch: u64) -> Result<(u64, u64), SimErrorV1> {
        let context = self.host.trusted_ui_context();
        let result = self.host.expand_territory(&context, side, epoch)?;
        self.branch_id = result.branch_id;
        self.world_epoch = result.world_epoch;
        self.revision = result.revision;
        Ok((result.tick, result.revision))
    }

    fn world_configuration(
        &self,
    ) -> Option<(
        BranchId,
        u64,
        Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>,
    )> {
        self.host.world_configuration()
    }

    fn label(&self) -> &'static str {
        SCHEDULER_SOURCE_LABEL
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        let is_checkpoint = matches!(
            command,
            SimCommandV1::Save(_) | SimCommandV1::Restore(_) | SimCommandV1::Fork(_)
        );
        if is_checkpoint && let Some(error) = self.checkpoint_unavailable_error() {
            self.drain_frame(emit);
            self.drain_events(emit);
            return Err(error);
        }
        let request_id = self.next_request_id();
        let request = SimRequestV1::command(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            command,
        );
        let reply = self.host.request(request)?;
        let result = self.interpret_reply(reply)?;
        // State-changing commands (SubscribeFrames, RequestKeyframe, Play,
        // Pause, Step, Restore/Fork) publish an immediate Full frame on the
        // host; forward it into the bridge's validation/coalescing pipeline.
        self.drain_frame(emit);
        self.drain_events(emit);
        Ok(result)
    }

    fn apply_query(&mut self, query: SimQueryV1) -> Result<SimReplyResultV1, SimErrorV1> {
        if matches!(
            query,
            SimQueryV1::GetCheckpoints(_) | SimQueryV1::GetCheckpoint(_) | SimQueryV1::GetJob(_)
        ) && let Some(error) = self.checkpoint_unavailable_error()
        {
            return Err(error);
        }
        let request_id = self.next_request_id();
        let request = SimRequestV1::query(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            query,
        );
        let reply = self.host.request(request)?;
        self.interpret_reply(reply)
    }

    fn poll(&mut self, _elapsed: Duration, emit: &mut dyn FnMut(SourceOutput)) {
        // The scheduler host owns wall-clock tick/frame pacing; polling just
        // drains its coalesced latest Full frame and observational events.
        self.drain_frame(emit);
        self.drain_events(emit);
    }

    fn poll_rate_hz(&self, requested_hz: u16) -> u16 {
        // The host publishes frames on its own timer at the subscription rate.
        // Polling at the same rate makes the bridge race that timer and miss
        // single frames (spurious FrameGap + alpha snap); polling 4x faster
        // drains every published frame while the UI keeps latest-wins
        // coalescing. Kept bounded so tests can exercise small rates.
        requested_hz.max(1).saturating_mul(4).min(240)
    }

    fn apply_debug_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        let request_id = self.next_request_id();
        let request = SimRequestV1::command(
            request_id,
            self.session_id,
            self.world_id,
            self.branch_id,
            self.world_epoch,
            self.revision,
            command,
        );
        let reply = self.host.request(request)?;
        let result = self.interpret_reply_optional(reply)?;
        self.drain_frame(emit);
        self.drain_events(emit);
        Ok(result)
    }

    fn checkpoint_support(&self) -> CheckpointSupport {
        self.checkpoint_support.clone()
    }

    fn apply_v2_request(
        &mut self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let request = self.v2_envelope(request_id, claimed_actor, skill, payload);
        let reply = self.host.request_v2(request);
        let result = match reply {
            Ok(reply) => self.interpret_v2_reply(reply),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_query(
        &mut self,
        request_id: u128,
        payload: SimV2QueryPayloadV1,
        mode: V2QueryMode,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let snapshot = payload.snapshot();
        let request = SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: payload.query_id().protocol_minor(),
            request_id,
            session_id: self.session_id,
            world_id: self.world_id,
            branch_id: snapshot.branch_id,
            world_epoch: snapshot.world_epoch,
            revision: snapshot.revision,
            payload,
        };
        let reply = if mode == V2QueryMode::LatestVisual {
            self.host
                .request_v2_query_latest(request)
                .map(|reply| SimV2QueryMessage::Reply(Box::new(reply)))
        } else {
            self.host
                .request_v2_query_message(SimV2QueryMessage::Request(Box::new(request)))
        };
        let result = match reply {
            Ok(SimV2QueryMessage::Reply(reply)) => self.interpret_v2_query_reply(*reply),
            Ok(SimV2QueryMessage::Request(_)) => Err(V2BridgeError::Sim(sim_error(
                SimErrorCode::Internal,
                false,
                "host returned a query Request where a Reply was expected",
            ))),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_trusted_approve(
        &mut self,
        request_id: u128,
        request: ApproveProposalV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let actor = request.approver.clone();
        let envelope = self.v2_envelope(
            request_id,
            actor,
            None,
            SimV2RequestPayloadV1::Approve(Box::new(request)),
        );
        let context = self.host.trusted_ui_context();
        let reply = self.host.request_v2_trusted_ui(&context, envelope);
        let result = match reply {
            Ok(reply) => self.interpret_v2_reply(reply),
            Err(error) => Err(V2BridgeError::Sim(error)),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }

    fn apply_v2_admin(
        &mut self,
        op: V2AdminOp,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let world_id = self.world_id;
        let branch_id = self.branch_id;
        let result = match op {
            V2AdminOp::GetProposal(id) => self
                .host
                .get_proposal(id)
                .map(|proposal| V2BridgeResult::Proposal(Box::new(proposal)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetProposalPayload(id) => self
                .host
                .get_proposal_payload(id)
                .map(|payload| V2BridgeResult::ProposalPayload(Box::new(payload)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::ListProposals => self
                .host
                .list_proposals(world_id, branch_id)
                .map(V2BridgeResult::Proposals)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeProposal(id) => self
                .host
                .revoke_proposal(id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetApproval(id) => self
                .host
                .get_approval(id)
                .map(|approval| V2BridgeResult::Approval(Box::new(approval)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeApproval(id) => self
                .host
                .revoke_approval(id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::QueryProvenance(filter) => self
                .host
                .query_provenance(filter)
                .map(V2BridgeResult::Provenance)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetProvenance(id) => self
                .host
                .get_provenance(id)
                .map(|row| V2BridgeResult::ProvenanceRow(Box::new(row)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::ListCapabilities(query) => self
                .host
                .list_capabilities(query)
                .map(V2BridgeResult::Capabilities)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GrantCapabilityForActor {
                actor,
                capability,
                expires_at_tick,
                max_uses,
            } => self
                .host
                .grant_capability_for_actor(actor, capability, expires_at_tick, max_uses)
                .map(|grant| V2BridgeResult::Grant(Box::new(grant)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::RevokeCapability(grant_id) => self
                .host
                .revoke_capability(&grant_id)
                .map(|()| V2BridgeResult::Ack)
                .map_err(V2BridgeError::Sim),
            V2AdminOp::SetQuotaLimits {
                scope,
                unit,
                soft_limit,
                hard_limit,
            } => self
                .host
                .set_quota_limits(&scope, &unit, soft_limit, hard_limit)
                .map(|account| V2BridgeResult::Quota(Box::new(account)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetQuotaAccount { scope, unit } => self
                .host
                .get_quota_account(&scope, &unit)
                .map(|account| V2BridgeResult::Quota(Box::new(account)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::GetIdempotency(key) => self
                .host
                .get_idempotency(&key)
                .map(|record| V2BridgeResult::Idempotency(record.map(Box::new)))
                .map_err(V2BridgeError::Sim),
            V2AdminOp::WorldDiagnostics(op) => self.world_diagnostics(op),
            V2AdminOp::AiActivity(op) => self.ai_activity(op),
            V2AdminOp::StateHash => self
                .host
                .state_hash()
                .map(V2BridgeResult::StateHash)
                .map_err(V2BridgeError::Sim),
        };
        self.drain_frame(emit);
        self.drain_events(emit);
        result
    }
}

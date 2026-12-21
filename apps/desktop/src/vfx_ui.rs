//! Desktop VFX player: delivers protocol VFX events into
//! `vitagene_render::fx` and keeps the ghost-pose cache used for death effects
//! (ADR-0025, docs/18 §3–6, VIT-164).
//!
//! This module is deliberately UI-local and GPUI-free: it only depends on
//! protocol DTOs and the headless `vitagene_render::fx` timeline. The
//! `WorldViewport` element paints the resulting [`FxFrameOutput`].

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use vitagene_protocol::sim::{
    AttackKindV1, CellDamageEventV1, CellTransferEventV1, DamageKindV1, FrameCellV1,
    SimEventPayloadV1, SimEventV1, SimFrameV1, TransmissionFireEventV1,
};
use vitagene_protocol::snapshot_v2::WorldGeometryV2;
use vitagene_render::fixed_to_f32;
use vitagene_render::frame::ViewFrame;
use vitagene_render::fx::{
    FxAttackEvent, FxAttackKind, FxClock, FxConfig, FxDamageEvent, FxDamageKind, FxDeathCause,
    FxDeathEvent, FxDescriptor, FxEvent, FxEventId, FxEventKind, FxEventType, FxFrameOutput,
    FxIngestStatus, FxLodTier, FxSceneSource, FxSignalEmitEvent, FxTimeline, FxTransferEvent,
    FxTransmissionFireEvent, FxTransmissionImpulseEvent, FxTransmissionPlasticityEvent,
    FxUnavailableEffect, FxUnavailableReason, FxUpdateOptions, FxWorldSize,
};

use crate::sim_bridge::VfxEventBatch;

/// Maximum number of remembered unavailable records for the diagnostics log.
const MAX_RECENT_UNAVAILABLE: usize = 64;
/// Maximum number of remembered death causes (bounded so a long-lived world
/// cannot grow the map without bound).
const MAX_REMEMBERED_DEATHS: usize = 4096;
/// Deterministic synthetic event sequence bit so synthetic ghosts never collide
/// with simulator event sequences.
const SYNTHETIC_SEQUENCE_BIT: u64 = 1 << 63;

/// Last rendered cell pose used to draw a death ghost (world units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostPose {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

impl GhostPose {
    /// Extracts a finite, positive-radius pose from a committed frame cell.
    pub fn from_frame_cell(cell: &FrameCellV1) -> Option<Self> {
        let x = fixed_to_f32(cell.x_q16_16);
        let y = fixed_to_f32(cell.y_q16_16);
        let radius = fixed_to_f32(cell.radius_q16_16);
        if x.is_finite() && y.is_finite() && radius.is_finite() && radius > 0.0 {
            Some(Self { x, y, radius })
        } else {
            None
        }
    }
}

fn hash_id16(bytes: &[u8; 16]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn protocol_attack_kind(kind: AttackKindV1) -> FxAttackKind {
    match kind {
        AttackKindV1::Puncture => FxAttackKind::Puncture,
        AttackKindV1::Digest => FxAttackKind::Digest,
    }
}

fn protocol_damage_kind(kind: DamageKindV1) -> FxDamageKind {
    match kind {
        DamageKindV1::Contact => FxDamageKind::Contact,
        DamageKindV1::Toxin => FxDamageKind::Toxin,
        DamageKindV1::Photo => FxDamageKind::Photo,
        DamageKindV1::Thermal => FxDamageKind::Thermal,
        DamageKindV1::Other => FxDamageKind::Other,
    }
}

/// Maps the protocol/career death `cause_code` (`1..=7`) to the render-owned
/// death cause. Code `0` (unspecified) and unknown codes stay explicit unknown
/// causes rather than being guessed into a real cause.
pub fn protocol_death_cause(code: u16) -> FxDeathCause {
    match code {
        1 => FxDeathCause::MaintenanceUnpaid,
        2 => FxDeathCause::MembraneRuptured,
        3 => FxDeathCause::DamageLimitExceeded,
        4 => FxDeathCause::BiomassCollapsed,
        5 => FxDeathCause::Environmental,
        6 => FxDeathCause::ToxinDamage,
        7 => FxDeathCause::UserCommand,
        other => FxDeathCause::Unknown(other),
    }
}

/// Converts a protocol event into a render-owned FX event. Debugger/protocol
/// events outside the VFX stream return `None`. `CellDied` is converted with
/// `pose_available = false`; [`VfxPlayer::ingest_sim_event`] attaches the
/// cached ghost pose when one exists.
pub fn sim_event_to_fx(event: &SimEventV1) -> Option<FxEvent> {
    let id = FxEventId {
        world_id: hash_id16(event.world_id.as_bytes()),
        world_epoch: event.world_epoch,
        branch_id: hash_id16(event.branch_id.as_bytes()),
        tick: event.tick,
        sequence: event.sequence,
    };
    let kind = match &event.payload {
        SimEventPayloadV1::CellAttack(attack) => FxEventKind::Attack(FxAttackEvent {
            source_cell: attack.source_cell,
            target_cell: attack.target_cell,
            kind: protocol_attack_kind(attack.attack_kind),
            damage_applied_raw: i64::from(attack.damage_applied_raw),
            damage_mitigated_raw: i64::from(attack.damage_mitigated_raw),
            energy_received_raw: i64::from(attack.energy_received_raw),
            biomass_raw: i64::from(attack.biomass_raw),
            membrane_raw: i64::from(attack.membrane_raw),
            ruptured: attack.ruptured,
        }),
        SimEventPayloadV1::CellDamage(damage) => {
            FxEventKind::Damage(damage_event_from_protocol(damage))
        }
        SimEventPayloadV1::CellDied(died) => FxEventKind::Death(FxDeathEvent::without_pose(
            died.cell_id,
            protocol_death_cause(died.cause_code),
        )),
        SimEventPayloadV1::CellTransfer(transfer) => {
            FxEventKind::Transfer(transfer_event_from_protocol(transfer))
        }
        SimEventPayloadV1::TransmissionImpulse(impulse) => {
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(
                impulse.source_cell,
                impulse.target_cell,
                impulse.bond_id,
                impulse.due_tick,
                impulse.amplitude_raw,
            ))
        }
        SimEventPayloadV1::TransmissionFire(fire) => {
            FxEventKind::TransmissionFire(fire_event_from_protocol(fire))
        }
        SimEventPayloadV1::TransmissionPlasticity(plasticity) => {
            FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
                plasticity.cell_id,
                plasticity.bond_id,
                i64::from(plasticity.old_weight_raw),
                i64::from(plasticity.new_weight_raw),
                plasticity.strengthened,
                plasticity.energy_spent_raw,
            ))
        }
        SimEventPayloadV1::SignalEmit(signal) => FxEventKind::SignalEmit(FxSignalEmitEvent::new(
            signal.cell_id,
            signal.channel,
            i64::from(signal.strength_raw),
        )),
        _ => return None,
    };
    Some(FxEvent::new(id, kind))
}

fn damage_event_from_protocol(damage: &CellDamageEventV1) -> FxDamageEvent {
    FxDamageEvent {
        target_cell: damage.target_cell,
        kind: protocol_damage_kind(damage.damage_kind),
        requested_raw: i64::from(damage.requested_raw),
        envelope_mitigated_raw: i64::from(damage.envelope_mitigated_raw),
        pigment_mitigated_raw: i64::from(damage.pigment_mitigated_raw),
        reinforcement_mitigated_raw: i64::from(damage.reinforcement_mitigated_raw),
        applied_raw: i64::from(damage.applied_raw),
    }
}

fn transfer_event_from_protocol(transfer: &CellTransferEventV1) -> FxTransferEvent {
    FxTransferEvent::new(
        transfer.source_cell,
        transfer.target_cell,
        transfer.bond_id,
        transfer.substance,
        transfer.amount_raw,
    )
}

fn fire_event_from_protocol(fire: &TransmissionFireEventV1) -> FxTransmissionFireEvent {
    FxTransmissionFireEvent::new(
        fire.cell_id,
        fire.bond_id,
        i64::from(fire.potential_before_raw),
        i64::from(fire.threshold_raw),
        i64::from(fire.potential_after_raw),
    )
}

/// Returns true for protocol events that belong to the ephemeral VFX stream.
pub fn is_vfx_event(event: &SimEventV1) -> bool {
    matches!(
        event.payload,
        SimEventPayloadV1::CellAttack(_)
            | SimEventPayloadV1::CellDamage(_)
            | SimEventPayloadV1::CellTransfer(_)
            | SimEventPayloadV1::TransmissionImpulse(_)
            | SimEventPayloadV1::TransmissionFire(_)
            | SimEventPayloadV1::TransmissionPlasticity(_)
            | SimEventPayloadV1::SignalEmit(_)
            | SimEventPayloadV1::CellDied(_)
    )
}

/// Desktop VFX runtime state: protocol event conversion, timeline, clock,
/// last-frame ghost cache and last rendered output.
pub struct VfxPlayer {
    timeline: FxTimeline,
    config: FxConfig,
    reduced_motion: bool,
    world_size: Option<FxWorldSize>,
    paused: bool,
    tick: u64,
    started_at: Option<Instant>,
    last_now: Option<Instant>,
    /// Effective animation time in milliseconds. Advances by real frame time
    /// scaled by the current simulation speed (`speed_numerator /
    /// speed_denominator`), so 0.5x simulation slows all VFX afterglows and
    /// 2x speeds them up; pause freezes it.
    effective_ms: f64,
    speed_numerator: u32,
    speed_denominator: u32,
    was_paused: bool,
    /// Latest committed frame cells (for death ghost pose lookups).
    current_cells: HashMap<u64, FrameCellV1>,
    /// Previous committed frame cells retained for one frame so a cell that
    /// disappeared with the latest frame still has its last rendered pose.
    previous_cells: HashMap<u64, FrameCellV1>,
    frame_observed: bool,
    selection_cell: Option<u64>,
    selection_pose: Option<GhostPose>,
    /// Bounded lookup for a cell selected after its death was reported.
    deaths_seen: HashMap<u64, (FxEventId, FxDeathCause)>,
    /// Pin the selected pose and cause independently of both rolling caches.
    selected_ghost: Option<(FxEventId, FxDeathEvent)>,
    synthetic_counter: u64,
    last_reset_generation: u64,
    stream_context: Option<(u64, u64, u64)>,
    output: Option<FxFrameOutput>,
    transfer_lanes: HashMap<u64, u16>,
    recent_unavailable: VecDeque<FxUnavailableEffect>,
}

impl Default for VfxPlayer {
    fn default() -> Self {
        Self::new(FxConfig::default())
    }
}

impl VfxPlayer {
    pub fn new(config: FxConfig) -> Self {
        let reduced_motion = config.reduced_motion;
        Self {
            timeline: FxTimeline::new(config.clone()),
            config,
            reduced_motion,
            world_size: None,
            paused: false,
            tick: 0,
            started_at: None,
            last_now: None,
            effective_ms: 0.0,
            speed_numerator: 1,
            speed_denominator: 1,
            was_paused: false,
            current_cells: HashMap::new(),
            previous_cells: HashMap::new(),
            frame_observed: false,
            selection_cell: None,
            selection_pose: None,
            deaths_seen: HashMap::new(),
            selected_ghost: None,
            synthetic_counter: 0,
            last_reset_generation: 0,
            stream_context: None,
            output: None,
            transfer_lanes: HashMap::new(),
            recent_unavailable: VecDeque::new(),
        }
    }

    /// Bind contact vectors to the committed frame's physical extents.
    /// Unknown or walled worlds use the direct screen displacement.
    pub fn set_world_geometry(&mut self, geometry: Option<&WorldGeometryV2>) {
        self.set_world_size(geometry.and_then(|grid| {
            if !grid.boundary_toroidal || grid.cell_size_raw <= 0 {
                return None;
            }
            let extent = |cells: u32| {
                let raw = i64::from(cells) * i64::from(grid.cell_size_raw);
                i32::try_from(raw).ok().map(fixed_to_f32)
            };
            let size = FxWorldSize::new(extent(grid.width_cells)?, extent(grid.height_cells)?);
            size.is_valid().then_some(size)
        }));
    }

    /// Overrides the toroidal world dimensions used for shortest contact
    /// vectors (tests/synthetic scenes may disable wrap with `None`).
    pub fn set_world_size(&mut self, world_size: Option<FxWorldSize>) {
        self.world_size = world_size;
    }

    pub fn world_size(&self) -> Option<FxWorldSize> {
        self.world_size
    }

    /// Updates reduced-motion mode; active effects stay tracked and switch to
    /// static descriptors.
    pub fn set_reduced_motion(&mut self, reduced_motion: bool) {
        if self.reduced_motion != reduced_motion {
            self.reduced_motion = reduced_motion;
            self.timeline.set_reduced_motion(reduced_motion);
        }
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Sets playback state used by [`Self::clock_at`].
    pub fn set_playback(&mut self, paused: bool, tick: u64) {
        let was_paused = self.paused;
        self.paused = paused;
        self.tick = tick;
        if paused && !was_paused {
            self.was_paused = true;
        }
    }

    /// Sets the simulation playback speed ratio used to scale animation time.
    /// Invalid ratios (`0` numerator/denominator) are ignored.
    pub fn set_simulation_speed(&mut self, numerator: u32, denominator: u32) {
        if numerator > 0 && denominator > 0 {
            self.speed_numerator = numerator;
            self.speed_denominator = denominator;
        }
    }

    pub fn simulation_speed(&self) -> (u32, u32) {
        (self.speed_numerator, self.speed_denominator)
    }

    /// Effective animation clock for an animation frame. Raw wall time advances
    /// by the frame delta scaled by the simulation speed; paused intervals are
    /// removed by both the player and the underlying timeline, so effects
    /// freeze on pause and resume without jumping.
    pub fn clock_at(&mut self, now: Instant) -> FxClock {
        if self.started_at.is_none() {
            self.started_at = Some(now);
            self.last_now = Some(now);
            self.effective_ms = 0.0;
        }
        let last = self.last_now.unwrap_or(now);
        if self.paused {
            self.was_paused = true;
        } else if self.was_paused {
            // First running frame after a pause: do not charge the paused
            // wall interval to animation time.
            self.was_paused = false;
        } else if now > last {
            let real_ms = now.saturating_duration_since(last).as_secs_f64() * 1000.0;
            let numerator = f64::from(self.speed_numerator.max(1));
            let denominator = f64::from(self.speed_denominator.max(1));
            let scaled_ms = real_ms * numerator / denominator;
            if scaled_ms.is_finite() && scaled_ms > 0.0 {
                self.effective_ms += scaled_ms;
            }
        }
        self.last_now = Some(now);
        let now_ms = if self.effective_ms.is_finite() && self.effective_ms > 0.0 {
            self.effective_ms.min(u64::MAX as f64) as u64
        } else {
            0
        };
        FxClock {
            now_ms,
            tick: self.tick,
            paused: self.paused,
        }
    }

    /// Records the selected cell and its last captured pose (used for the
    /// persistent selected-death ghost marker and missing-pose fallback).
    pub fn set_selection(&mut self, cell_id: Option<u64>, pose: Option<GhostPose>) {
        if self.selection_cell != cell_id {
            self.clear_selected_ghost();
        }
        self.selection_cell = cell_id;
        self.selection_pose = pose;
    }

    pub fn selected_cell(&self) -> Option<u64> {
        self.selection_cell
    }

    /// Observes a committed frame for the death ghost pose cache.
    pub fn observe_frame(&mut self, frame: &SimFrameV1) {
        self.stream_context = Some((
            hash_id16(frame.world_id.as_bytes()),
            frame.world_epoch,
            hash_id16(frame.branch_id.as_bytes()),
        ));
        self.observe_cells(&frame.cells);
    }

    /// Observes the cells of a committed frame (test/helper seam).
    pub fn observe_cells(&mut self, cells: &[FrameCellV1]) {
        std::mem::swap(&mut self.previous_cells, &mut self.current_cells);
        self.current_cells.clear();
        for cell in cells {
            self.current_cells.insert(cell.cell_id, *cell);
        }
        if self
            .selected_ghost
            .as_ref()
            .is_some_and(|(_, death)| self.current_cells.contains_key(&death.cell_id))
        {
            self.clear_selected_ghost();
        }
        self.frame_observed = true;
    }

    fn ghost_pose_for(&self, cell_id: u64) -> Option<GhostPose> {
        if let Some(cell) = self.current_cells.get(&cell_id) {
            return GhostPose::from_frame_cell(cell);
        }
        if let Some(cell) = self.previous_cells.get(&cell_id) {
            return GhostPose::from_frame_cell(cell);
        }
        if let Some((_, death)) = &self.selected_ghost
            && death.cell_id == cell_id
        {
            return Some(GhostPose {
                x: death.x,
                y: death.y,
                radius: death.radius,
            });
        }
        if self.selection_cell == Some(cell_id) {
            return self.selection_pose;
        }
        None
    }

    fn push_unavailable(
        &mut self,
        event_id: FxEventId,
        event_type: FxEventType,
        reason: FxUnavailableReason,
    ) {
        if self.recent_unavailable.len() >= MAX_RECENT_UNAVAILABLE {
            self.recent_unavailable.pop_front();
        }
        self.recent_unavailable.push_back(FxUnavailableEffect {
            event_id,
            event_type,
            reason,
        });
    }

    fn remember_death(&mut self, id: FxEventId, death: FxDeathEvent) {
        if self.deaths_seen.len() >= MAX_REMEMBERED_DEATHS {
            self.deaths_seen.clear();
        }
        self.deaths_seen.insert(death.cell_id, (id, death.cause));
        if death.pose_available
            && self.config.keep_selected_death_marker
            && (self.selection_cell == Some(death.cell_id)
                || self
                    .selected_ghost
                    .as_ref()
                    .is_some_and(|(_, known)| known.cell_id == death.cell_id))
        {
            self.selected_ghost = Some((id, death));
        }
    }

    /// Ingests one protocol event after attaching cached death ghost pose data.
    pub fn ingest_sim_event(&mut self, event: &SimEventV1) -> Option<FxIngestStatus> {
        let mut fx = sim_event_to_fx(event)?;
        self.stream_context = Some((fx.id.world_id, fx.id.world_epoch, fx.id.branch_id));
        let fact = if let FxEventKind::Death(death) = &mut fx.kind {
            let cell_id = death.cell_id;
            let cause = death.cause;
            if let Some(pose) = self.ghost_pose_for(cell_id) {
                // Rebuild with the cached last-rendered pose; never invent a
                // pose when the cell was never observed. Selection is applied
                // at `update` time via `FxUpdateOptions::selected_cell`.
                let mut rebuilt =
                    FxDeathEvent::with_pose(cell_id, cause, pose.x, pose.y, pose.radius);
                rebuilt.genome = death.genome;
                rebuilt.color = death.color;
                *death = rebuilt;
            }
            Some(death.clone())
        } else {
            None
        };
        let id = fx.id;
        let event_type = fx.kind.event_type();
        let status = self.timeline.ingest(fx);
        if status != FxIngestStatus::Duplicate
            && let Some(death) = fact
        {
            self.remember_death(id, death);
        }
        if let FxIngestStatus::Rejected(reason) = status {
            self.push_unavailable(id, event_type, reason);
        }
        Some(status)
    }

    /// Ingests protocol events at an explicit timeline clock.
    pub fn ingest_events_at(&mut self, clock: FxClock, events: &[SimEventV1]) {
        self.timeline.set_clock(clock);
        for event in events {
            let _ = self.ingest_sim_event(event);
        }
    }

    /// Handles a drained bridge batch, honouring reset generations and loss
    /// counters before ingesting post-break events.
    pub fn ingest_batch(&mut self, batch: VfxEventBatch, clock: FxClock) {
        if batch.reset_generation != self.last_reset_generation || batch.lost_events > 0 {
            self.last_reset_generation = batch.reset_generation;
            self.clear_active();
        }
        self.ingest_events_at(clock, &batch.events);
    }

    /// Clears active effects after a frame gap/loss while retaining identity
    /// deduplication so repeated old event ids are still ignored.
    pub fn clear_active(&mut self) {
        self.timeline.clear_active();
        // Restore before ingesting the post-gap batch. A late CellDied can
        // then refine an unknown marker without starting another animation.
        self.timeline
            .set_selected_death_marker(self.selected_ghost.clone());
        self.output = None;
    }

    /// Full reset for restore/fork/epoch changes and new worlds: clears active
    /// effects, dedup memory, ghost pose caches and remembered death causes.
    pub fn reset(&mut self) {
        self.timeline.reset();
        self.timeline.set_reduced_motion(self.reduced_motion);
        self.world_size = None;
        self.current_cells.clear();
        self.previous_cells.clear();
        self.frame_observed = false;
        self.selection_cell = None;
        self.selection_pose = None;
        self.deaths_seen.clear();
        self.selected_ghost = None;
        self.synthetic_counter = 0;
        self.stream_context = None;
        self.output = None;
        self.recent_unavailable.clear();
        self.started_at = None;
        self.last_now = None;
        self.effective_ms = 0.0;
        self.was_paused = false;
        self.paused = false;
        self.tick = 0;
    }

    fn clear_selected_ghost(&mut self) {
        self.selected_ghost = None;
        self.timeline.set_selected_death_marker(None);
    }

    fn synthetic_id(&mut self, tick: u64) -> FxEventId {
        let sequence = SYNTHETIC_SEQUENCE_BIT | self.synthetic_counter;
        self.synthetic_counter = self.synthetic_counter.wrapping_add(1);
        let (world_id, world_epoch, branch_id) = self.stream_context.unwrap_or((0, 0, 0));
        FxEventId {
            world_id,
            world_epoch,
            branch_id,
            tick,
            sequence,
        }
    }

    fn ensure_selected_ghost(&mut self, clock: FxClock, selected_cell: Option<u64>) {
        if self
            .selected_ghost
            .as_ref()
            .is_some_and(|(_, death)| Some(death.cell_id) != selected_cell)
        {
            self.clear_selected_ghost();
        }
        let Some(cell_id) = selected_cell else {
            return;
        };
        if !self.config.keep_selected_death_marker
            || !self.frame_observed
            || self.current_cells.contains_key(&cell_id)
        {
            return;
        }
        if self.selected_ghost.is_none() {
            let Some(pose) = self.ghost_pose_for(cell_id) else {
                return;
            };
            let (id, cause) = self
                .deaths_seen
                .get(&cell_id)
                .copied()
                .unwrap_or_else(|| (self.synthetic_id(clock.tick), FxDeathCause::Unknown(0)));
            let death = FxDeathEvent::with_pose(cell_id, cause, pose.x, pose.y, pose.radius);
            self.selected_ghost = Some((id, death));
        }
        self.timeline
            .set_selected_death_marker(self.selected_ghost.clone());
    }

    /// Advances the timeline and builds descriptors using the explicit update
    /// options (tests/headless callers may set viewport/LOD overrides).
    pub fn update_scene_with_options<S: FxSceneSource + ?Sized>(
        &mut self,
        clock: FxClock,
        scene: &S,
        options: FxUpdateOptions,
    ) -> &FxFrameOutput {
        self.tick = clock.tick;
        self.paused = clock.paused;
        self.ensure_selected_ghost(clock, options.selected_cell);
        let mut output = self.timeline.update(clock, scene, options);
        separate_transfers(&mut output, &mut self.transfer_lanes);
        for unavailable in &output.unavailable {
            if !self.recent_unavailable.iter().any(|existing| {
                existing.event_id == unavailable.event_id && existing.reason == unavailable.reason
            }) {
                self.push_unavailable(
                    unavailable.event_id,
                    unavailable.event_type,
                    unavailable.reason,
                );
            }
        }
        self.output = Some(output);
        self.output.as_ref().expect("output just stored")
    }

    /// Advances the timeline with world-size/selection defaults derived from
    /// this player.
    pub fn update_scene<S: FxSceneSource + ?Sized>(
        &mut self,
        clock: FxClock,
        scene: &S,
        selected_cell: Option<u64>,
    ) -> &FxFrameOutput {
        let options = FxUpdateOptions {
            world_size: self.world_size,
            viewport: None,
            selected_cell,
            lod_override: None,
        };
        self.update_scene_with_options(clock, scene, options)
    }

    /// Advances using the wall-clock UI frame instant and a built `ViewFrame`.
    pub fn update_frame(
        &mut self,
        now: Instant,
        frame: &ViewFrame,
        selected_cell: Option<u64>,
    ) -> &FxFrameOutput {
        let clock = self.clock_at(now);
        let all_far =
            frame.lod_counts.near == 0 && frame.lod_counts.mid == 0 && frame.lod_counts.far > 0;
        let options = FxUpdateOptions {
            world_size: self.world_size,
            viewport: None,
            selected_cell,
            lod_override: all_far.then_some(FxLodTier::Far),
        };
        self.update_scene_with_options(clock, frame, options)
    }

    pub fn output(&self) -> Option<&FxFrameOutput> {
        self.output.as_ref()
    }

    pub fn timeline(&self) -> &FxTimeline {
        &self.timeline
    }

    pub fn timeline_mut(&mut self) -> &mut FxTimeline {
        &mut self.timeline
    }

    pub fn config(&self) -> &FxConfig {
        &self.config
    }

    pub fn active_count(&self) -> usize {
        self.timeline.active_count()
    }

    pub fn is_empty(&self) -> bool {
        self.timeline.is_empty()
    }

    pub fn last_reset_generation(&self) -> u64 {
        self.last_reset_generation
    }

    /// Bounded log of events rejected/unavailable (for example a death with no
    /// last-frame pose: logged, never burst-rendered).
    pub fn recent_unavailable(&self) -> Vec<FxUnavailableEffect> {
        self.recent_unavailable.iter().copied().collect()
    }

    /// Exposes cached last-frame pose for tests/diagnostics.
    pub fn cached_ghost_pose(&self, cell_id: u64) -> Option<GhostPose> {
        self.ghost_pose_for(cell_id)
    }
}

// Keep simultaneous packets legible on the same physical bond. A stable bit
// per channel and direction also separates counterflows. Leave single lanes
// and distant cells untouched and reuse the per-frame scratch allocation.
fn separate_transfers(output: &mut FxFrameOutput, lanes: &mut HashMap<u64, u16>) {
    const SPACING_PX: f32 = 14.0;
    let bit = |tr: &vitagene_render::fx::FxTransferDescriptor| {
        1u16 << (tr.substance.raw() * 2 + u8::from(tr.source.cell_id > tr.target.cell_id))
    };
    lanes.clear();
    for instance in &output.instances {
        if instance.lod == FxLodTier::Near
            && let FxDescriptor::Transfer(tr) = &instance.descriptor
            && !tr.packets.is_empty()
            && let Some(id) = tr.bond_id
        {
            *lanes.entry(id).or_default() |= bit(tr);
        }
    }
    if lanes.is_empty() {
        return;
    }
    for instance in &mut output.instances {
        if let FxDescriptor::Transfer(tr) = &mut instance.descriptor
            && let Some(&mask) = tr.bond_id.and_then(|id| lanes.get(&id))
            && mask.count_ones() > 1
        {
            let rank = (mask & (bit(tr) - 1)).count_ones() as f32;
            let span = (mask.count_ones() - 1) as f32;
            let radius = tr.source.radius_px.min(tr.target.radius_px);
            let spacing = SPACING_PX.min(radius / span);
            let sign = if tr.source.cell_id < tr.target.cell_id {
                1.0
            } else {
                -1.0
            };
            let offset = sign * (rank - span * 0.5) * spacing;
            for (p, chevron) in tr.packets.iter_mut().zip(&mut tr.chevrons) {
                p.position.x -= p.direction.y * offset;
                p.position.y += p.direction.x * offset;
                *chevron = p.position;
            }
        }
    }
}

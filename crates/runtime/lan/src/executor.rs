//! Tick-scoped ownership, parallel dispatch and rolling one-second counters.
use super::*;
use std::collections::VecDeque;
use std::sync::mpsc as blocking;
use vitagene_scheduler::regions::{self, RegionPhase, RegionTask};

#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_secs(1);
const BUCKET: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Measurements {
    history: VecDeque<(Instant, LanNode)>,
    resident: u64,
    region: u8,
    total_bytes: u64,
    total_syncs: u64,
    total_updates: u64,
}

#[derive(Clone, Default)]
pub(super) struct Meter(Arc<Mutex<Measurements>>);

pub(super) struct Sample {
    phase: RegionPhase,
    units: u64,
    busy: u64,
    roundtrip: u64,
    bytes: u64,
    transfer: Option<(u8, u64, bool)>,
}

impl Sample {
    pub fn new(phase: RegionPhase, units: u64, busy: u64, roundtrip: u64, bytes: u64) -> Self {
        Self {
            phase,
            units,
            busy,
            roundtrip,
            bytes,
            transfer: None,
        }
    }

    pub fn transfer(mut self, worker: u8, resident: u64, patch: bool) -> Self {
        self.transfer = Some((worker + 1, resident, patch));
        self
    }
}

impl Meter {
    pub fn record(&self, sample: Sample) {
        let now = Instant::now();
        let mut measurements = self.0.lock().unwrap();
        if let Some((region, resident, patch)) = sample.transfer {
            measurements.region = region;
            measurements.resident = resident;
            measurements.total_bytes = measurements.total_bytes.saturating_add(sample.bytes);
            measurements.total_syncs += u64::from(!patch);
            measurements.total_updates += u64::from(patch);
        }
        let history = &mut measurements.history;
        while history
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
        {
            history.pop_front();
        }
        if history
            .back()
            .is_none_or(|(at, _)| now.duration_since(*at) >= BUCKET)
        {
            history.push_back((now, LanNode::default()));
        }
        let (_, node) = history.back_mut().unwrap();
        if let Some((_, _, patch)) = sample.transfer {
            node.updates += u64::from(patch);
            node.syncs += u64::from(!patch);
        }
        let count = match sample.phase {
            RegionPhase::Fields => &mut node.units_fields,
            RegionPhase::GeneVm => &mut node.units_vm,
            RegionPhase::Physics => &mut node.units_physics,
        };
        *count = count.saturating_add(sample.units);
        node.busy_us = node.busy_us.saturating_add(sample.busy);
        node.roundtrip_us = sample.roundtrip;
        node.bytes = node.bytes.saturating_add(sample.bytes);
    }

    pub fn read(&self, name: &str, local: bool) -> LanNode {
        let mut result = LanNode {
            name: name.to_owned(),
            local,
            ..LanNode::default()
        };
        let measurements = self.0.lock().unwrap();
        result.resident_bytes = measurements.resident;
        result.region = measurements.region;
        result.total_bytes = measurements.total_bytes;
        result.total_syncs = measurements.total_syncs;
        result.total_updates = measurements.total_updates;
        for (_, node) in measurements
            .history
            .iter()
            .filter(|(at, _)| at.elapsed() < WINDOW)
        {
            result.updates += node.updates;
            result.syncs += node.syncs;
            result.busy_us = result.busy_us.saturating_add(node.busy_us);
            result.roundtrip_us = node.roundtrip_us;
            result.units_vm = result.units_vm.saturating_add(node.units_vm);
            result.units_physics = result.units_physics.saturating_add(node.units_physics);
            result.units_fields = result.units_fields.saturating_add(node.units_fields);
            result.bytes = result.bytes.saturating_add(node.bytes);
        }
        result
    }
}

#[derive(Clone)]
pub(super) struct Peer {
    pub name: String,
    pub meter: Meter,
    handle: tokio::runtime::Handle,
    connection: quinn::Connection,
    store: Arc<tokio::sync::Mutex<resident::Store>>,
}

impl Peer {
    pub fn new(connection: quinn::Connection) -> Self {
        Self {
            name: connection.remote_address().to_string(),
            connection,
            store: Arc::default(),
            meter: Meter::default(),
            handle: tokio::runtime::Handle::current(),
        }
    }

    pub fn online(&self) -> bool {
        self.connection.close_reason().is_none()
    }
    pub fn disconnect(&self) {
        self.connection.close(0u32.into(), b"bye");
    }
}

#[derive(Clone, Default)]
pub(super) struct Slot {
    pub peer: Option<Peer>,
    pub backup: Meter,
}

struct Assignment {
    side: u8,
    local: Meter,
    slots: Vec<Slot>,
    world: Option<RegionWorld>,
    generation: u64,
    shared: Shared,
}

pub(super) fn assignment(
    shared: &Shared,
    world: Option<RegionWorld>,
) -> Option<Box<dyn RegionExecutor>> {
    let mut state = shared.lock().unwrap();
    if state.view.mode != LanMode::Hosting {
        return None;
    }
    if state.reap() == 0 {
        return None;
    }
    Some(Box::new(Assignment {
        side: state.view.grid_side,
        local: state.local.clone(),
        slots: state.slots.clone(),
        world,
        generation: 0,
        shared: shared.clone(),
    }))
}

impl Assignment {
    fn local(
        meter: &Meter,
        tick: u64,
        worker: u8,
        phase: RegionPhase,
        task: RegionTask,
    ) -> Result<Vec<u8>> {
        let started = Instant::now();
        let units = task.units;
        let output = regions::execute(phase, tick, worker, task)?;
        meter.record(Sample::new(
            phase,
            units,
            started.elapsed().as_micros() as u64,
            0,
            0,
        ));
        Ok(output)
    }
}

impl RegionExecutor for Assignment {
    fn grid_side(&self) -> u8 {
        self.side
    }

    fn partitions(&self) -> u8 {
        self.slots.len() as u8 + 1
    }

    fn start_tick(&mut self, previous: u64) {
        let mut state = self.shared.lock().unwrap();
        if !Arc::ptr_eq(&state.local.0, &self.local.0) {
            return;
        }
        // Consume the continuity proof until the scheduler commits the whole
        // tick. A rollback, a new world or resized strips force a cold start.
        if state.committed.take() != Some((self.world, previous, self.slots.len())) {
            state.generation += 1;
        }
        self.generation = state.generation;
    }

    fn commit_tick(&mut self, tick: u64) {
        let mut state = self.shared.lock().unwrap();
        if Arc::ptr_eq(&state.local.0, &self.local.0) && self.generation == state.generation {
            state.committed = Some((self.world, tick, self.slots.len()));
            state.view.tick = tick;
        }
    }

    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>> {
        if tasks.len() != self.slots.len() + 1 {
            return Err("Неполный набор региональных заданий".into());
        }
        let deadline = Instant::now() + WORK_TIMEOUT;
        let mut tasks = tasks.into_iter();
        let first = tasks.next().unwrap();
        let mut pending = Vec::with_capacity(self.slots.len());
        for (i, (slot, task)) in self.slots.iter().zip(tasks).enumerate() {
            let worker = (i + 1) as u8;
            let (send, receive) = blocking::sync_channel(1);
            let original = Arc::new(task);
            if let Some(peer) = slot.peer.as_ref().filter(|p| p.online()) {
                let request = original.clone();
                let connection = peer.connection.clone();
                let store = peer.store.clone();
                let generation = self.generation;
                peer.handle.spawn(async move {
                    let result = tokio::time::timeout(
                        WORK_TIMEOUT,
                        wire::request(
                            &connection,
                            tick,
                            worker,
                            phase,
                            &request,
                            generation,
                            &store,
                        ),
                    )
                    .await;
                    if let Ok(Ok(reply)) = result {
                        let _ = send.send(reply);
                    }
                });
            }
            pending.push((worker, slot, original, receive));
        }
        let mut replies = Vec::with_capacity(self.slots.len() + 1);
        replies.push(Self::local(&self.local, tick, 0, phase, first)?);
        for (worker, slot, original, receive) in pending {
            let Some(peer) = &slot.peer else {
                replies.push(Self::local(
                    &slot.backup,
                    tick,
                    worker,
                    phase,
                    Arc::unwrap_or_clone(original),
                )?);
                continue;
            };
            let wait = deadline.saturating_duration_since(Instant::now());
            if let Ok((payload, sample)) = receive.recv_timeout(wait) {
                peer.meter.record(sample);
                replies.push(payload);
            } else {
                // A late stream can no longer publish anything into this tick.
                peer.disconnect();
                let output = Self::local(
                    &slot.backup,
                    tick,
                    worker,
                    phase,
                    Arc::unwrap_or_clone(original),
                )?;
                replies.push(output);
                let mut state = self.shared.lock().unwrap();
                if Arc::ptr_eq(&state.local.0, &self.local.0) {
                    state.view.error = Some(format!(
                        "Узел {} отключился. Его участок досчитан здесь",
                        peer.name
                    ));
                }
            }
        }
        Ok(replies)
    }
}

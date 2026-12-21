//! Tick-scoped ownership, parallel dispatch and rolling one-second counters.
use super::*;
use std::collections::VecDeque;
use std::sync::mpsc as blocking;
use vitagene_scheduler::regions::{self, RegionPhase, RegionTask};

const WINDOW: Duration = Duration::from_secs(1);
const BUCKET: Duration = Duration::from_millis(50);

#[derive(Clone, Default)]
pub(super) struct Meter(Arc<Mutex<VecDeque<(Instant, LanNode)>>>);

pub(super) struct Sample {
    phase: RegionPhase,
    units: u64,
    busy: u64,
    roundtrip: u64,
    bytes: u64,
}

impl Sample {
    pub fn new(phase: RegionPhase, units: u64, busy: u64, roundtrip: u64, bytes: u64) -> Self {
        Self {
            phase,
            units,
            busy,
            roundtrip,
            bytes,
        }
    }
}

impl Meter {
    pub fn record(&self, sample: Sample) {
        let now = Instant::now();
        let mut history = self.0.lock().unwrap();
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
        let history = self.0.lock().unwrap();
        for (_, node) in history.iter().filter(|(at, _)| at.elapsed() < WINDOW) {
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
}

impl Peer {
    pub fn new(connection: quinn::Connection) -> Self {
        Self {
            name: connection.remote_address().to_string(),
            connection,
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

struct Assignment {
    local: Meter,
    peers: Vec<Peer>,
    shared: Shared,
}

pub(super) fn assignment(shared: &Shared) -> Option<Box<dyn RegionExecutor>> {
    let mut state = shared.lock().unwrap();
    if state.view.mode != LanMode::Hosting {
        return None;
    }
    state.peers.retain(Peer::online);
    if state.peers.is_empty() {
        return None;
    }
    Some(Box::new(Assignment {
        local: state.local.clone(),
        peers: state.peers.clone(),
        shared: shared.clone(),
    }))
}

impl Assignment {
    fn local(
        &self,
        tick: u64,
        worker: u8,
        phase: RegionPhase,
        task: RegionTask,
    ) -> Result<Vec<u8>> {
        let started = Instant::now();
        let units = task.units;
        let output = regions::execute(phase, tick, worker, task)?;
        self.local.record(Sample::new(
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
    fn partitions(&self) -> u8 {
        self.peers.len() as u8 + 1
    }

    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>> {
        if tasks.len() != self.peers.len() + 1 {
            return Err("Неполный набор региональных заданий".into());
        }
        let deadline = Instant::now() + WORK_TIMEOUT;
        let mut tasks = tasks.into_iter();
        let first = tasks.next().unwrap();
        let mut pending = Vec::with_capacity(self.peers.len());
        for (i, (peer, task)) in self.peers.iter().zip(tasks).enumerate() {
            let worker = (i + 1) as u8;
            let (send, receive) = blocking::sync_channel(1);
            let original = Arc::new(task);
            if peer.online() {
                let request = original.clone();
                let connection = peer.connection.clone();
                peer.handle.spawn(async move {
                    let result = tokio::time::timeout(
                        WORK_TIMEOUT,
                        wire::request(&connection, tick, worker, phase, &request),
                    )
                    .await;
                    if let Ok(Ok(reply)) = result {
                        let _ = send.send(reply);
                    }
                });
            }
            pending.push((worker, peer, original, receive));
        }
        let mut replies = Vec::with_capacity(self.peers.len() + 1);
        replies.push(self.local(tick, 0, phase, first)?);
        for (worker, peer, original, receive) in pending {
            let wait = deadline.saturating_duration_since(Instant::now());
            if let Ok((payload, sample)) = receive.recv_timeout(wait) {
                peer.meter.record(sample);
                replies.push(payload);
            } else {
                // A late stream can no longer publish anything into this tick.
                peer.disconnect();
                let output = self.local(tick, worker, phase, Arc::unwrap_or_clone(original))?;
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
        let mut state = self.shared.lock().unwrap();
        if Arc::ptr_eq(&state.local.0, &self.local.0) {
            state.view.tick = tick;
        }
        Ok(replies)
    }
}

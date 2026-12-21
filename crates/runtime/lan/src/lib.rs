//! Explicit LAN participation for a single authoritative world (ADR-0061).
//! The simulation thread never owns an endpoint and the UI never waits for I/O.

mod discovery;
mod executor;
mod resident;
mod session;
mod wire;

use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
pub use vitagene_scheduler::regions::{MAX_GRID_SIDE, grid_owner};
use vitagene_scheduler::regions::{RegionExecutor, RegionSource, RegionWorld};

pub const DISCOVERY_PORT: u16 = 47382;
type Shared = Arc<Mutex<State>>;
type Result<T> = std::result::Result<T, String>;
const COMMAND_LIMIT: usize = 32;
const WORK_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct State {
    view: LanSnapshot,
    offers: BTreeMap<String, discovery::Offer>,
    slots: Vec<executor::Slot>,
    generation: u64,
    committed: Option<(Option<RegionWorld>, u64, usize)>,
    local: executor::Meter,
}

impl State {
    fn capacity(&self) -> usize {
        match self.view.grid_side {
            0 if self.view.expanding => 8,
            0 => usize::from(vitagene_scheduler::regions::MAX_STRIPS) - 1,
            side => usize::from(side).pow(2) - 1,
        }
    }

    fn set_grid(&mut self, side: u8) {
        let grid = match side {
            3 | 5 | 7 => side,
            _ => 0,
        };
        if self.view.grid_side == grid {
            return;
        }
        let previous = self.view.grid_side;
        self.view.grid_side = grid;
        self.committed = None;
        self.view.tick = 0;
        if grid == 0 || previous == 0 {
            self.slots
                .retain(|s| s.peer.as_ref().is_some_and(executor::Peer::online));
        }
        let cap = self.capacity();
        if self.slots.len() > cap {
            for slot in self.slots.drain(cap..) {
                if let Some(peer) = slot.peer {
                    peer.disconnect();
                }
            }
        }
        self.reap();
    }

    fn reap(&mut self) -> usize {
        let mut active = 0;
        for slot in &mut self.slots {
            if slot.peer.as_ref().is_some_and(executor::Peer::online) {
                active += 1;
            } else {
                slot.peer = None;
            }
        }
        if active == 0 {
            if self.view.grid_side == 0 || self.view.mode != LanMode::Hosting {
                self.slots.clear();
            }
            self.committed = None;
            if self.view.mode == LanMode::Hosting {
                self.view.tick = 0;
            }
        }
        if self.view.grid_side != 0 && self.view.mode == LanMode::Hosting {
            self.slots
                .resize_with(self.capacity(), executor::Slot::default);
        }
        active
    }

    fn admit(&mut self, peer: executor::Peer) {
        if self.reap() >= self.capacity() {
            peer.disconnect();
            return;
        }
        let slot = executor::Slot {
            peer: Some(peer),
            backup: executor::Meter::default(),
        };
        if let Some(vacancy) = self.slots.iter_mut().find(|s| s.peer.is_none()) {
            *vacancy = slot;
        } else {
            self.slots.push(slot);
        }
    }

    fn snapshot(&mut self) -> LanSnapshot {
        self.reap();
        let mut view = self.view.clone();
        view.servers = self
            .offers
            .values()
            .map(|offer| offer.server.clone())
            .collect();
        if matches!(view.mode, LanMode::Hosting | LanMode::Working) {
            let mut here = self.local.read("Этот ПК", true);
            if view.mode == LanMode::Hosting {
                here.region = 1;
            }
            view.nodes.push(here);
            for (i, slot) in self.slots.iter().enumerate() {
                let mut node = match &slot.peer {
                    Some(peer) => peer.meter.read(&peer.name, false),
                    None => slot.backup.read("Этот ПК", true),
                };
                node.region = (i + 2) as u8;
                view.nodes.push(node);
            }
        }
        view
    }

    fn stop(&mut self) {
        for peer in self.slots.iter().filter_map(|s| s.peer.as_ref()) {
            peer.disconnect();
        }
        let side = self.view.grid_side;
        *self = Self::default();
        self.view.grid_side = side;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanServer {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanNode {
    pub name: String,
    pub local: bool,
    /// One-based spatial slot. Zero means no job has been assigned yet.
    pub region: u8,
    pub resident_bytes: u64,
    pub updates: u64,
    pub syncs: u64,
    /// Connection lifetime counters, independent of the UI sampling window.
    pub total_bytes: u64,
    pub total_syncs: u64,
    pub total_updates: u64,
    pub busy_us: u64,
    pub roundtrip_us: u64,
    pub units_vm: u64,
    pub units_fields: u64,
    pub units_physics: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LanMode {
    #[default]
    Off,
    Hosting,
    Searching,
    Connecting,
    Working,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct LanSnapshot {
    pub grid_side: u8,
    pub expanding: bool,
    pub expansion_error: Option<String>,
    pub mode: LanMode,
    pub code: String,
    pub address: String,
    pub status: String,
    pub error: Option<String>,
    pub servers: Vec<LanServer>,
    pub nodes: Vec<LanNode>,
    pub tick: u64,
}

impl std::fmt::Debug for LanSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanSnapshot")
            .field("mode", &self.mode)
            .field("nodes", &self.nodes)
            .field("tick", &self.tick)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum LanAction {
    Host,
    Search,
    Probe(String),
    Join { server: LanServer, code: String },
    Stop,
}

impl std::fmt::Debug for LanAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Host => "Host",
            Self::Search => "Search",
            Self::Probe(_) => "Probe",
            Self::Join { .. } => "Join",
            Self::Stop => "Stop",
        })
    }
}

/// A session starts networking only in response to a local command.
pub struct Client {
    address: SocketAddrV4,
    shared: Shared,
    commands: OnceLock<mpsc::Sender<LanAction>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT))
    }
}

impl Client {
    pub fn start_expansion(&self) -> Option<u8> {
        let mut state = self.shared.lock().unwrap();
        if state.view.expanding || state.view.mode != LanMode::Hosting {
            return None;
        }
        state.view.expansion_error = None;
        let side = state.view.grid_side.max(1);
        if side >= MAX_GRID_SIDE {
            state.view.expansion_error = Some("Достигнут предел размера сетки".into());
            return None;
        }
        if state.reap() >= usize::from(side + 2).pow(2) {
            state.view.expansion_error =
                Some("Перед переходом на 3×3 оставьте до восьми помощников".into());
            return None;
        }
        state.view.expanding = true;
        Some(side)
    }

    pub fn finish_expansion(&self, error: Option<String>) {
        let mut state = self.shared.lock().unwrap();
        state.view.expanding = false;
        state.view.expansion_error = error;
    }

    pub fn new(address: SocketAddrV4) -> Self {
        Self {
            address,
            shared: Arc::default(),
            commands: OnceLock::new(),
        }
    }

    pub fn snapshot(&self) -> LanSnapshot {
        self.shared.lock().unwrap().snapshot()
    }

    pub fn dispatch(&self, action: LanAction) {
        let commands = self.commands.get_or_init(|| {
            let (send, receive) = mpsc::channel(COMMAND_LIMIT);
            let shared = self.shared.clone();
            let address = self.address;
            let _ = std::thread::Builder::new()
                .name("vitagene-lan".into())
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime.block_on(session::control(address, receive, shared)),
                        Err(error) => shared.lock().unwrap().view.error = Some(error.to_string()),
                    }
                });
            send
        });
        if commands.try_send(action).is_err() {
            self.shared.lock().unwrap().view.error =
                Some("Сетевой поток занят или недоступен".into());
        }
    }
}

impl RegionSource for Client {
    fn set_territory(&self, side: u8) {
        self.shared.lock().unwrap().set_grid(side);
    }

    fn begin_tick(&self) -> Option<Box<dyn RegionExecutor>> {
        self.commands.get()?;
        executor::assignment(&self.shared, None)
    }

    fn begin_world_tick(&self, world: RegionWorld) -> Option<Box<dyn RegionExecutor>> {
        self.commands.get()?;
        executor::assignment(&self.shared, Some(world))
    }
}

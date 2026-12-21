//! Same-user desktop rendezvous. The UI remains the sole frame/event consumer.
//! Each local connection has its own gateway session and bounded event copy.
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};
use vitagene_protocol::sim::SimEventV1;
use vitagene_scheduler::SimHost;

use crate::adapter::Adapter;
use crate::error::AdapterError;
use crate::governance::GovernanceConfig;
use crate::host::WorldGateway;
use crate::lab::{ControlOptions, WorldMeta};
use crate::limits::{LaunchInfo, MAX_EVENT_MAX_QUEUE, MAX_RESPONSE_BYTES, MAX_TOOL_ARGS_BYTES};

mod route;
#[cfg(test)]
mod tests;
pub(crate) use route::Route;

const MAX_CLIENTS: usize = 8;
const REQUEST_BYTES: usize = MAX_TOOL_ARGS_BYTES + 1024;
const IDLE_SLICE: Duration = Duration::from_millis(250);
const IO_TIMEOUT: Duration = Duration::from_secs(8);
const PUSH: &str = "_desktop_notifications";
static ENABLED: AtomicBool = AtomicBool::new(false);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

fn directory() -> io::Result<PathBuf> {
    let dir = std::env::var_os("VITAGENE_MCP_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".vitagene").join("ipc")))
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("missing absolute desktop IPC directory"))?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&dir)?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("desktop IPC directory must be private"));
        }
    }
    Ok(dir)
}

fn send(stream: &mut UnixStream, value: &Value, limit: usize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > limit {
        return Err(io::Error::other("desktop packet too large"));
    }
    stream.write_all(&(bytes.len() as u32).to_le_bytes())?;
    stream.write_all(&bytes)
}

fn receive(stream: &mut UnixStream, limit: usize) -> io::Result<Value> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let len = u32::from_le_bytes(size) as usize;
    if len == 0 || len > limit {
        return Err(io::Error::other("invalid desktop packet length"));
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Default)]
pub(crate) struct EventTap {
    queue: Mutex<VecDeque<SimEventV1>>,
    dropped: AtomicU64,
    confirmed: Mutex<Option<(u64, vitagene_protocol::BranchId)>>,
}

impl EventTap {
    pub(crate) fn confirm(&self, snapshot: &vitagene_protocol::sim::SnapshotRefV1) {
        *self.confirmed.lock().unwrap() = Some((snapshot.world_epoch, snapshot.branch_id));
    }

    pub(crate) fn accepts(&self, snapshot: &vitagene_protocol::sim::SnapshotRefV1) -> bool {
        *self.confirmed.lock().unwrap() == Some((snapshot.world_epoch, snapshot.branch_id))
    }

    pub(crate) fn drain(&self) -> Vec<SimEventV1> {
        self.queue.lock().unwrap().drain(..).collect()
    }
    pub(crate) fn lost(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    fn copy(&self, events: &[SimEventV1]) {
        let Ok(mut queue) = self.queue.try_lock() else {
            self.dropped
                .fetch_add(events.len() as u64, Ordering::Relaxed);
            return;
        };
        let overflow = (queue.len() + events.len()).saturating_sub(MAX_EVENT_MAX_QUEUE as usize);
        self.dropped.fetch_add(overflow as u64, Ordering::Relaxed);
        let old = overflow.min(queue.len());
        queue.drain(..old);
        queue.extend(events[overflow - old..].iter().cloned());
    }
}

#[derive(Default)]
struct Clients {
    stopped: AtomicBool,
    taps: Mutex<Vec<Weak<EventTap>>>,
}

/// Published only by the actual desktop binary, never by unit tests or headless tools.
pub struct DesktopLink {
    clients: Arc<Clients>,
    marker: PathBuf,
    lock: Option<File>,
}

impl DesktopLink {
    pub fn enable() {
        ENABLED.store(true, Ordering::Release);
    }

    pub fn publish(host: &Arc<SimHost>) -> Option<Self> {
        if !ENABLED.load(Ordering::Acquire)
            || std::env::var("VITAGENE_DESKTOP_MCP").as_deref() == Ok("off")
        {
            return None;
        }
        match directory().and_then(|dir| Self::bind(host, &dir)) {
            Ok(link) => Some(link),
            Err(error) => {
                eprintln!("[vitagene] desktop MCP unavailable: {error}");
                None
            }
        }
    }

    fn bind(host: &Arc<SimHost>, dir: &Path) -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let marker = dir.join(format!("vg-{stamp:032x}-{}.live", std::process::id()));
        let path = marker.with_extension("sock");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let lock = File::create_new(&marker)?;
        lock.lock()?;
        let clients = Arc::new(Clients::default());
        let link = Self {
            clients: clients.clone(),
            marker,
            lock: Some(lock),
        };
        let weak = Arc::downgrade(host);
        let root = dir.to_owned();
        thread::Builder::new()
            .name("vitagene-ipc".into())
            .spawn(move || {
                while !clients.stopped.load(Ordering::Acquire) {
                    let (stream, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                        Err(_) => break,
                    };
                    let Some(host) = weak.upgrade() else { break };
                    let tap = Arc::new(EventTap::default());
                    {
                        let mut taps = clients.taps.lock().unwrap();
                        taps.retain(|t| t.strong_count() > 0);
                        if taps.len() >= MAX_CLIENTS {
                            continue;
                        }
                        taps.push(Arc::downgrade(&tap));
                    }
                    let state = clients.clone();
                    let root = root.clone();
                    let _ = thread::Builder::new()
                        .name("vitagene-ipc-client".into())
                        .spawn(move || {
                            let _ = serve(stream, host, tap, &state, root);
                        });
                }
                drop(listener);
                let _ = fs::remove_file(path);
            })?;
        Ok(link)
    }

    pub fn broadcast(&self, events: &[SimEventV1]) {
        if !events.is_empty() {
            for tap in self
                .clients
                .taps
                .lock()
                .unwrap()
                .iter()
                .filter_map(Weak::upgrade)
            {
                tap.copy(events);
            }
        }
    }
}

impl Drop for DesktopLink {
    fn drop(&mut self) {
        self.clients.stopped.store(true, Ordering::Release);
        drop(self.lock.take());
        let _ = fs::remove_file(&self.marker);
    }
}

pub(crate) fn allowed(name: &str) -> bool {
    crate::tools::is_known_tool(name)
        || matches!(
            name,
            "get_state_hash"
                | "play_world"
                | "pause_world"
                | "step_world"
                | "set_speed"
                | "save_checkpoint"
                | "list_checkpoints"
                | "get_checkpoint"
                | "get_job"
                | "subscribe_events"
                | "list_event_subscriptions"
                | "unsubscribe_events"
                | "wait_events"
                | "poll_events"
                | "assemble_genome"
        )
}

fn make_adapter(host: Arc<SimHost>, tap: Arc<EventTap>, root: PathBuf) -> io::Result<Adapter> {
    let (_, epoch, config) = host
        .world_configuration()
        .ok_or_else(|| io::Error::other("desktop host has no world"))?;
    let label = "Vitagene desktop".to_owned();
    let launch = LaunchInfo {
        seed: config.seed,
        ruleset_version: config.ruleset_version,
        read_only_sources: None,
        pre_run_ticks: 0,
        initial_cells: config.initial_cells,
        max_cells: config.max_cells,
        world_width_cells: config.geometry.width_cells,
        world_height_cells: config.geometry.height_cells,
        world_chunk_size: config.geometry.chunk_size,
        world_boundary: if config.geometry.boundary_toroidal {
            "toroidal"
        } else {
            "walled"
        },
        cadence_base_hz: config.cadence.base_hz,
        vm_instructions_per_tick: config.vm.instructions_per_tick,
        founder_genome: label.clone(),
        control_enabled: true,
    };
    let session = u128::from(NEXT_SESSION.fetch_add(1, Ordering::Relaxed)) | (1 << 64);
    let mut gateway = WorldGateway::shared(host, launch, session);
    gateway.tap = Some(tap);
    let meta = WorldMeta {
        label,
        source: "desktop".into(),
        seed: config.seed,
        pre_run_ticks: 0,
        world_epoch: epoch,
        repository_dir: PathBuf::new(),
        control_enabled: true,
    };
    Adapter::with_control_config(
        gateway,
        meta,
        GovernanceConfig::default(),
        ControlOptions {
            enabled: true,
            data_dir: Some(root),
            ..Default::default()
        },
    )
    .map_err(io::Error::other)
}

fn serve(
    mut stream: UnixStream,
    host: Arc<SimHost>,
    tap: Arc<EventTap>,
    clients: &Clients,
    root: PathBuf,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let adapter = make_adapter(host, tap, root)?;
    while !clients.stopped.load(Ordering::Acquire) {
        stream.set_read_timeout(Some(IDLE_SLICE))?;
        let mut prefix = [0];
        match stream.read_exact(&mut prefix) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Ok(()) if prefix == [1] => {}
            _ => break,
        }
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        let request = receive(&mut stream, REQUEST_BYTES)?;
        if clients.stopped.load(Ordering::Acquire) {
            break;
        }
        let name = request["tool"].as_str().unwrap_or_default();
        let args = request["args"].as_object();
        let response = if name == PUSH {
            if adapter.has_notification_subscriptions() {
                let _ = adapter.sync_event_subscriptions();
            }
            json!({"pending": adapter.collect_pending_notifications(crate::limits::MAX_EVENT_NOTIFICATION_BURST),
                   "active":adapter.has_notification_subscriptions()})
        } else if allowed(name) {
            let result = adapter
                .call_tool(name, args)
                .map_err(|_| io::Error::other("unknown tool"))?;
            result
                .structured_content
                .ok_or_else(|| io::Error::other("missing tool payload"))?
        } else {
            AdapterError::policy_denied("Desktop only permits observation, time controls and saving. Use an isolated lab for experiments.").to_json(None)
        };
        send(&mut stream, &response, MAX_RESPONSE_BYTES)?;
    }
    Ok(())
}

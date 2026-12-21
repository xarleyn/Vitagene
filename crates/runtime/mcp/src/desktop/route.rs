//! One persistent socket per stdio client. Never replay a command after I/O failure.
use super::*;
use crate::limits::{DEFAULT_EVENT_WAIT_TIMEOUT_MS, MAX_EVENT_WAIT_TIMEOUT_MS};
use serde_json::Map;
use std::fs::TryLockError;
use std::time::Instant;

#[derive(Default)]
struct Connection {
    marker: Option<PathBuf>,
    stream: Option<UnixStream>,
    ready: bool,
    generation: u64,
    push: bool,
}

pub(crate) struct Route {
    dir: PathBuf,
    state: Mutex<Connection>,
}

impl Adapter {
    pub fn prefer_desktop(mut self) -> Result<Self, String> {
        if !self.control_enabled() || self.governance_config().sidecar.is_some() {
            return Err("desktop routing requires control mode without an external sidecar".into());
        }
        self.route = Some(Route::new(directory().map_err(|e| e.to_string())?));
        Ok(self)
    }
}

fn latest(dir: &Path) -> io::Result<Option<PathBuf>> {
    let mut active = None;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.starts_with("vg-") && s.ends_with(".live"))
        {
            continue;
        }
        let lock = match File::open(&path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) => active = active.max(Some(path)),
            Err(TryLockError::Error(e)) => return Err(e),
            Ok(()) => {} // Stale marker after an unclean exit.
        }
    }
    Ok(active)
}

fn changed() -> AdapterError {
    AdapterError::stale_snapshot(
        "MCP target changed. Read get_world_summary and subscribe again. Do not retry writes automatically.",
    )
}

impl Connection {
    fn refresh(&mut self, dir: &Path) -> Result<(), AdapterError> {
        let marker = latest(dir)
            .map_err(|e| AdapterError::busy(format!("desktop discovery failed: {e}")))?;
        if self.marker != marker {
            self.marker = marker;
            self.invalidate();
        }
        if let Some(path) = &self.marker
            && self.stream.is_none()
        {
            let stream = UnixStream::connect(path.with_extension("sock"))
                .and_then(|stream| {
                    stream.set_write_timeout(Some(IO_TIMEOUT))?;
                    stream.set_read_timeout(Some(IO_TIMEOUT))?;
                    Ok(stream)
                })
                .map_err(|e| AdapterError::busy(format!("desktop not ready: {e}")))?;
            self.stream = Some(stream);
        }
        Ok(())
    }

    fn invalidate(&mut self) {
        self.stream = None;
        self.generation += 1;
        self.ready = false;
        self.push = false;
    }

    fn exchange(
        &mut self,
        name: &str,
        args: Option<&Map<String, Value>>,
    ) -> Result<Value, AdapterError> {
        let stream = self.stream.as_mut().ok_or_else(changed)?;
        let result = stream
            .write_all(&[1])
            .and_then(|()| send(stream, &json!({"tool":name,"args":args}), REQUEST_BYTES))
            .and_then(|()| receive(stream, MAX_RESPONSE_BYTES));
        result.map_err(|_| {
            self.invalidate();
            AdapterError::stale_snapshot("Desktop link lost. Outcome unknown. Read the current world before deciding what to do.")
        })
    }
}

impl Route {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            state: Mutex::default(),
        }
    }

    /// Some means the desktop owns this connection and lab pushes must be hidden.
    pub(crate) fn notifications(
        &self,
        local_push: bool,
    ) -> Result<Option<Vec<Value>>, AdapterError> {
        let mut state = self.state.lock().unwrap();
        if state.push || (state.marker.is_none() && local_push) {
            state.refresh(&self.dir)?;
        }
        if state.marker.is_none() {
            return Ok((!state.ready).then(Vec::new));
        }
        if !state.push {
            return Ok(Some(vec![]));
        }
        let mut response = state.exchange(PUSH, None)?;
        state.push = response["active"] == true;
        Ok(Some(
            response["pending"]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default(),
        ))
    }

    pub(crate) fn invoke(
        &self,
        name: &str,
        args: Option<&Map<String, Value>>,
        local: impl FnOnce() -> Result<Value, AdapterError>,
    ) -> Result<Value, AdapterError> {
        let discovery = matches!(name, "get_world_summary" | "get_capabilities");
        let mut state = self.state.lock().unwrap();
        state.refresh(&self.dir)?;
        let generation = state.generation;
        if !state.ready && !discovery {
            return Err(changed());
        }
        if state.stream.is_none() {
            drop(state);
            let result = local()?;
            let mut state = self.state.lock().unwrap();
            state.refresh(&self.dir)?;
            if generation != state.generation {
                return Err(changed());
            }
            state.ready |= discovery;
            return Ok(result);
        }
        let started = Instant::now();
        let mut sliced = args.cloned().unwrap_or_default();
        let timeout = match sliced.get("timeout_ms") {
            Some(n) => n.as_u64().unwrap_or(u64::MAX),
            None => DEFAULT_EVENT_WAIT_TIMEOUT_MS,
        };
        let waiting = name == "wait_events" && timeout <= MAX_EVENT_WAIT_TIMEOUT_MS;
        loop {
            if waiting {
                let left = timeout.saturating_sub(started.elapsed().as_millis() as u64);
                sliced.insert(
                    "timeout_ms".into(),
                    json!(left.min(IDLE_SLICE.as_millis() as u64)),
                );
            }
            let mut result = state.exchange(name, Some(&sliced))?;
            if result["ok"] == true {
                state.ready |= discovery;
                if name == "subscribe_events" && result["data"]["notifications_enabled"] == true {
                    state.push = true;
                }
            }
            if !waiting || result["ok"] != true {
                return Ok(result);
            }
            let elapsed = started.elapsed().as_millis() as u64;
            if result["data"]["timed_out"] != true || elapsed >= timeout {
                result["data"]["waited_ms"] = json!(elapsed);
                result["data"]["timeout_ms"] = json!(timeout);
                return Ok(result);
            }
            drop(state);
            thread::sleep(Duration::from_millis(2));
            state = self.state.lock().unwrap();
            state.refresh(&self.dir)?;
            if state.generation != generation {
                return Err(changed());
            }
        }
    }
}

#[allow(unused_imports)]
use super::*;

impl GenomeLabState {
    // -- VM-only sandbox ---------------------------------------------------

    pub fn set_sandbox_fixture(&mut self, fixture: SandboxFixture) {
        self.sandbox.options.fixture = fixture;
        let revision = self.revision();
        if let Some(sandbox) = self.sandbox.sandbox.as_mut() {
            sandbox.set_inputs(fixture.inputs());
            sandbox.reset();
            let digest = sandbox.digest();
            let snapshot = sandbox.snapshot();
            self.sandbox.source_revision = revision;
            self.sandbox.source_digest = Some(digest);
            self.sandbox.last_step = None;
            self.sandbox.last_snapshot = Some(snapshot);
            self.sandbox.error = None;
        }
    }

    /// Replace sandbox options (validated by genome-lab before applying).
    pub fn configure_sandbox(&mut self, options: SandboxOptions) -> Result<(), String> {
        options
            .config()
            .validate()
            .map_err(|error| error.to_string())?;
        self.sandbox.options = options;
        self.sandbox.invalidate();
        Ok(())
    }

    /// Build/reset an isolated VM-only sandbox for the current draft source.
    pub fn sandbox_start(&mut self) -> Result<(), SandboxUiError> {
        let Some(id) = self.draft_id else {
            self.sandbox.error = Some("no draft loaded".to_string());
            return Err(SandboxUiError::NoDraft);
        };
        let Some(draft) = self.lab.draft(id).cloned() else {
            self.sandbox.error = Some("no draft loaded".to_string());
            return Err(SandboxUiError::NoDraft);
        };
        let config = self.sandbox.options.config();
        match Sandbox::from_source(draft.source(), config) {
            Ok(mut sandbox) => {
                sandbox.set_inputs(self.sandbox.options.fixture.inputs());
                self.sandbox.source_revision = Some(draft.revision());
                self.sandbox.source_digest = Some(sandbox.digest());
                self.sandbox.last_step = None;
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = None;
                self.sandbox.sandbox = Some(sandbox);
                Ok(())
            }
            Err(error) => {
                self.sandbox.sandbox = None;
                self.sandbox.source_revision = None;
                self.sandbox.source_digest = None;
                self.sandbox.last_step = None;
                self.sandbox.last_snapshot = None;
                self.sandbox.error = Some(error.to_string());
                Err(SandboxUiError::Sandbox(error))
            }
        }
    }

    pub(super) fn ensure_current_sandbox(&mut self) -> Result<(), SandboxUiError> {
        let current_revision = self.revision();
        let stale =
            self.sandbox.sandbox.is_none() || self.sandbox.source_revision != current_revision;
        if stale { self.sandbox_start() } else { Ok(()) }
    }

    pub fn sandbox_reset(&mut self) -> Result<(), String> {
        let Some(sandbox) = self.sandbox.sandbox.as_mut() else {
            return Err("sandbox not started".to_string());
        };
        sandbox.reset();
        self.sandbox.last_step = None;
        self.sandbox.last_snapshot = Some(sandbox.snapshot());
        self.sandbox.error = None;
        Ok(())
    }

    pub fn sandbox_step(&mut self) -> Result<SandboxStep, SandboxUiError> {
        self.ensure_current_sandbox()?;
        let Some(sandbox) = self.sandbox.sandbox.as_mut() else {
            return Err(SandboxUiError::NoDraft);
        };
        match sandbox.step_instruction() {
            Ok(step) => {
                self.sandbox.last_step = Some(step.clone());
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = None;
                Ok(step)
            }
            Err(error) => {
                self.sandbox.last_snapshot = Some(sandbox.snapshot());
                self.sandbox.error = Some(error.to_string());
                Err(SandboxUiError::Sandbox(error))
            }
        }
    }

    /// Run steps until the sandbox stops or `step_budget` steps were taken.
    pub fn sandbox_run(
        &mut self,
        step_budget: Option<u32>,
    ) -> Result<SandboxRunReport, SandboxUiError> {
        self.ensure_current_sandbox()?;
        let limit = step_budget;
        let mut executed = 0u32;
        loop {
            if self
                .sandbox
                .sandbox
                .as_ref()
                .is_some_and(Sandbox::is_stopped)
            {
                break;
            }
            if let Some(limit) = limit
                && executed >= limit
            {
                break;
            }
            self.sandbox_step()?;
            executed = executed.saturating_add(1);
        }
        let Some(sandbox) = self.sandbox.sandbox.as_ref() else {
            return Err(SandboxUiError::NoDraft);
        };
        let snapshot = sandbox.snapshot();
        let report = SandboxRunReport {
            steps_executed: executed,
            stop_reason: snapshot.stop_reason,
            faults: snapshot.state.faults,
            fuel_raw: snapshot.fuel_raw,
            trace_len: snapshot.trace.len(),
            trace_dropped: snapshot.trace_dropped,
        };
        self.sandbox.last_snapshot = Some(snapshot);
        Ok(report)
    }

    /// True when the stored sandbox result belongs to the current draft revision.
    pub fn sandbox_is_current(&self) -> bool {
        self.sandbox.sandbox.is_some()
            && self.sandbox.source_revision == self.revision()
            && !self.is_dirty()
    }

    /// Runtime faults observed in sandbox trace events (never fabricated).
    pub fn sandbox_faults(&self) -> Vec<SandboxFaultView> {
        let Some(snapshot) = self.sandbox.last_snapshot.as_ref() else {
            return Vec::new();
        };
        snapshot
            .trace
            .iter()
            .filter(|event| event.fault)
            .map(trace_event_to_fault)
            .collect()
    }

    /// Breakpoints are reserved in genome-lab's sandbox runner; expose an
    /// explicit `Unavailable` marker instead of guessing behavior.
    pub fn sandbox_breakpoints_unavailable() -> Unavailable {
        Unavailable::new(
            "genome-lab sandbox steps instructions and ignores breakpoints; Breakpoint stop reason is reserved",
        )
    }
}

//! Wall-clock limits complement snapshot deduplication and tick-based refresh.
//! The host shares its request window between reads and playback commands.

use std::time::{Duration, Instant};

// Two layers per refresh. Both can become stale before the worker reads them.
const FIELD_INTERVAL: Duration = Duration::from_millis(500);
// Newly born cells may be absent from the previous phenotype table.
const PHENOTYPE_INTERVAL: Duration = Duration::from_millis(250);
// One VM read plus up to four pages of the selected cell's trace.
const DEBUGGER_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct LiveReads {
    fields: Option<Instant>,
    phenotype: Option<Instant>,
    debugger: Option<Instant>,
}

fn due(last: &mut Option<Instant>, now: Instant, interval: Duration, running: bool) -> bool {
    if !running {
        *last = None;
        return true;
    }
    if last.is_some_and(|at| now.saturating_duration_since(at) < interval) {
        return false;
    }
    *last = Some(now);
    true
}

impl LiveReads {
    pub(super) fn fields_due(&mut self, now: Instant, running: bool) -> bool {
        due(&mut self.fields, now, FIELD_INTERVAL, running)
    }

    pub(super) fn phenotype_due(&mut self, now: Instant, running: bool) -> bool {
        due(&mut self.phenotype, now, PHENOTYPE_INTERVAL, running)
    }

    pub(super) fn debugger_due(&mut self, now: Instant, running: bool) -> bool {
        due(&mut self.debugger, now, DEBUGGER_INTERVAL, running)
    }

    pub(super) fn refresh_fields(&mut self) {
        self.fields = None;
    }

    pub(super) fn refresh_phenotype(&mut self) {
        self.phenotype = None;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/live_reads_tests.rs"]
mod tests;

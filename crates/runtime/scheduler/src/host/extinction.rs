use super::*;
use crate::{ExtinctionReport, PopulationRecord, extinction::ExtinctionWatch};
use std::io::{Read, Write};

const MAX_REPORT_BYTES: u64 = 32 * 1024;

impl HostCore {
    pub(super) fn begin_extinction_watch(&mut self) {
        if !self.shared.watch_extinction.load(Ordering::Acquire) || self.sim.cells().is_empty() {
            return;
        }
        let population = self.sim.cells().len() as u64;
        if self
            .extinction_watch
            .as_ref()
            .is_none_or(|watch| watch.population() != population)
        {
            self.extinction_watch = Some(ExtinctionWatch::new(&self.sim));
            self.extinction_report = None;
        }
    }

    pub(super) fn observe_extinction(&mut self) -> bool {
        let Some(watch) = &mut self.extinction_watch else {
            return false;
        };
        if !watch.observe(&self.sim) {
            return false;
        }
        let living = watch.population();
        let reason = if living == 0 {
            CheckpointReason::Extinction
        } else {
            CheckpointReason::PopulationCrash
        };
        // Finish the commit here. A paused worker can sleep indefinitely on recv().
        let checkpoint = self.commit_milestone(reason);
        let tick = self.tick_u64();
        let mut watch = self.extinction_watch.take().expect("active watch");
        watch.report.records.push(PopulationRecord {
            tick,
            living,
            checkpoint: checkpoint.map(|id| id.to_hex()),
        });
        if living > 0 {
            self.extinction_watch = Some(watch);
            return false;
        }
        let mut report = watch.report;
        report.tick = tick;
        if let Some(id) = checkpoint
            && let Err(error) = self.archive_report(id, &report)
        {
            eprintln!("Vitagene: {error}");
            report.archive_failed = true;
        }
        self.extinction_report = Some(Arc::new(report));
        true
    }

    fn commit_milestone(&mut self, reason: CheckpointReason) -> Option<CheckpointId> {
        self.persistence.as_ref()?;
        let command = SaveCommandV1 {
            reason,
            label: None,
            pin: true,
        };
        let job = match self.queue_checkpoint(command) {
            Ok(job) => job,
            Err((status, error)) => {
                if status == SimStatus::Rejected {
                    eprintln!("Vitagene: {}", error.detail);
                }
                return None;
            }
        };
        self.pump_pending_saves();
        self.persistence
            .as_ref()?
            .jobs
            .get(&job.job_id.as_u64())?
            .checkpoint_id
    }

    fn report_path(&self, id: CheckpointId) -> Option<std::path::PathBuf> {
        Some(
            self.persistence
                .as_ref()?
                .repo
                .cas()
                .world_dir()
                .join(format!("extinction-{}.json", id.to_hex())),
        )
    }

    fn archive_report(&self, id: CheckpointId, report: &ExtinctionReport) -> std::io::Result<()> {
        let path = self.report_path(id).expect("committed checkpoint");
        let bytes = serde_json::to_vec_pretty(report)?;
        let mut file = std::fs::File::create_new(path)?;
        file.write_all(&bytes)?;
        file.sync_all()
    }

    pub(super) fn load_extinction_report(&mut self, id: CheckpointId) {
        if !self.shared.watch_extinction.load(Ordering::Acquire) || !self.sim.cells().is_empty() {
            return;
        }
        let Some(path) = self.report_path(id) else {
            return;
        };
        let Ok(meta) = path.symlink_metadata() else {
            return;
        };
        if !meta.is_file() || meta.len() > MAX_REPORT_BYTES {
            return;
        }
        let Ok(file) = std::fs::File::open(path) else {
            return;
        };
        if let Ok(report) =
            serde_json::from_reader::<_, ExtinctionReport>(file.take(MAX_REPORT_BYTES))
            && report.bounded()
            && report.tick == self.tick_u64()
            && report.since < report.tick
            && report.records.last().is_some_and(|r| {
                r.living == 0
                    && r.tick == report.tick
                    && r.checkpoint.as_ref() == Some(&id.to_hex())
            })
        {
            self.extinction_report = Some(Arc::new(report));
        }
    }
}

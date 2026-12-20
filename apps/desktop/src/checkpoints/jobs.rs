#[allow(unused_imports)]
use super::*;

impl CheckpointsState {
    pub fn on_save_reply(
        &mut self,
        request_id: u128,
        result: Result<JobStatusV1, SimErrorV1>,
        now: Instant,
    ) -> bool {
        if self.save_request != Some(request_id) {
            return false;
        }
        self.save_request = None;
        let metadata = self.pending_save.take();
        match result {
            Ok(status) => {
                if let Err(error) = status.validate() {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::Save,
                        format!("host returned an invalid JobStatusV1: {error}"),
                    ));
                    return true;
                }
                self.apply_job_status(status, metadata, false, now);
            }
            Err(error) => {
                self.set_error(CheckpointError::from_sim(CheckpointOperation::Save, &error));
            }
        }
        true
    }

    pub(super) fn apply_job_status(
        &mut self,
        status: JobStatusV1,
        metadata: Option<SaveMetadata>,
        from_poll: bool,
        now: Instant,
    ) {
        let previous_polls = self.job.as_ref().map(|job| job.polls).unwrap_or(0);
        match status.state {
            JobStateV1::Committed => {
                let checkpoint_id = status.checkpoint_id.expect("validated Committed");
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status: status.clone(),
                    polls: previous_polls,
                    next_poll_at: None,
                    exhausted: false,
                });
                let metadata =
                    metadata
                        .or_else(|| self.job_metadata.clone())
                        .unwrap_or(SaveMetadata {
                            reason: self.save_draft.reason,
                            label: None,
                            pin: self.save_draft.pin,
                        });
                self.last_action = LastCheckpointAction::Saved {
                    job_id: status.job_id,
                    checkpoint_id,
                    tick: status.capture_tick,
                    label: metadata.label.clone(),
                    reason: metadata.reason,
                    pin: metadata.pin,
                };
                self.clear_resolved_error(CheckpointOperation::GetJob);
                self.refresh_needed = true;
            }
            JobStateV1::Failed => {
                let error = status.error.clone().unwrap_or(SimErrorV1 {
                    code: SimErrorCode::PersistenceFailure,
                    retryable: false,
                    detail: "save job failed without an error detail".to_owned(),
                });
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status,
                    polls: previous_polls,
                    next_poll_at: None,
                    exhausted: false,
                });
                self.last_action = LastCheckpointAction::None;
                self.set_error(CheckpointError::from_sim(CheckpointOperation::Save, &error));
            }
            JobStateV1::Queued | JobStateV1::Writing => {
                let polls = if from_poll {
                    previous_polls.saturating_add(1)
                } else {
                    0
                };
                let exhausted = polls >= MAX_JOB_POLL_ATTEMPTS;
                let next_poll_at = if exhausted {
                    None
                } else {
                    Some(now + JOB_POLL_INTERVAL)
                };
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status,
                    polls,
                    next_poll_at,
                    exhausted,
                });
                if exhausted {
                    self.set_error(CheckpointError::local(
                        CheckpointOperation::GetJob,
                        SimErrorCode::PersistenceFailure,
                        true,
                        "checkpoint.err.job_timeout",
                    ));
                } else if from_poll {
                    self.clear_resolved_error(CheckpointOperation::GetJob);
                }
            }
        }
    }

    pub fn due_job_poll(&self, now: Instant) -> Option<JobId> {
        if self.job_request.is_some() {
            return None;
        }
        let job = self.job.as_ref()?;
        if job.exhausted {
            return None;
        }
        if !matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing) {
            return None;
        }
        let next = job.next_poll_at?;
        (now >= next).then_some(job.job_id)
    }

    pub fn mark_job_request(&mut self, request_id: u128, job_id: JobId) {
        self.job_request = Some((request_id, job_id));
    }

    pub fn on_job_send_error(&mut self, job_id: JobId, error: &SimErrorV1) {
        self.handle_job_poll_error(job_id, error);
    }

    pub fn on_job_reply(
        &mut self,
        request_id: u128,
        result: Result<JobStatusV1, SimErrorV1>,
        now: Instant,
    ) -> bool {
        let Some((pending_request, job_id)) = self.job_request else {
            return false;
        };
        if pending_request != request_id {
            return false;
        }
        self.job_request = None;
        match result {
            Ok(status) => {
                if status.job_id != job_id {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetJob,
                        format!(
                            "GetJob returned job {} while polling job {}",
                            status.job_id.as_u64(),
                            job_id.as_u64()
                        ),
                    ));
                    return true;
                }
                if let Err(error) = status.validate() {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetJob,
                        format!("host returned an invalid JobStatusV1: {error}"),
                    ));
                    return true;
                }
                self.apply_job_status(status, None, true, now);
            }
            Err(error) => self.handle_job_poll_error(job_id, &error),
        }
        true
    }

    pub(super) fn handle_job_poll_error(&mut self, job_id: JobId, error: &SimErrorV1) {
        let Some(job) = self.job.as_mut() else {
            self.set_error(CheckpointError::from_sim(
                CheckpointOperation::GetJob,
                error,
            ));
            return;
        };
        if job.job_id != job_id {
            return;
        }
        job.polls = job.polls.saturating_add(1);
        let exhausted = !error.retryable || job.polls >= MAX_JOB_POLL_ATTEMPTS;
        job.exhausted = exhausted;
        job.next_poll_at = if exhausted {
            None
        } else {
            Some(Instant::now() + JOB_POLL_INTERVAL)
        };
        // A retryable poll error still remains visible to the user.
        self.set_error(CheckpointError::from_sim(
            CheckpointOperation::GetJob,
            error,
        ));
    }

    pub fn retry_job_poll(&mut self, now: Instant) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        if !matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing) {
            return false;
        }
        if !job.exhausted
            && !matches!(
                self.last_error,
                Some(CheckpointError {
                    operation: CheckpointOperation::GetJob,
                    ..
                })
            )
        {
            return false;
        }
        job.exhausted = false;
        job.polls = 0;
        job.next_poll_at = Some(now);
        if matches!(
            self.last_error,
            Some(CheckpointError {
                operation: CheckpointOperation::GetJob,
                ..
            })
        ) {
            self.last_error = None;
        }
        true
    }
}

//! Sidecar research job/artifact metadata. Only bounded metadata and content
//! hashes are stored here; artifact bytes and prompts never live in the
//! catalog. Expiry pruning removes metadata rows only and honors pin flags.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::Digest;

use super::{
    SIDECAR_MAX_ID_TEXT_BYTES, SIDECAR_MAX_METADATA_TEXT_BYTES, SidecarContext,
    branch_id_from_blob, context_columns, digest_from_blob, i64_to_u64, u64_to_i64,
    validate_metadata_text, world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Research job metadata row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchJob {
    pub job_id: String,
    pub context: SidecarContext,
    pub label: String,
    pub state: String,
    pub pinned: bool,
    pub expires_at_tick: Option<u64>,
    /// Assigned by the catalog on insert; ignored from input.
    pub created_at: i64,
}

/// Research artifact metadata row (hash/size only, no artifact bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchArtifact {
    pub artifact_id: String,
    pub job_id: String,
    pub context: SidecarContext,
    pub label: String,
    pub media_type: String,
    pub content_hash: Digest,
    pub size_bytes: u64,
    pub pinned: bool,
    pub expires_at_tick: Option<u64>,
    /// Assigned by the catalog on insert; ignored from input.
    pub created_at: i64,
}

/// Report from pruning expired unpinned research metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResearchPruneReport {
    pub jobs_removed: u64,
    pub artifacts_removed: u64,
    pub pinned_retained: u64,
}

impl Catalog {
    /// Store research job metadata.
    pub fn put_research_job(&self, job: &ResearchJob) -> Result<ResearchJob, PersistenceError> {
        job.context.validate()?;
        validate_metadata_text(&job.job_id, "research.job_id", SIDECAR_MAX_ID_TEXT_BYTES)?;
        validate_metadata_text(
            &job.label,
            "research.job.label",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &job.state,
            "research.job.state",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        let expires = job
            .expires_at_tick
            .map(|value| u64_to_i64(value, "research.job.expires_at_tick"))
            .transpose()?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(&job.context)?;
        let now = crate::catalog::unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT job_id FROM sidecar_research_jobs WHERE job_id = ?1",
                params![&job.job_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "research_job",
                id: job.job_id.clone(),
                reason: "research job id already exists".to_owned(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_research_jobs \
             (job_id, world_id, branch_id, context_tick, context_phase, context_command_seq, \
              label, job_state, pinned, expires_at_tick, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                &job.job_id,
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                &job.label,
                &job.state,
                if job.pinned { 1i64 } else { 0i64 },
                expires,
                now
            ],
        )?;
        tx.commit()?;
        Ok(ResearchJob {
            created_at: now,
            ..job.clone()
        })
    }

    /// Set or clear the pin flag on an existing research job. Pinned rows are
    /// always retained by expiry pruning.
    pub fn set_research_job_pinned(
        &self,
        job_id: &str,
        pinned: bool,
    ) -> Result<ResearchJob, PersistenceError> {
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_research_jobs SET pinned = ?1 WHERE job_id = ?2",
            params![if pinned { 1i64 } else { 0i64 }, job_id],
        )?;
        if changed == 0 {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_job",
                id: job_id.to_owned(),
            });
        }
        drop(conn);
        self.get_research_job(job_id)
    }

    /// Delete a research job row only if it has no remaining artifact rows.
    pub(crate) fn delete_research_job_if_empty(
        &self,
        job_id: &str,
    ) -> Result<(), PersistenceError> {
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM sidecar_research_jobs \
             WHERE job_id = ?1 AND NOT EXISTS ( \
                 SELECT 1 FROM sidecar_research_artifacts WHERE job_id = ?1)",
            params![job_id],
        )?;
        Ok(())
    }

    /// Load research job metadata by id.
    pub fn get_research_job(&self, job_id: &str) -> Result<ResearchJob, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT job_id, world_id, branch_id, context_tick, context_phase, \
                        context_command_seq, label, job_state, pinned, expires_at_tick, \
                        created_at \
                 FROM sidecar_research_jobs WHERE job_id = ?1",
                params![job_id],
                map_job_row,
            )
            .optional()?;
        let Some(row) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_job",
                id: job_id.to_owned(),
            });
        };
        row
    }

    /// Store research artifact metadata for an existing job; no bytes stored.
    pub fn put_research_artifact(
        &self,
        artifact: &ResearchArtifact,
    ) -> Result<ResearchArtifact, PersistenceError> {
        artifact.context.validate()?;
        validate_metadata_text(
            &artifact.artifact_id,
            "research.artifact_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &artifact.job_id,
            "research.job_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &artifact.label,
            "research.artifact.label",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &artifact.media_type,
            "research.artifact.media_type",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        let expires = artifact
            .expires_at_tick
            .map(|value| u64_to_i64(value, "research.artifact.expires_at_tick"))
            .transpose()?;
        let size = u64_to_i64(artifact.size_bytes, "research.artifact.size_bytes")?;
        let (world_blob, branch_blob, tick, phase, command_seq) =
            context_columns(&artifact.context)?;
        let hash_blob = artifact.content_hash.as_bytes().to_vec();
        let now = crate::catalog::unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT artifact_id FROM sidecar_research_artifacts WHERE artifact_id = ?1",
                params![&artifact.artifact_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "research_artifact",
                id: artifact.artifact_id.clone(),
                reason: "research artifact id already exists".to_owned(),
            });
        }
        let job: Option<(Vec<u8>, Vec<u8>)> = tx
            .query_row(
                "SELECT world_id, branch_id FROM sidecar_research_jobs WHERE job_id = ?1",
                params![&artifact.job_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((job_world, job_branch)) = job else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_job",
                id: artifact.job_id.clone(),
            });
        };
        if job_world != world_blob || job_branch != branch_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "research_artifact",
                id: artifact.artifact_id.clone(),
                reason: "artifact world/branch does not match its job".to_owned(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_research_artifacts \
             (artifact_id, job_id, world_id, branch_id, context_tick, context_phase, \
              context_command_seq, label, media_type, content_hash, size_bytes, pinned, \
              expires_at_tick, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                &artifact.artifact_id,
                &artifact.job_id,
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                &artifact.label,
                &artifact.media_type,
                &hash_blob,
                size,
                if artifact.pinned { 1i64 } else { 0i64 },
                expires,
                now
            ],
        )?;
        tx.commit()?;
        Ok(ResearchArtifact {
            created_at: now,
            ..artifact.clone()
        })
    }

    /// List artifact metadata rows for a job.
    pub fn list_research_artifacts(
        &self,
        job_id: &str,
    ) -> Result<Vec<ResearchArtifact>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT artifact_id, job_id, world_id, branch_id, context_tick, context_phase, \
                    context_command_seq, label, media_type, content_hash, size_bytes, pinned, \
                    expires_at_tick, created_at \
             FROM sidecar_research_artifacts WHERE job_id = ?1 ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map(params![job_id], map_artifact_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// List all research artifact metadata rows in deterministic
    /// `artifact_id` order (used by pin-aware content-addressed pruning).
    pub fn list_all_research_artifacts(&self) -> Result<Vec<ResearchArtifact>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT artifact_id, job_id, world_id, branch_id, context_tick, context_phase, \
                    context_command_seq, label, media_type, content_hash, size_bytes, pinned, \
                    expires_at_tick, created_at \
             FROM sidecar_research_artifacts ORDER BY artifact_id ASC",
        )?;
        let rows = stmt.query_map([], map_artifact_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Load one research artifact metadata row by id.
    pub fn get_research_artifact(
        &self,
        artifact_id: &str,
    ) -> Result<ResearchArtifact, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT artifact_id, job_id, world_id, branch_id, context_tick, context_phase, \
                        context_command_seq, label, media_type, content_hash, size_bytes, pinned, \
                        expires_at_tick, created_at \
                 FROM sidecar_research_artifacts WHERE artifact_id = ?1",
                params![artifact_id],
                map_artifact_row,
            )
            .optional()?;
        let Some(row) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_artifact",
                id: artifact_id.to_owned(),
            });
        };
        row
    }

    /// Set or clear the pin flag on an existing research artifact. Pinned
    /// artifacts survive expiry pruning and their blobs are never swept.
    pub fn set_research_artifact_pinned(
        &self,
        artifact_id: &str,
        pinned: bool,
    ) -> Result<ResearchArtifact, PersistenceError> {
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_research_artifacts SET pinned = ?1 WHERE artifact_id = ?2",
            params![if pinned { 1i64 } else { 0i64 }, artifact_id],
        )?;
        if changed == 0 {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_artifact",
                id: artifact_id.to_owned(),
            });
        }
        drop(conn);
        self.get_research_artifact(artifact_id)
    }

    /// Prune expired unpinned research metadata at `at_tick`. Pinned rows are
    /// always retained, and no external artifact files are touched.
    pub fn prune_expired_research(
        &self,
        at_tick: u64,
    ) -> Result<ResearchPruneReport, PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "research.prune_tick")?;
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let artifacts_removed = tx.execute(
            "DELETE FROM sidecar_research_artifacts \
             WHERE pinned = 0 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
        )? as u64;
        let jobs_removed = tx.execute(
            "DELETE FROM sidecar_research_jobs \
             WHERE pinned = 0 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1 \
               AND NOT EXISTS (SELECT 1 FROM sidecar_research_artifacts a \
                               WHERE a.job_id = sidecar_research_jobs.job_id)",
            [at_tick_i64],
        )? as u64;
        let pinned_artifacts: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sidecar_research_artifacts \
             WHERE pinned = 1 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        let pinned_jobs: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sidecar_research_jobs \
             WHERE pinned = 1 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(ResearchPruneReport {
            jobs_removed,
            artifacts_removed,
            pinned_retained: (pinned_artifacts + pinned_jobs) as u64,
        })
    }

    /// Read-only preview of [`Catalog::prune_expired_research`] at `at_tick`:
    /// returns the same counts without deleting any row.
    pub fn preview_prune_expired_research(
        &self,
        at_tick: u64,
    ) -> Result<ResearchPruneReport, PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "research.prune_tick")?;
        let conn = self.conn()?;
        let artifacts_removed: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sidecar_research_artifacts \
             WHERE pinned = 0 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        let jobs_removed: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sidecar_research_jobs j \
             WHERE j.pinned = 0 AND j.expires_at_tick IS NOT NULL AND j.expires_at_tick <= ?1 \
               AND NOT EXISTS (SELECT 1 FROM sidecar_research_artifacts a \
                               WHERE a.job_id = j.job_id \
                                 AND NOT (a.pinned = 0 AND a.expires_at_tick IS NOT NULL \
                                          AND a.expires_at_tick <= ?1))",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        let pinned_artifacts: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sidecar_research_artifacts \
             WHERE pinned = 1 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        let pinned_jobs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sidecar_research_jobs \
             WHERE pinned = 1 AND expires_at_tick IS NOT NULL AND expires_at_tick <= ?1",
            [at_tick_i64],
            |row| row.get(0),
        )?;
        Ok(ResearchPruneReport {
            jobs_removed: jobs_removed as u64,
            artifacts_removed: artifacts_removed as u64,
            pinned_retained: (pinned_artifacts + pinned_jobs) as u64,
        })
    }

    /// Revoke/archive a research job label by changing its state to `revoked`.
    pub fn revoke_research_job(&self, job_id: &str) -> Result<(), PersistenceError> {
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_research_jobs SET job_state = 'revoked' WHERE job_id = ?1",
            params![job_id],
        )?;
        if changed == 0 {
            return Err(PersistenceError::SidecarNotFound {
                kind: "research_job",
                id: job_id.to_owned(),
            });
        }
        Ok(())
    }
}

type JobRaw = (
    String,
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    String,
    String,
    i64,
    Option<i64>,
    i64,
);

fn map_job_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<ResearchJob, PersistenceError>> {
    let raw: JobRaw = (
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    );
    Ok(parse_job_row(raw))
}

fn parse_job_row(raw: JobRaw) -> Result<ResearchJob, PersistenceError> {
    let (
        job_id,
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        label,
        state,
        pinned,
        expires_at,
        created_at,
    ) = raw;
    Ok(ResearchJob {
        job_id,
        context: SidecarContext::new(
            world_id_from_blob(&world_blob)?,
            branch_id_from_blob(&branch_blob)?,
            i64_to_u64(tick, "research.job.context_tick")?,
            phase,
            i64_to_u64(command_seq, "research.job.context_command_seq")?,
        )?,
        label,
        state,
        pinned: pinned != 0,
        expires_at_tick: expires_at
            .map(|value| i64_to_u64(value, "research.job.expires_at_tick"))
            .transpose()?,
        created_at,
    })
}

type ArtifactRaw = (
    String,
    String,
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    String,
    String,
    Vec<u8>,
    i64,
    i64,
    Option<i64>,
    i64,
);

fn map_artifact_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<ResearchArtifact, PersistenceError>> {
    let raw: ArtifactRaw = (
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
    );
    Ok(parse_artifact_row(raw))
}

fn parse_artifact_row(raw: ArtifactRaw) -> Result<ResearchArtifact, PersistenceError> {
    let (
        artifact_id,
        job_id,
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        label,
        media_type,
        hash_blob,
        size_bytes,
        pinned,
        expires_at,
        created_at,
    ) = raw;
    Ok(ResearchArtifact {
        artifact_id,
        job_id,
        context: SidecarContext::new(
            world_id_from_blob(&world_blob)?,
            branch_id_from_blob(&branch_blob)?,
            i64_to_u64(tick, "research.artifact.context_tick")?,
            phase,
            i64_to_u64(command_seq, "research.artifact.context_command_seq")?,
        )?,
        label,
        media_type,
        content_hash: digest_from_blob(&hash_blob)?,
        size_bytes: i64_to_u64(size_bytes, "research.artifact.size_bytes")?,
        pinned: pinned != 0,
        expires_at_tick: expires_at
            .map(|value| i64_to_u64(value, "research.artifact.expires_at_tick"))
            .transpose()?,
        created_at,
    })
}

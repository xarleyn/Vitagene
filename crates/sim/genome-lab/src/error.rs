//! Typed errors of the Genome Lab core.

use vitagene_genome::{AsmError, GenomeError};

use crate::draft::{DraftId, DraftRevision};

/// Typed errors returned by Genome Lab operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LabError {
    /// Assembly text could not be parsed or validated by `vitagene-genome`.
    #[error("assembly failed: {0}")]
    Assembly(#[from] AsmError),
    /// Canonical genome bytes failed decoding or validation.
    #[error("invalid genome: {0}")]
    Genome(#[from] GenomeError),
    /// Genome bytes decoded but were not in canonical form.
    #[error("genome bytes are not in canonical form")]
    NonCanonicalGenome,
    /// Referenced draft does not exist in this lab session.
    #[error("unknown draft {0}")]
    UnknownDraft(DraftId),
    /// Referenced revision does not exist for this draft.
    #[error("draft {draft_id} has no revision {revision}")]
    UnknownRevision {
        /// Draft identifier.
        draft_id: DraftId,
        /// Missing revision.
        revision: DraftRevision,
    },
    /// Draft id does not exist, or a snapshot attempted to load a duplicate id.
    #[error("draft {0} already exists")]
    DraftAlreadyExists(DraftId),
    /// Draft revision wrapper carried revision zero.
    #[error("invalid draft revision 0 for draft {0}")]
    InvalidRevision(DraftId),
    /// Lab session exhausted the draft id space.
    #[error("draft id space exhausted")]
    IdSpaceExhausted,
    /// Draft exhausted the revision space.
    #[error("draft {0} revision space exhausted")]
    RevisionExhausted(DraftId),
    /// Validation response belongs to a draft other than the requested one.
    #[error("validation response belongs to draft {response}, expected {expected}")]
    DraftMismatch {
        /// Draft that produced the validation response.
        response: DraftId,
        /// Draft the caller tried to apply it to.
        expected: DraftId,
    },
    /// Validation response was produced for an older revision of the draft.
    #[error(
        "stale validation response for draft {draft_id}: current revision is {current}, response is for {stale}"
    )]
    StaleRevision {
        /// Draft identifier.
        draft_id: DraftId,
        /// Current monotonic revision.
        current: DraftRevision,
        /// Revision stamped on the rejected response.
        stale: DraftRevision,
    },
    /// Validation response does not match the validation stored for the current
    /// revision of the draft.
    #[error(
        "validation response for draft {draft_id} revision {revision} does not match stored validation"
    )]
    ValidationMismatch {
        /// Draft identifier.
        draft_id: DraftId,
        /// Revision of both the draft and the response.
        revision: DraftRevision,
    },
    /// A validation report marked valid lacks the digest of a compiled genome.
    #[error("validation report for draft {draft_id} is marked valid but has no genome digest")]
    MissingDigest {
        /// Draft identifier.
        draft_id: DraftId,
    },
}

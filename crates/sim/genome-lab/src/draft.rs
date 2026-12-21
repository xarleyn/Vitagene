//! Deterministic Genome Lab draft session and draft FSM.
//!
//! A draft is an immutable-source, monotonic-revision record. Editing a draft
//! never mutates the previous revision: it creates a new revision with a fresh
//! [`DraftRevision`] while the old snapshot stays available in the session
//! history. A draft starts in [`DraftState::Editing`], moves to
//! [`DraftState::Valid`] or [`DraftState::Invalid`] after validation, and any
//! edit returns it to [`DraftState::Editing`]. Validation responses carry the
//! draft id and revision they were produced for, so a stale response is
//! rejected by the apply gate instead of being accepted for newer content.
//!
//! Applying a draft to a live world is intentionally not implemented here:
//! draft editing and validation are not interventions, and the immutable
//! apply workflow belongs to the simulation/control plane.
//!
//! ```text
//! Editing --validate(valid)--> Valid --edit--> Editing
//! Editing --validate(errors)--> Invalid --edit--> Editing
//! ```

use std::collections::BTreeMap;
use std::fmt;

use vitagene_genome::{Genome, ISA_VERSION};

use crate::assemble::{AssembledGenome, assemble, genome_digest_v1};
use crate::compare::{CompareReport, compare};
use crate::error::LabError;
use crate::validate::{ValidationReport, validate_draft_source};

/// Stable identifier of a draft within a [`GenomeLab`] session.
///
/// Identifiers start at `1` and are allocated monotonically by the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DraftId(u64);

impl DraftId {
    /// Construct a draft id from a non-zero raw value.
    pub const fn from_raw(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Raw numeric value (`>= 1`).
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for DraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "draft-{}", self.0)
    }
}

/// Monotonic revision number of a draft (`>= 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DraftRevision(u64);

impl DraftRevision {
    /// Construct a revision from a non-zero raw value.
    pub const fn from_raw(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Raw numeric value (`>= 1`).
    pub const fn raw(self) -> u64 {
        self.0
    }

    fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

impl fmt::Display for DraftRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "r{}", self.0)
    }
}

/// Immutable draft source content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftSource {
    /// Assembly text in the `vitagene-genome` syntax.
    Assembly(String),
    /// Parsed genome value; kept immutable by cloning into new revisions.
    Genome(Genome),
    /// Canonical VGEN v1 binary bytes.
    Bytes(Vec<u8>),
}

impl DraftSource {
    /// Stable human-readable source kind.
    pub const fn kind(&self) -> &'static str {
        match self {
            DraftSource::Assembly(_) => "assembly",
            DraftSource::Genome(_) => "genome",
            DraftSource::Bytes(_) => "bytes",
        }
    }
}

impl From<&str> for DraftSource {
    fn from(text: &str) -> Self {
        DraftSource::Assembly(text.to_string())
    }
}

impl From<String> for DraftSource {
    fn from(text: String) -> Self {
        DraftSource::Assembly(text)
    }
}

impl From<Genome> for DraftSource {
    fn from(genome: Genome) -> Self {
        DraftSource::Genome(genome)
    }
}

impl From<&Genome> for DraftSource {
    fn from(genome: &Genome) -> Self {
        DraftSource::Genome(genome.clone())
    }
}

impl From<Vec<u8>> for DraftSource {
    fn from(bytes: Vec<u8>) -> Self {
        DraftSource::Bytes(bytes)
    }
}

/// Compile a draft source into an [`AssembledGenome`].
///
/// Assembly sources are parsed and validated by `vitagene-genome`; genome
/// values are structurally validated and encoded; byte sources are decoded and
/// must already be canonical VGEN v1 bytes.
pub fn compile_draft_source(source: &DraftSource) -> Result<AssembledGenome, LabError> {
    match source {
        DraftSource::Assembly(text) => assemble(text),
        DraftSource::Genome(genome) => {
            let bytes = genome.encode().map_err(LabError::Genome)?;
            let digest = genome_digest_v1(&bytes);
            Ok(AssembledGenome {
                genome: genome.clone(),
                bytes,
                digest,
                isa_version: u32::from(ISA_VERSION),
            })
        }
        DraftSource::Bytes(bytes) => {
            let genome = Genome::decode(bytes).map_err(LabError::Genome)?;
            let canonical = genome.encode().map_err(LabError::Genome)?;
            if canonical.as_slice() != bytes.as_slice() {
                return Err(LabError::NonCanonicalGenome);
            }
            let digest = genome_digest_v1(&canonical);
            Ok(AssembledGenome {
                genome,
                bytes: canonical,
                digest,
                isa_version: u32::from(ISA_VERSION),
            })
        }
    }
}

/// FSM state of a draft at its current revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DraftState {
    /// Created or edited; no validation result exists for this revision yet.
    Editing,
    /// Current revision validated without structural errors.
    Valid,
    /// Current revision validated with structural errors.
    Invalid,
}

impl DraftState {
    /// Stable human-readable name.
    pub const fn name(self) -> &'static str {
        match self {
            DraftState::Editing => "Editing",
            DraftState::Valid => "Valid",
            DraftState::Invalid => "Invalid",
        }
    }
}

/// Validation result stamped with the draft id and revision it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftValidation {
    /// Draft this response was produced for.
    pub draft_id: DraftId,
    /// Revision of the draft source when validation ran.
    pub revision: DraftRevision,
    /// Full validation report (errors, warnings, stats, digest).
    pub report: ValidationReport,
}

impl DraftValidation {
    /// True when the validated source has no structural errors.
    pub fn is_valid(&self) -> bool {
        self.report.is_valid()
    }

    /// Domain-separated digest when validation compiled a valid genome.
    pub fn digest(&self) -> Option<[u8; 32]> {
        self.report.digest
    }
}

/// Result of checking whether a draft can be applied.
///
/// `Available` only means the current revision is structurally valid and its
/// digest is known; it does not perform or authorize a world intervention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyGate {
    /// Current revision is valid and can be handed to an apply workflow.
    Available {
        /// Draft identifier.
        draft_id: DraftId,
        /// Validated current revision.
        revision: DraftRevision,
        /// Domain-separated genome digest of the compiled canonical bytes.
        digest: [u8; 32],
    },
    /// Current revision is not valid (or has not been validated).
    Unavailable {
        /// Draft identifier.
        draft_id: DraftId,
        /// Current revision.
        revision: DraftRevision,
        /// Current FSM state explaining unavailability.
        state: DraftState,
    },
}

impl ApplyGate {
    /// True for [`ApplyGate::Available`].
    pub const fn is_available(&self) -> bool {
        matches!(self, ApplyGate::Available { .. })
    }

    /// Digest when the gate is available.
    pub const fn digest(&self) -> Option<[u8; 32]> {
        match self {
            ApplyGate::Available { digest, .. } => Some(*digest),
            ApplyGate::Unavailable { .. } => None,
        }
    }
}

/// Immutable record of one draft revision's source content.
///
/// Snapshots never change after creation; validation state lives on the
/// current [`Draft`], and old revisions remain available for comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSnapshot {
    /// Draft identifier.
    pub id: DraftId,
    /// Revision number.
    pub revision: DraftRevision,
    /// Previous revision, if this snapshot was produced by an edit.
    pub parent: Option<DraftRevision>,
    /// Immutable source content of this revision.
    pub source: DraftSource,
}

/// A draft head at its current revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    id: DraftId,
    revision: DraftRevision,
    parent: Option<DraftRevision>,
    source: DraftSource,
    state: DraftState,
    validation: Option<DraftValidation>,
}

impl Draft {
    fn new(id: DraftId, source: DraftSource) -> Self {
        Self {
            id,
            revision: DraftRevision(1),
            parent: None,
            source,
            state: DraftState::Editing,
            validation: None,
        }
    }

    fn edited(&self, source: DraftSource) -> Result<Self, LabError> {
        let revision = self
            .revision
            .next()
            .ok_or(LabError::RevisionExhausted(self.id))?;
        Ok(Self {
            id: self.id,
            revision,
            parent: Some(self.revision),
            source,
            state: DraftState::Editing,
            validation: None,
        })
    }

    /// Draft identifier (stable across revisions).
    pub const fn id(&self) -> DraftId {
        self.id
    }

    /// Current monotonic revision.
    pub const fn revision(&self) -> DraftRevision {
        self.revision
    }

    /// Parent revision, if this draft was produced by an edit.
    pub const fn parent(&self) -> Option<DraftRevision> {
        self.parent
    }

    /// Current immutable source content.
    pub const fn source(&self) -> &DraftSource {
        &self.source
    }

    /// Current FSM state.
    pub const fn state(&self) -> DraftState {
        self.state
    }

    /// Validation result for the current revision, if validation has run.
    pub const fn validation(&self) -> Option<&DraftValidation> {
        self.validation.as_ref()
    }

    /// Digest of the current revision when it is validated and valid.
    pub fn digest(&self) -> Option<[u8; 32]> {
        self.validation
            .as_ref()
            .filter(|v| self.state == DraftState::Valid && v.report.is_valid())
            .and_then(|v| v.report.digest)
    }

    /// Immutable snapshot of this revision's source content.
    pub fn snapshot(&self) -> DraftSnapshot {
        DraftSnapshot {
            id: self.id,
            revision: self.revision,
            parent: self.parent,
            source: self.source.clone(),
        }
    }

    /// Compile the current source into canonical bytes and digest.
    pub fn compile(&self) -> Result<AssembledGenome, LabError> {
        compile_draft_source(&self.source)
    }

    /// Check whether this draft can be applied without a caller-supplied
    /// validation response.
    pub fn apply_gate_without_response(&self) -> Result<ApplyGate, LabError> {
        if self.state == DraftState::Valid {
            let validation = self
                .validation
                .as_ref()
                .ok_or(LabError::ValidationMismatch {
                    draft_id: self.id,
                    revision: self.revision,
                })?;
            self.verified_gate(validation)
        } else {
            Ok(ApplyGate::Unavailable {
                draft_id: self.id,
                revision: self.revision,
                state: self.state,
            })
        }
    }

    /// Check whether this draft can be applied using a validation response.
    ///
    /// A response for another draft returns [`LabError::DraftMismatch`], a
    /// response for an older revision returns [`LabError::StaleRevision`], and
    /// a response that differs from the stored current validation returns
    /// [`LabError::ValidationMismatch`]. Invalid reports yield
    /// [`ApplyGate::Unavailable`]; valid reports must carry a digest.
    pub fn apply_gate(&self, response: &DraftValidation) -> Result<ApplyGate, LabError> {
        if response.draft_id != self.id {
            return Err(LabError::DraftMismatch {
                response: response.draft_id,
                expected: self.id,
            });
        }
        if response.revision != self.revision {
            return Err(LabError::StaleRevision {
                draft_id: self.id,
                current: self.revision,
                stale: response.revision,
            });
        }
        if self.validation.as_ref() != Some(response) {
            return Err(LabError::ValidationMismatch {
                draft_id: self.id,
                revision: self.revision,
            });
        }
        if self.state != DraftState::Valid {
            return Ok(ApplyGate::Unavailable {
                draft_id: self.id,
                revision: self.revision,
                state: self.state,
            });
        }
        self.verified_gate(response)
    }

    fn verified_gate(&self, validation: &DraftValidation) -> Result<ApplyGate, LabError> {
        if !validation.report.is_valid() {
            return Ok(ApplyGate::Unavailable {
                draft_id: self.id,
                revision: self.revision,
                state: DraftState::Invalid,
            });
        }
        let digest = validation
            .report
            .digest
            .ok_or(LabError::MissingDigest { draft_id: self.id })?;
        Ok(ApplyGate::Available {
            draft_id: self.id,
            revision: self.revision,
            digest,
        })
    }

    /// Current validation response, if the draft has been validated.
    pub const fn validation_response(&self) -> Option<&DraftValidation> {
        self.validation.as_ref()
    }
}

/// Deterministic in-memory Genome Lab session.
///
/// The session links the draft FSM, official validation/compare and the
/// sandbox (see [`crate::sandbox`]). It has no live-world handle, no RNG, no
/// filesystem and no network access.
#[derive(Debug, Clone)]
pub struct GenomeLab {
    next_id: u64,
    drafts: BTreeMap<DraftId, Draft>,
    snapshots: BTreeMap<(DraftId, DraftRevision), DraftSnapshot>,
}

impl Default for GenomeLab {
    fn default() -> Self {
        Self::new()
    }
}

impl GenomeLab {
    /// Create an empty lab session. The first draft receives id `1`.
    pub fn new() -> Self {
        Self {
            next_id: 1,
            drafts: BTreeMap::new(),
            snapshots: BTreeMap::new(),
        }
    }

    /// Create a new draft from any source. The source is not validated until
    /// [`GenomeLab::validate_draft`] is called; even invalid assembly can be
    /// drafted and inspected.
    pub fn create_draft(&mut self, source: impl Into<DraftSource>) -> Result<Draft, LabError> {
        let raw = self.next_id;
        let id = DraftId::from_raw(raw).ok_or(LabError::IdSpaceExhausted)?;
        self.next_id = raw.checked_add(1).ok_or(LabError::IdSpaceExhausted)?;
        let draft = Draft::new(id, source.into());
        self.snapshots
            .insert((draft.id, draft.revision), draft.snapshot());
        self.drafts.insert(id, draft.clone());
        Ok(draft)
    }

    /// Convenience wrapper: create a draft from assembly text.
    pub fn create_assembly(&mut self, text: &str) -> Result<Draft, LabError> {
        self.create_draft(DraftSource::Assembly(text.to_string()))
    }

    /// Convenience wrapper: create a draft from an immutable genome value.
    pub fn create_from_genome(&mut self, genome: &Genome) -> Result<Draft, LabError> {
        self.create_draft(DraftSource::from(genome))
    }

    /// Number of drafts in the session (all revisions share one draft id).
    pub fn draft_count(&self) -> usize {
        self.drafts.len()
    }

    /// Borrow the current head of a draft.
    pub fn draft(&self, id: DraftId) -> Option<&Draft> {
        self.drafts.get(&id)
    }

    /// Borrow the immutable snapshot of the current revision.
    pub fn current_snapshot(&self, id: DraftId) -> Option<&DraftSnapshot> {
        self.drafts
            .get(&id)
            .map(|draft| (draft.id, draft.revision))
            .and_then(|key| self.snapshots.get(&key))
    }

    /// Borrow an immutable snapshot of a specific revision.
    pub fn snapshot_revision(
        &self,
        id: DraftId,
        revision: DraftRevision,
    ) -> Option<&DraftSnapshot> {
        self.snapshots.get(&(id, revision))
    }

    /// Iterate immutable snapshots of one draft in ascending revision order.
    pub fn history(&self, id: DraftId) -> impl Iterator<Item = &DraftSnapshot> {
        self.snapshots
            .iter()
            .filter(move |((snapshot_id, _), _)| *snapshot_id == id)
            .map(|(_, snapshot)| snapshot)
    }

    /// Edit a draft with optimistic concurrency control.
    ///
    /// `expected_revision` must equal the current revision; otherwise the edit
    /// is rejected with [`LabError::StaleRevision`]. A successful edit creates
    /// a new revision in [`DraftState::Editing`] and leaves all earlier
    /// snapshots and the original genome untouched.
    pub fn edit_draft(
        &mut self,
        id: DraftId,
        expected_revision: DraftRevision,
        source: impl Into<DraftSource>,
    ) -> Result<Draft, LabError> {
        let current = self.drafts.get(&id).ok_or(LabError::UnknownDraft(id))?;
        if current.revision != expected_revision {
            return Err(LabError::StaleRevision {
                draft_id: id,
                current: current.revision,
                stale: expected_revision,
            });
        }
        let next = current.edited(source.into())?;
        self.snapshots
            .insert((next.id, next.revision), next.snapshot());
        self.drafts.insert(id, next.clone());
        Ok(next)
    }

    /// Validate the current revision of a draft and update its FSM state.
    ///
    /// Validation is deterministic and pure with respect to the source; the
    /// returned response is stamped with the current draft id and revision.
    pub fn validate_draft(&mut self, id: DraftId) -> Result<DraftValidation, LabError> {
        let source = self
            .drafts
            .get(&id)
            .ok_or(LabError::UnknownDraft(id))?
            .source
            .clone();
        let draft = self.drafts.get_mut(&id).ok_or(LabError::UnknownDraft(id))?;
        let report = validate_draft_source(&source);
        let state = if report.is_valid() {
            DraftState::Valid
        } else {
            DraftState::Invalid
        };
        let validation = DraftValidation {
            draft_id: draft.id,
            revision: draft.revision,
            report,
        };
        draft.state = state;
        draft.validation = Some(validation.clone());
        Ok(validation)
    }

    /// Validate a draft and immediately compile it if valid.
    pub fn validate_and_compile(
        &mut self,
        id: DraftId,
    ) -> Result<(DraftValidation, Option<AssembledGenome>), LabError> {
        let validation = self.validate_draft(id)?;
        let compiled = if validation.report.is_valid() {
            Some(compile_draft_source(&self.drafts[&id].source)?)
        } else {
            None
        };
        Ok((validation, compiled))
    }

    /// Check the apply gate for the current draft revision using a response.
    pub fn apply_gate(
        &self,
        id: DraftId,
        response: &DraftValidation,
    ) -> Result<ApplyGate, LabError> {
        let draft = self.drafts.get(&id).ok_or(LabError::UnknownDraft(id))?;
        draft.apply_gate(response)
    }

    /// Check the apply gate without a caller-supplied response (uses the
    /// stored validation result of the current revision).
    pub fn apply_gate_current(&self, id: DraftId) -> Result<ApplyGate, LabError> {
        let draft = self.drafts.get(&id).ok_or(LabError::UnknownDraft(id))?;
        draft.apply_gate_without_response()
    }

    /// Compare the compiled genomes of two revisions of the same draft.
    ///
    /// The comparison uses positional alignment and reports it as assumed
    /// unless explicit mutation provenance were available (it is not part of
    /// the core v1 format). Invalid or non-canonical sources return the
    /// corresponding [`LabError`].
    pub fn compare_revisions(
        &self,
        id: DraftId,
        left: DraftRevision,
        right: DraftRevision,
    ) -> Result<CompareReport, LabError> {
        if !self.drafts.contains_key(&id) {
            return Err(LabError::UnknownDraft(id));
        }
        let left_snapshot = self
            .snapshot_revision(id, left)
            .ok_or(LabError::UnknownRevision {
                draft_id: id,
                revision: left,
            })?;
        let right_snapshot =
            self.snapshot_revision(id, right)
                .ok_or(LabError::UnknownRevision {
                    draft_id: id,
                    revision: right,
                })?;
        let left = compile_draft_source(&left_snapshot.source)?;
        let right = compile_draft_source(&right_snapshot.source)?;
        compare(&left.genome, &right.genome)
    }
}

//! Multi-tab document workspace on top of the single-draft [`GenomeLabState`].
//!
//! Each tab owns an independent [`GenomeLabState`] (draft FSM, edit buffer,
//! validation, compare, sandbox and apply dialog), file metadata, saved
//! baseline and per-tab selection/scroll state. The workspace dereferences to
//! the active tab's document so existing single-document operations continue
//! to work on the active tab while inactive tabs stay parked and untouched.
//!
//! Everything here is UI-local: no simulation, `SimBridge`, protocol or
//! world state is touched.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;

#[allow(unused_imports)]
use super::*;

/// Maximum number of simultaneously open Genome Lab document tabs.
pub(crate) const MAX_GENOME_TABS: usize = 32;

/// Stable identifier of one document tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DocumentTabId(u64);

impl DocumentTabId {
    pub(crate) const fn from_raw(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    pub(crate) const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for DocumentTabId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "doc-{}", self.0)
    }
}

/// Where the tab's document came from (UI-local provenance, never a trust
/// claim about the genome).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DocumentOrigin {
    Untitled,
    Template(GenomeTemplateId),
    File(PathBuf),
    VgenFile(PathBuf),
    SelectedCell { cell_id: Option<u64> },
    Reference { index: usize, name: String },
}

/// Saved-text baseline used for the dirty predicate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DocumentBaseline {
    /// Legacy/imported draft without a file baseline: dirty mirrors the
    /// existing draft predicate (`edit_buffer != committed_source` or a
    /// committed revision newer than the initial one).
    LegacyDraft,
    /// New template/unsaved document that has never been written to a file.
    Unsaved,
    /// Exact source text last read from or written to a file.
    Saved(String),
}

/// One open Genome Lab document tab.
#[derive(Debug, Clone)]
pub(crate) struct GenomeTab {
    pub(crate) id: DocumentTabId,
    pub(crate) title: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) origin: DocumentOrigin,
    pub(crate) baseline: DocumentBaseline,
    pub(crate) document: GenomeLabState,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) scroll_offset: f32,
}

impl GenomeTab {
    /// True when the tab has content changes not captured by its saved
    /// baseline (file or unsaved template/new document).
    pub(crate) fn is_dirty(&self) -> bool {
        match &self.baseline {
            DocumentBaseline::LegacyDraft => self.document.has_unsaved_changes(),
            DocumentBaseline::Unsaved => true,
            DocumentBaseline::Saved(saved) => {
                self.document.is_dirty()
                    || self.document.edit_buffer() != saved
                    || self.document.committed_source() != saved
            }
        }
    }

    pub(crate) fn mark_saved(&mut self, path: PathBuf, source: String) {
        self.title = files::file_name_lossy(&path);
        self.path = Some(path.clone());
        self.origin = DocumentOrigin::File(path);
        self.baseline = DocumentBaseline::Saved(source);
    }
}

/// Errors of tab workspace mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceError {
    TabLimitReached,
    TabIdExhausted,
    DocumentRejected,
}

impl WorkspaceError {
    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            WorkspaceError::TabLimitReached => "lab.doc.err.tab_limit",
            WorkspaceError::TabIdExhausted => "lab.doc.err.tab_id_exhausted",
            WorkspaceError::DocumentRejected => "lab.doc.err.document_rejected",
        }
    }
}

/// Process-local tab workspace; always contains at least one tab.
#[derive(Debug, Clone)]
pub(crate) struct GenomeLabWorkspace {
    tabs: Vec<GenomeTab>,
    active: usize,
    next_id: u64,
}

impl GenomeLabWorkspace {
    pub(crate) fn new(untitled_label: &str) -> Self {
        Self::new_with_active_id(untitled_label, None)
    }

    pub(crate) fn new_with_active_id(
        untitled_label: &str,
        persisted_active_tab: Option<u64>,
    ) -> Self {
        let initial_id = persisted_active_tab
            .and_then(DocumentTabId::from_raw)
            .unwrap_or(DocumentTabId(1));
        let next_id = initial_id.0.checked_add(1).unwrap_or(1);
        let tab = GenomeTab {
            id: initial_id,
            title: format!("{untitled_label} {}", initial_id.raw()),
            path: None,
            origin: DocumentOrigin::Untitled,
            baseline: DocumentBaseline::LegacyDraft,
            document: GenomeLabState::new(),
            selection: None,
            scroll_offset: 0.0,
        };
        Self {
            tabs: vec![tab],
            active: 0,
            next_id,
        }
    }

    pub(crate) fn tabs(&self) -> &[GenomeTab] {
        &self.tabs
    }

    pub(crate) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(crate) fn active_index(&self) -> usize {
        self.active
    }

    pub(crate) fn active_tab(&self) -> &GenomeTab {
        &self.tabs[self.active]
    }

    pub(crate) fn active_tab_mut(&mut self) -> &mut GenomeTab {
        &mut self.tabs[self.active]
    }

    pub(crate) fn active_tab_id(&self) -> DocumentTabId {
        self.tabs[self.active].id
    }

    /// Forwards the buffer replacement to the active tab document. Kept as an
    /// inherent method so two-phase borrows like
    /// `workspace.set_edit_buffer(workspace.committed_source().to_owned())`
    /// compile through the workspace without deref-coercion conflicts.
    pub(crate) fn set_edit_buffer(&mut self, text: impl Into<String>) {
        self.tabs[self.active].document.set_edit_buffer(text);
    }

    pub(crate) fn tab_index(&self, id: DocumentTabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub(crate) fn tab_by_id(&self, id: DocumentTabId) -> Option<&GenomeTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub(crate) fn tab_by_id_mut(&mut self, id: DocumentTabId) -> Option<&mut GenomeTab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn allocate_id(&mut self) -> Result<DocumentTabId, WorkspaceError> {
        let id = DocumentTabId::from_raw(self.next_id).ok_or(WorkspaceError::TabIdExhausted)?;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(WorkspaceError::TabIdExhausted)?;
        Ok(id)
    }

    fn push_tab(&mut self, mut tab: GenomeTab) -> Result<DocumentTabId, WorkspaceError> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached);
        }
        let id = self.allocate_id()?;
        tab.id = id;
        let index = self.tabs.len();
        self.tabs.push(tab);
        self.active = index;
        Ok(id)
    }

    /// Creates a new editable untitled document tab and activates it.
    pub(crate) fn open_untitled(
        &mut self,
        untitled_label: &str,
    ) -> Result<DocumentTabId, WorkspaceError> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached);
        }
        let id = self.allocate_id()?;
        let mut document = GenomeLabState::new();
        let _ = document.load_assembly_source("", false);
        let tab = GenomeTab {
            id,
            title: format!("{untitled_label} {}", id.raw()),
            path: None,
            origin: DocumentOrigin::Untitled,
            baseline: DocumentBaseline::LegacyDraft,
            document,
            selection: None,
            scroll_offset: 0.0,
        };
        let index = self.tabs.len();
        self.tabs.push(tab);
        self.active = index;
        Ok(id)
    }

    /// Creates a new tab from deterministic template source and validates it.
    pub(crate) fn open_template(
        &mut self,
        template: GenomeTemplateId,
        title: String,
    ) -> Result<DocumentTabId, WorkspaceError> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached);
        }
        let mut document = GenomeLabState::new();
        document
            .load_assembly_source(template.source(), true)
            .map_err(|_| WorkspaceError::DocumentRejected)?;
        let tab = GenomeTab {
            id: DocumentTabId(0),
            title,
            path: None,
            origin: DocumentOrigin::Template(template),
            baseline: DocumentBaseline::Unsaved,
            document,
            selection: None,
            scroll_offset: 0.0,
        };
        self.push_tab(tab)
    }

    /// Opens an `.asm` file's source as a new active tab; invalid assembly is
    /// still opened as a draft with validation diagnostics.
    pub(crate) fn open_asm_file(
        &mut self,
        path: PathBuf,
        title: String,
        source: String,
    ) -> Result<DocumentTabId, WorkspaceError> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached);
        }
        let mut document = GenomeLabState::new();
        let _ = document.load_assembly_source(&source, true);
        let tab = GenomeTab {
            id: DocumentTabId(0),
            title,
            path: Some(path.clone()),
            origin: DocumentOrigin::File(path),
            baseline: DocumentBaseline::Saved(source),
            document,
            selection: None,
            scroll_offset: 0.0,
        };
        self.push_tab(tab)
    }

    /// Imports canonical VGEN bytes into a new draft tab and validates it.
    pub(crate) fn open_imported_genome(
        &mut self,
        genome_ref: Option<GenomeRefV1>,
        bytes: &[u8],
        title: String,
        origin: DocumentOrigin,
    ) -> Result<DocumentTabId, String> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached.label_key().to_string());
        }
        let mut document = GenomeLabState::new();
        document.load_genome(genome_ref, bytes)?;
        document.validate().map_err(|error| error.to_string())?;
        let tab = GenomeTab {
            id: DocumentTabId(0),
            title,
            path: None,
            origin,
            baseline: DocumentBaseline::LegacyDraft,
            document,
            selection: None,
            scroll_offset: 0.0,
        };
        self.push_tab(tab)
            .map_err(|error| error.label_key().to_string())
    }

    /// Imports a validated `.vgen` disassembly into a new tab; the file path
    /// is kept only as origin so Save never overwrites the binary `.vgen` with
    /// text.
    pub(crate) fn open_vgen_import(
        &mut self,
        source_path: PathBuf,
        source: String,
        bytes: &[u8],
        title: String,
    ) -> Result<DocumentTabId, String> {
        if self.tabs.len() >= MAX_GENOME_TABS {
            return Err(WorkspaceError::TabLimitReached.label_key().to_string());
        }
        let mut document = GenomeLabState::new();
        document.load_genome(None, bytes)?;
        document.validate().map_err(|error| error.to_string())?;
        let baseline = DocumentBaseline::Saved(document.committed_source().to_string());
        let tab = GenomeTab {
            id: DocumentTabId(0),
            title,
            path: None,
            origin: DocumentOrigin::VgenFile(source_path),
            baseline,
            document,
            selection: None,
            scroll_offset: 0.0,
        };
        let _ = source;
        self.push_tab(tab)
            .map_err(|error| error.label_key().to_string())
    }

    /// Imports a built-in reference genome into a new clean draft tab.
    pub(crate) fn open_reference_genome(
        &mut self,
        index: usize,
        name: String,
        bytes: &[u8],
    ) -> Result<DocumentTabId, String> {
        self.open_imported_genome(
            None,
            bytes,
            name.clone(),
            DocumentOrigin::Reference { index, name },
        )
    }

    /// Switches the active document tab; returns `true` when the index changed.
    pub(crate) fn switch_to_index(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    pub(crate) fn switch_to_id(&mut self, id: DocumentTabId) -> bool {
        match self.tab_index(id) {
            Some(index) => self.switch_to_index(index),
            None => false,
        }
    }

    /// Cycles document tabs (Ctrl+Tab / Ctrl+Shift+Tab).
    pub(crate) fn switch_next(&mut self, forward: bool) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let next = if forward {
            (self.active + 1) % self.tabs.len()
        } else {
            (self.active + self.tabs.len() - 1) % self.tabs.len()
        };
        self.switch_to_index(next)
    }

    /// Removes a tab by id; closing the last tab installs a fresh untitled
    /// legacy tab with the next id. Returns `true` when a tab was removed.
    pub(crate) fn close_tab_id(&mut self, id: DocumentTabId, untitled_label: &str) -> bool {
        match self.tab_index(id) {
            Some(index) => self.close_tab_index(index, untitled_label),
            None => false,
        }
    }

    fn close_tab_index(&mut self, index: usize, untitled_label: &str) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        if self.tabs.len() == 1 {
            let id = self.allocate_id().unwrap_or(DocumentTabId(1));
            self.tabs[0] = GenomeTab {
                id,
                title: format!("{untitled_label} {}", id.raw()),
                path: None,
                origin: DocumentOrigin::Untitled,
                baseline: DocumentBaseline::LegacyDraft,
                document: GenomeLabState::new(),
                selection: None,
                scroll_offset: 0.0,
            };
            self.active = 0;
            return true;
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if index == self.active && self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    pub(crate) fn mark_tab_saved(
        &mut self,
        id: DocumentTabId,
        path: PathBuf,
        source: String,
    ) -> bool {
        match self.tab_by_id_mut(id) {
            Some(tab) => {
                tab.mark_saved(path, source);
                true
            }
            None => false,
        }
    }

    pub(crate) fn has_unsaved_changes(&self) -> bool {
        self.tabs.iter().any(GenomeTab::is_dirty)
    }

    pub(crate) fn dirty_tab_count(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.is_dirty()).count()
    }
}

impl Deref for GenomeLabWorkspace {
    type Target = GenomeLabState;

    fn deref(&self) -> &Self::Target {
        &self.tabs[self.active].document
    }
}

impl DerefMut for GenomeLabWorkspace {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.tabs[self.active].document
    }
}

/// Non-color status notice for document/file operations.
#[derive(Debug, Clone)]
pub(crate) struct LabNotice {
    pub(crate) message_key: &'static str,
    pub(crate) error: Option<GenomeFileError>,
    pub(crate) detail: Option<String>,
}

impl LabNotice {
    pub(crate) fn message(message_key: &'static str) -> Self {
        Self {
            message_key,
            error: None,
            detail: None,
        }
    }

    pub(crate) fn error(message_key: &'static str, error: GenomeFileError) -> Self {
        Self {
            message_key,
            error: Some(error),
            detail: None,
        }
    }

    pub(crate) fn with_detail(message_key: &'static str, detail: String) -> Self {
        Self {
            message_key,
            error: None,
            detail: Some(detail),
        }
    }
}

/// Kind of pending dirty guard prompt shown in the active Genome Lab surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabGuardKind {
    CloseTab(DocumentTabId),
}

/// Pending in-window dirty prompt (Cancel / Discard / Save).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LabGuardRequest {
    pub(crate) kind: LabGuardKind,
}

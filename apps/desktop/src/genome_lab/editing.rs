#[allow(unused_imports)]
use super::*;

impl GenomeLabState {
    pub fn new() -> Self {
        Self {
            lab: GenomeLab::new(),
            base: None,
            draft_id: None,
            committed_source: String::new(),
            edit_buffer: String::new(),
            editor_document: EditorDocument::new(""),
            cursor: 0,
            compiled: None,
            validation: None,
            validation_error: None,
            line_map: Vec::new(),
            tab: GenomeLabTab::Editor,
            compare: CompareState::default(),
            sandbox: SandboxState::default(),
            apply: ApplyState::default(),
            last_error: None,
            last_message_key: None,
            last_dirty_edit: false,
        }
    }

    // -- accessors ---------------------------------------------------------

    pub fn tab(&self) -> GenomeLabTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: GenomeLabTab) {
        self.tab = tab;
    }

    pub fn base(&self) -> Option<&BaseGenome> {
        self.base.as_ref()
    }

    pub fn draft_id(&self) -> Option<DraftId> {
        self.draft_id
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.draft_id.and_then(|id| self.lab.draft(id))
    }

    pub fn revision(&self) -> Option<DraftRevision> {
        self.draft().map(Draft::revision)
    }

    pub fn draft_state(&self) -> Option<DraftState> {
        self.draft().map(Draft::state)
    }

    pub fn committed_source(&self) -> &str {
        &self.committed_source
    }

    pub fn edit_buffer(&self) -> &str {
        &self.edit_buffer
    }

    /// Editor-core document mirror for the active draft.
    pub fn editor_document(&self) -> &EditorDocument {
        &self.editor_document
    }

    /// Synchronize the editor-core document and text buffer from a viewport
    /// edit (document content, undo history and selection stay in `document`).
    pub fn sync_from_editor_document(&mut self, document: EditorDocument, cursor: usize) {
        self.edit_buffer = document.source().to_string();
        self.editor_document = document;
        self.cursor = cursor.min(self.edit_buffer.chars().count());
        self.last_dirty_edit = false;
    }

    fn rebuild_editor_document_from_buffer(&mut self) {
        let mut document = EditorDocument::new(self.edit_buffer.clone());
        if self.edit_buffer == self.committed_source
            && let (Some(id), Some(revision)) = (self.draft_id, self.revision())
        {
            document.bind_draft(id, revision);
        }
        self.editor_document = document;
        self.cursor = self.cursor.min(self.edit_buffer.chars().count());
    }

    /// Accept a validation response only when it matches the bound draft and
    /// unchanged buffer; a stale response leaves the document untouched.
    pub fn accept_editor_validation(
        &mut self,
        validation: &DraftValidation,
    ) -> Result<(), vitagene_genome_editor::document::DocumentError> {
        self.editor_document
            .accept_validation_revision(validation)?;
        self.validation = Some(validation.clone());
        self.validation_error = None;
        Ok(())
    }

    /// Replace the unsaved edit buffer (UI-local text editing only).
    /// Clear derived validation/compare/sandbox/apply state after a raw-word
    /// patch mutated the uncommitted edit buffer (no silent stale data).
    pub(crate) fn invalidate_derived_after_buffer_patch(&mut self) {
        self.validation = None;
        self.validation_error = None;
        self.compare.report = None;
        self.compare.error = None;
        self.sandbox.invalidate();
        self.apply.reset_all();
        self.last_error = None;
    }

    pub fn set_edit_buffer(&mut self, text: impl Into<String>) {
        self.edit_buffer = text.into();
        self.cursor = self.edit_buffer.chars().count();
        self.editor_document = EditorDocument::new(self.edit_buffer.clone());
        self.last_dirty_edit = false;
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.edit_buffer.chars().count());
    }

    pub fn is_dirty(&self) -> bool {
        self.edit_buffer != self.committed_source
    }

    /// Honest v1 unsaved predicate for the close prompt: either an uncommitted
    /// edit buffer or a committed draft revision newer than the initial one.
    pub fn has_unsaved_changes(&self) -> bool {
        self.is_dirty() || self.revision().is_some_and(|revision| revision.raw() > 1)
    }

    pub fn validation(&self) -> Option<&DraftValidation> {
        self.validation.as_ref()
    }

    pub fn validation_error(&self) -> Option<&str> {
        self.validation_error.as_deref()
    }

    pub fn compiled(&self) -> Option<&AssembledGenome> {
        self.compiled.as_ref()
    }

    pub fn line_map(&self) -> &[EditorLine] {
        &self.line_map
    }

    pub fn compare_state(&self) -> &CompareState {
        &self.compare
    }

    pub fn sandbox_state(&self) -> &SandboxState {
        &self.sandbox
    }

    pub fn apply_state(&self) -> &ApplyState {
        &self.apply
    }

    pub fn apply_state_mut(&mut self) -> &mut ApplyState {
        &mut self.apply
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn last_message_key(&self) -> Option<&'static str> {
        self.last_message_key
    }

    /// True when the editor rejected an edit but rolled back the buffer.
    pub fn last_dirty_edit(&self) -> bool {
        self.last_dirty_edit
    }

    pub fn apply_gate(&self) -> Option<Result<ApplyGate, LabError>> {
        self.draft_id.map(|id| self.lab.apply_gate_current(id))
    }

    // -- draft loading and editing ----------------------------------------

    /// Load arbitrary assembly source into this document state, replacing the
    /// previous local draft. Invalid assembly is still opened as a draft so
    /// the editor can show diagnostics; `validate` runs the official validator
    /// immediately when requested.
    pub(crate) fn load_assembly_source(
        &mut self,
        source: &str,
        validate: bool,
    ) -> Result<DraftId, String> {
        let mut next = Self::new();
        let draft = next
            .lab
            .create_draft(DraftSource::Assembly(source.to_string()))
            .map_err(|error| error.to_string())?;
        let draft_id = draft.id();
        let draft_revision = draft.revision();
        let compiled = compile_draft_source(&DraftSource::Assembly(source.to_string())).ok();
        next.base = compiled.as_ref().map(|assembled| BaseGenome {
            genome_ref: None,
            digest: assembled.digest,
            bytes: assembled.bytes.clone(),
            text: source.to_string(),
        });
        next.draft_id = Some(draft_id);
        next.committed_source = source.to_string();
        next.edit_buffer = source.to_string();
        next.editor_document = {
            let mut document = EditorDocument::new(source.to_string());
            document.bind_draft(draft_id, draft_revision);
            document
        };
        next.cursor = next.edit_buffer.chars().count();
        next.line_map = analyze_source(&next.committed_source, compiled.as_ref());
        next.compiled = compiled;
        next.tab = GenomeLabTab::Editor;
        next.last_message_key = Some("lab.loaded");
        if validate {
            let _ = next.validate();
        }
        *self = next;
        Ok(draft.id())
    }

    /// Load canonical VGEN v1 bytes from `GetGenome` into a new local draft.
    ///
    /// Returns `Ok(None)` when the same genome digest is already loaded (the
    /// local draft and unsaved buffer are preserved).
    pub fn load_genome(
        &mut self,
        genome_ref: Option<GenomeRefV1>,
        bytes: &[u8],
    ) -> Result<Option<DraftId>, String> {
        let digest = genome_digest_v1(bytes);
        if let Some(base) = &self.base
            && base.digest == digest
            && self.draft_id.is_some()
        {
            return Ok(None);
        }
        let genome = decode_genome(bytes).map_err(|error| error.to_string())?;
        let text = disassemble(&genome);
        let assembled = compile_draft_source(&DraftSource::Assembly(text.clone()))
            .map_err(|error| error.to_string())?;
        if assembled.bytes != bytes {
            return Err("canonical assembly round-trip mismatch".to_string());
        }
        let canonical_digest = genome_digest_v1(&assembled.bytes);
        if canonical_digest != digest {
            return Err("canonical genome digest mismatch".to_string());
        }

        // A new genome starts a fresh local session; old drafts were never
        // applied to the world and keep no live handle.
        self.lab = GenomeLab::new();
        let draft = self
            .lab
            .create_draft(DraftSource::Assembly(text.clone()))
            .map_err(|error| error.to_string())?;
        let draft_id = draft.id();
        let draft_revision = draft.revision();
        self.base = Some(BaseGenome {
            genome_ref,
            digest,
            bytes: assembled.bytes.clone(),
            text: text.clone(),
        });
        self.draft_id = Some(draft_id);
        self.committed_source = text.clone();
        self.edit_buffer = text.clone();
        self.editor_document = {
            let mut document = EditorDocument::new(text);
            document.bind_draft(draft_id, draft_revision);
            document
        };
        self.cursor = self.edit_buffer.chars().count();
        self.compiled = Some(assembled);
        self.validation = None;
        self.validation_error = None;
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.tab = GenomeLabTab::Editor;
        self.compare = CompareState::default();
        self.sandbox.invalidate();
        self.apply.reset_all();
        self.last_error = None;
        self.last_message_key = Some("lab.loaded");
        self.last_dirty_edit = false;
        Ok(Some(draft.id()))
    }

    /// Local text editing of the draft buffer (not yet a draft revision).
    pub fn text_insert(&mut self, ch: char) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        chars.insert(index, ch);
        self.edit_buffer = chars.into_iter().collect();
        self.cursor = index + 1;
        self.rebuild_editor_document_from_buffer();
        self.last_dirty_edit = false;
    }

    pub fn text_backspace(&mut self) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        if self.cursor == 0 || chars.is_empty() {
            return;
        }
        let index = self.cursor.min(chars.len());
        chars.remove(index - 1);
        self.edit_buffer = chars.into_iter().collect();
        self.cursor = index - 1;
        self.rebuild_editor_document_from_buffer();
        self.last_dirty_edit = false;
    }

    pub fn text_delete(&mut self) {
        let mut chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        if index >= chars.len() {
            return;
        }
        chars.remove(index);
        self.edit_buffer = chars.into_iter().collect();
        self.rebuild_editor_document_from_buffer();
        self.last_dirty_edit = false;
    }

    pub fn cursor_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn cursor_right(&mut self) {
        let len = self.edit_buffer.chars().count();
        self.cursor = (self.cursor + 1).min(len);
    }

    pub fn cursor_home(&mut self) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut start = index;
        while start > 0 && chars[start - 1] != '\n' {
            start -= 1;
        }
        self.cursor = start;
    }

    pub fn cursor_end(&mut self) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut end = index;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        self.cursor = end;
    }

    pub fn cursor_vertical(&mut self, delta: i32) {
        let chars: Vec<char> = self.edit_buffer.chars().collect();
        let index = self.cursor.min(chars.len());
        let mut line_start = index;
        while line_start > 0 && chars[line_start - 1] != '\n' {
            line_start -= 1;
        }
        let column = index - line_start;
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        for (i, ch) in chars.iter().enumerate() {
            if *ch == '\n' {
                lines.push((start, i));
                start = i + 1;
            }
        }
        lines.push((start, chars.len()));
        let current_line = lines
            .iter()
            .position(|(s, e)| index >= *s && index <= *e)
            .unwrap_or(0);
        let target_line = if delta < 0 {
            current_line.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (current_line + delta as usize).min(lines.len().saturating_sub(1))
        };
        let (target_start, target_end) = lines[target_line];
        self.cursor = (target_start + column).min(target_end);
    }

    /// Cursor line (1-based) in the edit buffer.
    #[allow(dead_code)]
    pub fn cursor_line(&self) -> usize {
        self.edit_buffer
            .chars()
            .take(self.cursor)
            .filter(|ch| *ch == '\n')
            .count()
            + 1
    }

    pub fn revert_edit_buffer(&mut self) {
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        self.rebuild_editor_document_from_buffer();
        self.last_error = None;
        self.last_message_key = Some("lab.reverted");
        self.last_dirty_edit = false;
    }

    pub(super) fn apply_committed_source(&mut self, source: String, revision: DraftRevision) {
        self.committed_source = source;
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        if self.editor_document.source() != self.committed_source {
            self.editor_document = EditorDocument::new(self.committed_source.clone());
        } else {
            self.editor_document.commit();
        }
        if let Some(id) = self.draft_id {
            self.editor_document.bind_draft(id, revision);
        }
        self.validation = None;
        self.validation_error = None;
        self.compiled =
            compile_draft_source(&DraftSource::Assembly(self.committed_source.clone())).ok();
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.sandbox.invalidate();
        self.apply.reset_all();
        self.last_error = None;
        self.last_dirty_edit = false;
        self.last_message_key = Some("lab.saved_revision");
    }

    /// Commit the edit buffer as a new immutable draft revision.
    ///
    /// On stale `expected_revision` the edit is rejected and the uncommitted
    /// buffer is rolled back to the committed revision.
    pub fn commit_buffer(
        &mut self,
        expected_revision: DraftRevision,
    ) -> Result<DraftRevision, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let current = self
            .draft()
            .map(Draft::revision)
            .ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let source = self.edit_buffer.clone();
        match self
            .lab
            .edit_draft(id, expected_revision, DraftSource::Assembly(source.clone()))
        {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(source, revision);
                Ok(revision)
            }
            Err(LabError::StaleRevision { current, stale, .. }) => {
                let error = DraftEditError::StaleRevision {
                    expected: stale,
                    current,
                };
                self.rollback_stale(error.clone());
                Err(error)
            }
            Err(other) => Err(DraftEditError::from(other)),
        }
    }

    pub(super) fn rollback_stale(&mut self, error: DraftEditError) {
        self.edit_buffer = self.committed_source.clone();
        self.cursor = self.edit_buffer.chars().count();
        if self.editor_document.source() != self.committed_source {
            self.editor_document = EditorDocument::new(self.committed_source.clone());
            if let (Some(id), Some(revision)) = (self.draft_id, self.revision()) {
                self.editor_document.bind_draft(id, revision);
            }
        } else {
            self.editor_document.rollback();
        }
        self.last_error = Some(error.to_string());
        self.last_message_key = Some("lab.edit_rollback");
        self.last_dirty_edit = true;
    }

    /// Commit the buffer (if dirty) and validate the current revision.
    pub fn save_and_validate(
        &mut self,
        expected_revision: DraftRevision,
    ) -> Result<DraftValidation, DraftEditError> {
        if self.is_dirty() {
            self.commit_buffer(expected_revision)?;
        }
        self.validate()
    }

    /// Replace one source line and commit it as a new revision.
    pub fn patch_line(
        &mut self,
        expected_revision: DraftRevision,
        line: usize,
        new_text: &str,
    ) -> Result<DraftRevision, DraftEditError> {
        let current = self.revision().ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let lines: Vec<&str> = self.committed_source.split('\n').collect();
        if line == 0 || line > lines.len() {
            return Err(DraftEditError::InvalidLine {
                line,
                line_count: lines.len(),
            });
        }
        let mut next: Vec<String> = lines.iter().map(|s| (*s).to_string()).collect();
        next[line - 1] = new_text.to_string();
        let source = next.join("\n");
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        match self
            .lab
            .edit_draft(id, expected_revision, DraftSource::Assembly(source.clone()))
        {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(source, revision);
                Ok(revision)
            }
            Err(error) => Err(DraftEditError::from(error)),
        }
    }

    /// Raw-word patch with optimistic `expected_revision` and
    /// `expected_word` guards. Unknown opcodes are preserved as raw words.
    pub fn patch_word(
        &mut self,
        expected_revision: DraftRevision,
        gene: u16,
        pc: u32,
        expected_word: u32,
        new_word: u32,
    ) -> Result<DraftRevision, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let current = self.revision().ok_or(DraftEditError::NoDraft)?;
        if current != expected_revision {
            let error = DraftEditError::StaleRevision {
                expected: expected_revision,
                current,
            };
            self.rollback_stale(error.clone());
            return Err(error);
        }
        let source = self.committed_source.clone();
        let assembled = compile_draft_source(&DraftSource::Assembly(source))
            .map_err(|_| DraftEditError::UncompiledDraft)?;
        let mut genome = assembled.genome;
        let gene_slot = genome
            .genes
            .get_mut(gene as usize)
            .ok_or(DraftEditError::UnknownInstruction { gene, pc })?;
        let pc_slot = gene_slot
            .instructions
            .get_mut(pc as usize)
            .ok_or(DraftEditError::UnknownInstruction { gene, pc })?;
        let actual_word = pc_slot.word();
        if actual_word != expected_word {
            return Err(DraftEditError::StaleWord {
                gene,
                pc,
                expected_word,
                actual_word,
            });
        }
        *pc_slot = Instruction::from_word(new_word);
        let new_source = disassemble(&genome);
        match self.lab.edit_draft(
            id,
            expected_revision,
            DraftSource::Assembly(new_source.clone()),
        ) {
            Ok(draft) => {
                let revision = draft.revision();
                self.apply_committed_source(new_source, revision);
                Ok(revision)
            }
            Err(error) => Err(DraftEditError::from(error)),
        }
    }

    /// Reverse line mapping: find the source line of `(gene, pc)`.
    pub fn line_for_instruction(&self, gene: u16, pc: u32) -> Option<usize> {
        self.line_map.iter().find_map(|line| {
            line.instruction
                .and_then(|mapped| (mapped.gene == gene && mapped.pc == pc).then_some(line.number))
        })
    }

    // -- validation --------------------------------------------------------

    /// Run the official validation helper for the current draft revision.
    pub fn validate(&mut self) -> Result<DraftValidation, DraftEditError> {
        let id = self.draft_id.ok_or(DraftEditError::NoDraft)?;
        let validation = self.lab.validate_draft(id)?;
        self.validation_error = None;
        self.compiled =
            compile_draft_source(&DraftSource::Assembly(self.committed_source.clone())).ok();
        self.line_map = analyze_source(&self.committed_source, self.compiled.as_ref());
        self.validation = Some(validation.clone());
        let _ = self.editor_document.accept_validation_revision(&validation);
        self.last_error = None;
        self.last_message_key = Some("lab.validated");
        Ok(validation)
    }

    /// Split validation report into structural errors and semantic warnings.
    pub fn validation_view(&self) -> Option<ValidationView> {
        let validation = self.validation.as_ref()?;
        Some(build_validation_view(&validation.report))
    }

    // -- compare -----------------------------------------------------------

    pub fn set_compare_sides(&mut self, left: CompareSource, right: CompareSource) {
        self.compare.left = left;
        self.compare.right = right;
    }

    pub(super) fn compile_source_for(
        &self,
        source: CompareSource,
    ) -> Result<(Vec<u8>, String), String> {
        let id = self.draft_id.ok_or_else(|| "no draft loaded".to_string())?;
        match source {
            CompareSource::Base => self
                .base
                .as_ref()
                .map(|base| (base.bytes.clone(), "BASE".to_string()))
                .ok_or_else(|| "no base genome loaded".to_string()),
            CompareSource::Current => {
                let draft = self
                    .lab
                    .draft(id)
                    .ok_or_else(|| "no draft loaded".to_string())?;
                let compiled = compile_draft_source(draft.source()).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, "CURRENT".to_string()))
            }
            CompareSource::Parent => {
                let draft = self
                    .lab
                    .draft(id)
                    .ok_or_else(|| "no draft loaded".to_string())?;
                let parent = draft
                    .parent()
                    .ok_or_else(|| "draft has no parent revision".to_string())?;
                let snapshot = self
                    .lab
                    .snapshot_revision(id, parent)
                    .ok_or_else(|| "parent revision missing".to_string())?;
                let compiled = compile_draft_source(&snapshot.source).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, format!("R{}", parent.raw())))
            }
            CompareSource::Revision(revision) => {
                let snapshot = self
                    .lab
                    .snapshot_revision(id, revision)
                    .ok_or_else(|| format!("revision r{} not found", revision.raw()))?;
                let compiled = compile_draft_source(&snapshot.source).map_err(|e| e.to_string())?;
                Ok((compiled.bytes, format!("R{}", revision.raw())))
            }
        }
    }

    /// Compare the selected compare sides using the official compare helper.
    pub fn run_compare(&mut self) -> Result<CompareReport, String> {
        let left = self.compare.left;
        let right = self.compare.right;
        let (left_bytes, left_label) = match self.compile_source_for(left) {
            Ok(value) => value,
            Err(error) => {
                self.compare.report = None;
                self.compare.error = Some(error.clone());
                return Err(error);
            }
        };
        let (right_bytes, right_label) = match self.compile_source_for(right) {
            Ok(value) => value,
            Err(error) => {
                self.compare.report = None;
                self.compare.error = Some(error.clone());
                return Err(error);
            }
        };
        match compare_bytes(&left_bytes, &right_bytes) {
            Ok(report) => {
                self.compare.left_label = left_label;
                self.compare.right_label = right_label;
                self.compare.error = None;
                self.compare.report = Some(report.clone());
                Ok(report)
            }
            Err(error) => {
                let message = error.to_string();
                self.compare.report = None;
                self.compare.error = Some(message.clone());
                Err(message)
            }
        }
    }

    pub fn compare_current_to_base(&mut self) -> Result<CompareReport, String> {
        self.set_compare_sides(CompareSource::Base, CompareSource::Current);
        self.run_compare()
    }

    pub fn compare_current_to_parent(&mut self) -> Result<CompareReport, String> {
        self.set_compare_sides(CompareSource::Parent, CompareSource::Current);
        self.run_compare()
    }

    /// Compare two arbitrary canonical VGEN v1 byte strings (UI-only report).
    pub fn compare_two_genomes(
        &mut self,
        left_label: &str,
        left_bytes: &[u8],
        right_label: &str,
        right_bytes: &[u8],
    ) -> Result<CompareReport, String> {
        match compare_bytes(left_bytes, right_bytes) {
            Ok(report) => {
                self.compare.left_label = left_label.to_string();
                self.compare.right_label = right_label.to_string();
                self.compare.report = Some(report.clone());
                self.compare.error = None;
                Ok(report)
            }
            Err(error) => {
                let message = error.to_string();
                self.compare.report = None;
                self.compare.error = Some(message.clone());
                Err(message)
            }
        }
    }
}

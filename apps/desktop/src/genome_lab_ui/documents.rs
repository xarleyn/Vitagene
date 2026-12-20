#[allow(unused_imports)]
use super::*;

use std::path::{Path, PathBuf};

use gpui::PathPromptOptions;

use crate::genome_lab::{
    DocumentOrigin, GenomeFileError, GenomeTemplateId, LabGuardKind, LabGuardRequest, LabNotice,
    WorkspaceError, file_name_lossy, import_vgen_file, push_recent_file, read_asm_file,
    write_asm_file, write_vgen_file,
};

const GENOME_FILE_EXT_ASM: &str = "asm";
const GENOME_FILE_EXT_VGEN: &str = "vgen";

fn sanitized_text(value: &str) -> String {
    crate::i18n::sanitize_display(value)
}

fn short_digest_hex(digest: &[u8; 32], chars: usize) -> String {
    let hex: String = digest.iter().map(|byte| format!("{byte:02X}")).collect();
    short_hex(&hex, chars)
}

fn workspace_error_notice(error: WorkspaceError) -> LabNotice {
    LabNotice::message(error.label_key())
}

fn invalid_document_notice(detail: String) -> LabNotice {
    LabNotice::error(
        "lab.doc.file_import_failed",
        GenomeFileError::InvalidVgen(detail),
    )
}

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Shared view-state / notice helpers
    // ------------------------------------------------------------------

    fn lab_untitled_label(&self) -> String {
        tr(self.ui.language, "lab.doc.untitled")
    }

    pub(crate) fn genome_lab_apply_busy(&self) -> bool {
        self.genome_lab_apply_pending.is_some() || self.genome_lab.apply_state().open
    }

    fn document_actions_blocked(&mut self) -> bool {
        if self.genome_lab_apply_busy() {
            self.lab_notice = Some(LabNotice::message("lab.doc.busy_apply"));
            true
        } else {
            false
        }
    }

    pub(crate) fn genome_lab_surface_active(&self) -> bool {
        self.ui.overlay == Overlay::GenomeLab || self.detached_genome_editor_active()
    }

    /// Brings the Genome Lab surface into view without toggling it off when it
    /// is already visible (used by palette document commands).
    pub(crate) fn genome_lab_ensure_surface(&mut self, cx: &mut Context<Self>) {
        if self.detached_genome_editor_active() {
            self.focus_detached_genome_editor(cx);
        } else if self.ui.overlay != Overlay::GenomeLab {
            self.ui.open_overlay(Overlay::GenomeLab);
        }
        cx.notify();
    }

    /// Captures the active surface selection/scroll into the active tab before
    /// switching or closing it. The cursor already lives in the document.
    pub(crate) fn capture_active_tab_view_state(&mut self) {
        let selection = self.genome_lab_selection;
        let scroll_offset = self.genome_lab_scroll_offset;
        let tab = self.genome_lab.active_tab_mut();
        tab.selection = selection;
        tab.scroll_offset = scroll_offset;
    }

    /// Restores per-tab selection/scroll into the main overlay fields and the
    /// detached window view-state mirror.
    pub(crate) fn restore_active_tab_view_state(&mut self) {
        self.lab_tab_scroll
            .scroll_to_item(self.genome_lab.active_index());
        self.lab_editor.notice_key = None;
        self.lab_editor.notice_detail = None;
        self.lab_editor.fold_notice_key = None;
        let (id, cursor, selection, scroll_offset) = {
            let tab = self.genome_lab.active_tab();
            (
                tab.id,
                tab.document.cursor(),
                tab.selection,
                tab.scroll_offset,
            )
        };
        self.genome_lab_selection = selection;
        self.genome_lab_scroll_offset = scroll_offset;
        self.genome_lab.set_cursor(cursor);
        let slot = &mut self.detached.genome_editor;
        slot.active_tab = self.ui.genome_editor_tab;
        slot.view_state.tab = self.ui.genome_editor_tab;
        slot.view_state.document_tab_id = Some(id);
        slot.view_state.cursor = cursor;
        slot.view_state.selection = selection;
        slot.view_state.scroll_offset = scroll_offset;
    }

    fn switch_lab_surface_to_editor(&mut self) {
        self.ui.genome_editor_tab = GenomeLabTab::Editor;
        self.genome_lab.set_tab(GenomeLabTab::Editor);
        self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
    }

    fn finish_document_change(&mut self, cx: &mut Context<Self>) {
        self.genome_lab.set_tab(self.ui.genome_editor_tab);
        let tab_id = self.genome_lab.active_tab_id();
        self.ui.genome_editor_active_document = Some(tab_id.raw());
        self.restore_active_tab_view_state();
        self.sync_ui_session_file();
        cx.notify();
    }

    /// Synchronizes shared active-tab id into the UI session and refreshes
    /// both windows after a document switch/open/close.
    fn finish_document_switch(&mut self, cx: &mut Context<Self>) {
        self.genome_lab.set_tab(self.ui.genome_editor_tab);
        let tab_id = self.genome_lab.active_tab_id();
        self.ui.genome_editor_active_document = Some(tab_id.raw());
        self.restore_active_tab_view_state();
        self.sync_ui_session_file();
        cx.notify();
    }

    pub(crate) fn genome_lab_record_recent_file(&mut self, path: &Path) {
        if push_recent_file(&mut self.ui.genome_editor_recent_files, path) {
            self.lab_popup = LabPopup::Closed;
        }
    }

    pub(crate) fn genome_lab_window_title(&self) -> String {
        let tab = self.genome_lab.active_tab();
        let dirty_marker = if tab.is_dirty() { " ●" } else { "" };
        let path = tab
            .path
            .as_ref()
            .map(|path| format!(" — {}", sanitized_text(&path.to_string_lossy())))
            .unwrap_or_default();
        format!(
            "{} · {}{dirty_marker}{path}",
            crate::runtime_windows::GENOME_EDITOR_WINDOW_TITLE,
            sanitized_text(&tab.title),
        )
    }

    // ------------------------------------------------------------------
    // Templates / new / open
    // ------------------------------------------------------------------

    pub(crate) fn genome_lab_new_empty_tab(&mut self, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        self.capture_active_tab_view_state();
        let label = self.lab_untitled_label();
        match self.genome_lab.open_untitled(&label) {
            Ok(_) => {
                self.lab_popup = LabPopup::Closed;
                self.lab_notice = Some(LabNotice::message("lab.doc.created_untitled"));
                self.switch_lab_surface_to_editor();
                self.finish_document_change(cx);
            }
            Err(error) => {
                self.lab_notice = Some(workspace_error_notice(error));
                cx.notify();
            }
        }
    }

    pub(crate) fn genome_lab_new_from_template(
        &mut self,
        template: GenomeTemplateId,
        cx: &mut Context<Self>,
    ) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        self.capture_active_tab_view_state();
        let title = tr(self.ui.language, template.label_key());
        match self.genome_lab.open_template(template, title) {
            Ok(_) => {
                self.lab_popup = LabPopup::Closed;
                self.lab_notice = Some(LabNotice::with_detail(
                    "lab.doc.created_template",
                    tr(self.ui.language, template.label_key()),
                ));
                self.switch_lab_surface_to_editor();
                self.finish_document_change(cx);
            }
            Err(error) => {
                self.lab_notice = Some(workspace_error_notice(error));
                cx.notify();
            }
        }
    }

    pub(crate) fn genome_lab_open_file_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        let io = self.lab_file_io.clone();
        match read_asm_file(io.as_ref(), path) {
            Err(error) => {
                self.lab_notice = Some(LabNotice::error("lab.doc.file_open_failed", error));
                cx.notify();
            }
            Ok(source) => {
                self.capture_active_tab_view_state();
                let title = sanitized_text(&file_name_lossy(path));
                match self
                    .genome_lab
                    .open_asm_file(path.to_path_buf(), title, source)
                {
                    Ok(_) => {
                        self.lab_popup = LabPopup::Closed;
                        self.lab_notice = Some(LabNotice::with_detail(
                            "lab.doc.opened",
                            sanitized_text(&path.to_string_lossy()),
                        ));
                        self.genome_lab_record_recent_file(path);
                        self.switch_lab_surface_to_editor();
                        self.finish_document_change(cx);
                    }
                    Err(error) => {
                        self.lab_notice = Some(workspace_error_notice(error));
                        cx.notify();
                    }
                }
            }
        }
    }

    fn lab_dialog_directory(&self) -> PathBuf {
        if let Some(path) = self.genome_lab.active_tab().path.as_ref()
            && let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            return parent.to_path_buf();
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    fn lab_suggested_save_name(&self, extension: &str) -> String {
        let tab = self.genome_lab.active_tab();
        if let Some(path) = tab.path.as_ref()
            && let Some(name) = path.file_name().and_then(|name| name.to_str())
        {
            return name.to_string();
        }
        match &tab.origin {
            DocumentOrigin::Template(template) => {
                if extension.eq_ignore_ascii_case(GENOME_FILE_EXT_ASM) {
                    template.suggested_file_name().to_string()
                } else {
                    let stem = template
                        .suggested_file_name()
                        .rsplit_once('.')
                        .map(|(stem, _)| stem)
                        .unwrap_or("genome");
                    format!("{stem}.{extension}")
                }
            }
            DocumentOrigin::VgenFile(path) => {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("genome");
                format!("{stem}.{extension}")
            }
            _ => format!("untitled-{}.{extension}", tab.id.raw()),
        }
    }

    pub(crate) fn genome_lab_open_prompt(&mut self, cx: &mut Context<Self>) {
        let prompt = tr(self.ui.language, "lab.file.open_prompt");
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        };
        let receiver = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |runtime, cx| {
                        runtime.lab_notice = Some(LabNotice::error(
                            "lab.doc.file_open_failed",
                            GenomeFileError::Io(format!("{error:#}")),
                        ));
                        cx.notify();
                    });
                    None
                }
                Err(_) => None,
            };
            if let Some(path) = selected {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.genome_lab_open_file_path(&path, cx);
                });
            }
        })
        .detach();
    }

    // ------------------------------------------------------------------
    // Save / Save As
    // ------------------------------------------------------------------

    /// Commits the unsaved edit buffer as a new draft revision and validates
    /// the current revision. Returns the committed source text.
    fn lab_commit_and_validate(&mut self, force_commit: bool) -> Result<String, LabNotice> {
        let Some(revision) = self.genome_lab.revision() else {
            return Err(LabNotice::message("lab.doc.err.no_draft"));
        };
        if (force_commit || self.genome_lab.is_dirty())
            && let Err(error) = self.genome_lab.commit_buffer(revision)
        {
            return Err(LabNotice::error(
                "lab.file.err.assembly",
                GenomeFileError::Assembly(error.to_string()),
            ));
        }
        if self.genome_lab.revision().is_none() {
            return Err(LabNotice::message("lab.doc.err.no_draft"));
        }
        if let Err(error) = self.genome_lab.validate() {
            return Err(LabNotice::error(
                "lab.file.err.assembly",
                GenomeFileError::Assembly(error.to_string()),
            ));
        }
        Ok(self.genome_lab.committed_source().to_string())
    }

    /// Commits, validates, atomically writes the active tab source to `path`
    /// and updates the saved baseline/path/recent list on success.
    pub(crate) fn genome_lab_save_active_to_path(
        &mut self,
        path: &Path,
        as_new_path: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.document_actions_blocked() {
            cx.notify();
            return false;
        }
        self.sync_lab_editor(cx);
        let was_dirty = self.genome_lab.is_dirty();
        self.lab_editor_format_on_save(cx);
        self.sync_lab_editor(cx);
        let source = match self.lab_commit_and_validate(was_dirty) {
            Ok(source) => source,
            Err(notice) => {
                self.lab_notice = Some(notice);
                cx.notify();
                return false;
            }
        };
        let io = self.lab_file_io.clone();
        match write_asm_file(io.as_ref(), path, &source) {
            Err(error) => {
                self.lab_notice = Some(LabNotice::error("lab.doc.file_save_failed", error));
                cx.notify();
                false
            }
            Ok(written_path) => {
                let id = self.genome_lab.active_tab_id();
                self.genome_lab
                    .mark_tab_saved(id, written_path.clone(), source);
                self.genome_lab_record_recent_file(&written_path);
                let key = if as_new_path {
                    "lab.doc.saved_as"
                } else {
                    "lab.doc.saved"
                };
                self.lab_notice = Some(LabNotice::with_detail(
                    key,
                    sanitized_text(&written_path.to_string_lossy()),
                ));
                self.finish_document_change(cx);
                true
            }
        }
    }

    fn lab_finish_pending_close_after_save(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.lab_pending_close_after_save.take() else {
            return;
        };
        if matches!(
            self.lab_guard,
            Some(LabGuardRequest {
                kind: LabGuardKind::CloseTab(guard_id)
            }) if guard_id == tab_id
        ) {
            self.lab_guard = None;
        }
        if self.genome_lab.tab_by_id(tab_id).is_some() {
            self.genome_lab_close_tab_now(tab_id, cx);
        }
    }

    fn spawn_save_as_prompt(&mut self, cx: &mut Context<Self>) {
        let directory = self.lab_dialog_directory();
        let suggested = self.lab_suggested_save_name(GENOME_FILE_EXT_ASM);
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(path))) => {
                let _ = this.update(cx, |runtime, cx| {
                    let saved = runtime.genome_lab_save_active_to_path(&path, true, cx);
                    if saved {
                        runtime.lab_finish_pending_close_after_save(cx);
                    } else {
                        runtime.lab_pending_close_after_save = None;
                        cx.notify();
                    }
                });
            }
            Ok(Ok(None)) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.lab_pending_close_after_save = None;
                    cx.notify();
                });
            }
            Ok(Err(error)) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.lab_pending_close_after_save = None;
                    runtime.lab_notice = Some(LabNotice::error(
                        "lab.doc.file_save_failed",
                        GenomeFileError::Io(format!("{error:#}")),
                    ));
                    cx.notify();
                });
            }
            Err(_) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.lab_pending_close_after_save = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// File-aware Save (Ctrl+S / toolbar Save). Commits and validates the
    /// draft synchronously; writes immediately when a path is known, else
    /// asks for a destination through `prompt_for_new_path`.
    pub(crate) fn genome_lab_file_save_action(&mut self, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        if self.genome_lab.draft().is_none() {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.no_draft"));
            cx.notify();
            return;
        }
        if let Some(path) = self.genome_lab.active_tab().path.clone() {
            let _ = self.genome_lab_save_active_to_path(&path, false, cx);
            return;
        }
        // Synchronously advance the draft revision/validation even before the
        // asynchronous native Save As prompt resolves (old Ctrl+S contract).
        self.sync_lab_editor(cx);
        let was_dirty = self.genome_lab.is_dirty();
        self.lab_editor_format_on_save(cx);
        self.sync_lab_editor(cx);
        let committed = self.lab_commit_and_validate(was_dirty);
        if let Err(notice) = committed {
            self.lab_notice = Some(notice);
            cx.notify();
            return;
        }
        self.spawn_save_as_prompt(cx);
        cx.notify();
    }

    pub(crate) fn genome_lab_save_as_action(&mut self, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        if self.genome_lab.draft().is_none() {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.no_draft"));
            cx.notify();
            return;
        }
        self.spawn_save_as_prompt(cx);
        cx.notify();
    }

    // ------------------------------------------------------------------
    // VGEN import / export
    // ------------------------------------------------------------------

    pub(crate) fn genome_lab_export_to_path(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.document_actions_blocked() {
            cx.notify();
            return false;
        }
        self.sync_lab_editor(cx);
        let was_dirty = self.genome_lab.is_dirty();
        self.lab_editor_format_on_save(cx);
        self.sync_lab_editor(cx);
        let source = match self.lab_commit_and_validate(was_dirty) {
            Ok(source) => source,
            Err(notice) => {
                self.lab_notice = Some(notice);
                cx.notify();
                return false;
            }
        };
        if !self.genome_lab.validation().is_some_and(|v| v.is_valid()) {
            let detail = self
                .genome_lab
                .validation_view()
                .and_then(|view| view.errors.first().map(|error| error.message.clone()))
                .unwrap_or_else(|| tr(self.ui.language, "lab.validation_invalid"));
            self.lab_notice = Some(LabNotice::error(
                "lab.doc.file_export_failed",
                GenomeFileError::Assembly(detail),
            ));
            cx.notify();
            return false;
        }
        let io = self.lab_file_io.clone();
        match write_vgen_file(io.as_ref(), path, &source) {
            Err(error) => {
                self.lab_notice = Some(LabNotice::error("lab.doc.file_export_failed", error));
                cx.notify();
                false
            }
            Ok(exported) => {
                self.genome_lab_record_recent_file(&exported.path);
                let detail = format!(
                    "{} bytes · {}",
                    exported.bytes_len,
                    short_digest_hex(&exported.digest, 16)
                );
                self.lab_notice = Some(LabNotice::with_detail("lab.doc.exported", detail));
                self.finish_document_change(cx);
                true
            }
        }
    }

    pub(crate) fn genome_lab_export_prompt(&mut self, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        if self.genome_lab.draft().is_none() {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.no_draft"));
            cx.notify();
            return;
        }
        let directory = self.lab_dialog_directory();
        let suggested = self.lab_suggested_save_name(GENOME_FILE_EXT_VGEN);
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(path))) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.genome_lab_export_to_path(&path, cx);
                });
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.lab_notice = Some(LabNotice::error(
                        "lab.doc.file_export_failed",
                        GenomeFileError::Io(format!("{error:#}")),
                    ));
                    cx.notify();
                });
            }
            Err(_) => {}
        })
        .detach();
    }

    pub(crate) fn genome_lab_import_vgen_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        let io = self.lab_file_io.clone();
        match import_vgen_file(io.as_ref(), path) {
            Err(error) => {
                self.lab_notice = Some(LabNotice::error("lab.doc.file_import_failed", error));
                cx.notify();
            }
            Ok(imported) => {
                self.capture_active_tab_view_state();
                let title = sanitized_text(&file_name_lossy(path));
                let result = self.genome_lab.open_vgen_import(
                    path.to_path_buf(),
                    imported.source,
                    &imported.bytes,
                    title,
                );
                match result {
                    Ok(_) => {
                        self.lab_popup = LabPopup::Closed;
                        let detail = format!(
                            "{} bytes · {}",
                            imported.bytes.len(),
                            short_digest_hex(&imported.digest, 16)
                        );
                        self.lab_notice =
                            Some(LabNotice::with_detail("lab.doc.imported_vgen", detail));
                        self.genome_lab_record_recent_file(path);
                        self.switch_lab_surface_to_editor();
                        self.finish_document_change(cx);
                    }
                    Err(detail) => {
                        self.lab_notice = Some(invalid_document_notice(sanitized_text(&detail)));
                        cx.notify();
                    }
                }
            }
        }
    }

    pub(crate) fn genome_lab_import_vgen_prompt(&mut self, cx: &mut Context<Self>) {
        let prompt = tr(self.ui.language, "lab.file.import_prompt");
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        };
        let receiver = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |runtime, cx| {
                        runtime.lab_notice = Some(LabNotice::error(
                            "lab.doc.file_import_failed",
                            GenomeFileError::Io(format!("{error:#}")),
                        ));
                        cx.notify();
                    });
                    None
                }
                Err(_) => None,
            };
            if let Some(path) = selected {
                let _ = this.update(cx, |runtime, cx| {
                    runtime.genome_lab_import_vgen_path(&path, cx);
                });
            }
        })
        .detach();
    }

    // ------------------------------------------------------------------
    // Selected cell / reference library imports
    // ------------------------------------------------------------------

    fn lab_import_genome_bytes_new_tab(
        &mut self,
        genome_ref: Option<GenomeRefV1>,
        bytes: &[u8],
        title: String,
        origin: DocumentOrigin,
        notice_key: &'static str,
        notice_detail: String,
    ) -> bool {
        self.capture_active_tab_view_state();
        match self
            .genome_lab
            .open_imported_genome(genome_ref, bytes, title, origin)
        {
            Ok(_) => {
                self.lab_popup = LabPopup::Closed;
                self.lab_notice = Some(LabNotice::with_detail(
                    notice_key,
                    sanitized_text(&notice_detail),
                ));
                self.switch_lab_surface_to_editor();
                self.finish_document_change_without_cx();
                true
            }
            Err(detail) => {
                self.lab_notice = Some(invalid_document_notice(sanitized_text(&detail)));
                false
            }
        }
    }

    fn finish_document_change_without_cx(&mut self) {
        self.genome_lab.set_tab(self.ui.genome_editor_tab);
        let tab_id = self.genome_lab.active_tab_id();
        self.ui.genome_editor_active_document = Some(tab_id.raw());
        self.restore_active_tab_view_state();
        self.sync_ui_session_file();
    }

    pub(crate) fn genome_lab_import_selected_cell_action(&mut self, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        let Some(cell_id) = self.selected_cell_id() else {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.no_cell"));
            cx.notify();
            return;
        };
        let genome_ref = self
            .cell_details
            .as_ref()
            .filter(|cache| cache.details.cell_id == cell_id)
            .map(|cache| cache.details.genome.clone())
            .or_else(|| self.genome_view.genome.clone());
        let Some(genome_ref) = genome_ref else {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.cell_unavailable"));
            cx.notify();
            return;
        };
        self.genome_lab_request_cell_import(cell_id, genome_ref, cx);
        cx.notify();
    }

    /// A leaderboard sample can be dead or have a different genome from
    /// the current selection. Never borrow unrelated viewer bytes.
    pub(crate) fn genome_lab_request_cell_import(
        &mut self,
        cell_id: u64,
        genome: GenomeRefV1,
        cx: &mut Context<Self>,
    ) {
        if self.document_actions_blocked() {
            return;
        }
        self.sync_lab_editor(cx);
        self.lab_pending_cell_import = None;
        let matches_view = self.genome_view.genome.as_ref() == Some(&genome);
        if matches_view && let Some(bytes) = self.genome_view.raw_bytes.clone() {
            self.genome_lab_import_cell_bytes(cell_id, genome, &bytes);
            return;
        }
        let preview_request = self
            .genome_view
            .pending_genome_request
            .filter(|_| matches_view);
        match preview_request.map_or_else(|| self.bridge.get_genome(genome.clone()), Ok) {
            Ok(request_id) => {
                self.lab_pending_cell_import = Some(PendingGenomeImport {
                    request_id,
                    cell_id,
                    genome,
                });
                self.lab_notice = Some(LabNotice::message("lab.doc.cell_loading"));
                self.poll_requested = true;
            }
            Err(error) => self.genome_lab_import_error(&error.detail),
        }
    }

    fn genome_lab_import_cell_bytes(&mut self, cell_id: u64, genome: GenomeRefV1, bytes: &[u8]) {
        self.lab_import_genome_bytes_new_tab(
            Some(genome),
            bytes,
            format!("cell-{cell_id}.asm"),
            DocumentOrigin::SelectedCell {
                cell_id: Some(cell_id),
            },
            "lab.doc.imported_cell",
            format!("#{cell_id}"),
        );
    }

    fn genome_lab_import_error(&mut self, detail: &str) {
        self.lab_notice = Some(LabNotice::with_detail(
            "lab.doc.err.cell_loading_failed",
            sanitized_text(detail),
        ));
    }

    pub(crate) fn genome_lab_finish_pending_cell_import(&mut self, reply: &QueryReply) {
        let Some(pending) = self
            .lab_pending_cell_import
            .take_if(|pending| pending.request_id == reply.request_id)
        else {
            return;
        };
        if self.document_actions_blocked() {
            return;
        }
        match &reply.result {
            Ok(SimReplyResultV1::Genome(result)) if result.genome == pending.genome => {
                self.genome_lab_import_cell_bytes(
                    pending.cell_id,
                    pending.genome,
                    &result.genome_bytes,
                );
            }
            Err(error) => self.genome_lab_import_error(&error.detail),
            _ => self
                .genome_lab_import_error(&tr(self.ui.language, "genome.debugger.unexpected_reply")),
        }
    }

    pub(crate) fn genome_lab_import_reference(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        let Some(&(name, source)) = crate::genome_lab::library_genomes().get(index) else {
            self.lab_notice = Some(LabNotice::message("lab.doc.err.library_index"));
            cx.notify();
            return;
        };
        let genome = match vitagene_genome::assemble(source) {
            Ok(genome) => genome,
            Err(error) => {
                self.lab_notice = Some(LabNotice::error(
                    "lab.doc.file_import_failed",
                    GenomeFileError::Assembly(error.to_string()),
                ));
                cx.notify();
                return;
            }
        };
        let bytes = match genome.encode() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.lab_notice = Some(LabNotice::error(
                    "lab.doc.file_import_failed",
                    GenomeFileError::Assembly(error.to_string()),
                ));
                cx.notify();
                return;
            }
        };
        self.capture_active_tab_view_state();
        match self
            .genome_lab
            .open_reference_genome(index, name.to_string(), &bytes)
        {
            Ok(_) => {
                self.lab_popup = LabPopup::Closed;
                self.lab_notice = Some(LabNotice::with_detail(
                    "lab.doc.imported_library",
                    crate::genome_lab::library_label(
                        index,
                        tr(self.ui.language, &format!("lab.library.{name}")),
                    ),
                ));
                self.switch_lab_surface_to_editor();
                self.finish_document_change(cx);
            }
            Err(detail) => {
                self.lab_notice = Some(invalid_document_notice(sanitized_text(&detail)));
                cx.notify();
            }
        }
    }

    pub(crate) fn genome_lab_open_recent(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(path) = self.ui.genome_editor_recent_files.get(index).cloned() else {
            return;
        };
        let is_vgen = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(GENOME_FILE_EXT_VGEN));
        if is_vgen {
            self.genome_lab_import_vgen_path(&path, cx);
        } else {
            self.genome_lab_open_file_path(&path, cx);
        }
    }

    // ------------------------------------------------------------------
    // Tab switching / closing / dirty guard
    // ------------------------------------------------------------------

    pub(crate) fn genome_lab_switch_tab_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        if index == self.genome_lab.active_index() || index >= self.genome_lab.tab_count() {
            return;
        }
        self.capture_active_tab_view_state();
        if self.genome_lab.switch_to_index(index) {
            self.lab_notice = None;
            self.finish_document_change(cx);
        }
    }

    pub(crate) fn genome_lab_switch_tab_id(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        if let Some(index) = self.genome_lab.tab_index(id) {
            self.genome_lab_switch_tab_index(index, cx);
        }
    }

    pub(crate) fn genome_lab_cycle_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        if self.genome_lab.tab_count() <= 1 {
            return;
        }
        self.capture_active_tab_view_state();
        if self.genome_lab.switch_next(forward) {
            self.lab_notice = None;
            self.finish_document_change(cx);
        }
    }

    pub(crate) fn genome_lab_request_close_tab(
        &mut self,
        id: DocumentTabId,
        cx: &mut Context<Self>,
    ) {
        if self.document_actions_blocked() {
            cx.notify();
            return;
        }
        let Some(tab) = self.genome_lab.tab_by_id(id) else {
            return;
        };
        if tab.is_dirty() {
            self.lab_guard = Some(LabGuardRequest {
                kind: LabGuardKind::CloseTab(id),
            });
            cx.notify();
            return;
        }
        self.genome_lab_close_tab_now(id, cx);
    }

    pub(crate) fn genome_lab_request_close_active_tab(&mut self, cx: &mut Context<Self>) {
        let id = self.genome_lab.active_tab_id();
        self.genome_lab_request_close_tab(id, cx);
    }

    pub(crate) fn genome_lab_close_tab_now(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        if self.lab_guard.is_some_and(
            |guard| matches!(guard.kind, LabGuardKind::CloseTab(guard_id) if guard_id == id),
        ) {
            self.lab_guard = None;
        }
        self.capture_active_tab_view_state();
        let label = self.lab_untitled_label();
        if self.genome_lab.close_tab_id(id, &label) {
            self.finish_document_switch(cx);
        }
    }

    pub(crate) fn genome_lab_guard_cancel(&mut self, cx: &mut Context<Self>) {
        self.lab_guard = None;
        cx.notify();
    }

    pub(crate) fn genome_lab_guard_discard(&mut self, cx: &mut Context<Self>) {
        let Some(guard) = self.lab_guard.take() else {
            return;
        };
        match guard.kind {
            LabGuardKind::CloseTab(id) => self.genome_lab_close_tab_now(id, cx),
        }
    }

    pub(crate) fn genome_lab_guard_save(&mut self, cx: &mut Context<Self>) {
        let Some(guard) = self.lab_guard else {
            return;
        };
        let LabGuardKind::CloseTab(id) = guard.kind;
        let Some(tab) = self.genome_lab.tab_by_id(id) else {
            self.lab_guard = None;
            cx.notify();
            return;
        };
        let path = tab.path.clone();
        if self.genome_lab.active_tab_id() != id {
            self.capture_active_tab_view_state();
            if self.genome_lab.switch_to_id(id) {
                self.finish_document_switch(cx);
            }
        }
        if let Some(path) = path {
            self.lab_pending_close_after_save = Some(id);
            let saved = self.genome_lab_save_active_to_path(&path, false, cx);
            if saved {
                self.lab_finish_pending_close_after_save(cx);
            } else {
                self.lab_pending_close_after_save = None;
                cx.notify();
            }
            return;
        }
        self.lab_guard = None;
        self.lab_pending_close_after_save = Some(id);
        self.spawn_save_as_prompt(cx);
        cx.notify();
    }

    /// Returns a fresh view state for `GenomeEditorViewState` construction.
    pub(crate) fn genome_lab_current_view_state(&self, tab: GenomeLabTab) -> GenomeEditorViewState {
        let active = self.genome_lab.active_tab();
        GenomeEditorViewState {
            tab,
            document_tab_id: Some(active.id),
            cursor: active.document.cursor(),
            selection: active.selection,
            scroll_offset: active.scroll_offset,
        }
    }

    /// Ensures the active workspace tab is editable/visible after direct
    /// legacy `GenomeLabState::load_genome` mutations (used by tests and the
    /// read-only selection flow). Keeps workspace metadata in sync.
    pub(crate) fn genome_lab_sync_workspace_metadata(&mut self) {
        let id = self.genome_lab.active_tab_id();
        self.ui.genome_editor_active_document = Some(id.raw());
        if let Some(tab) = self.genome_lab.tab_by_id_mut(id) {
            tab.document.set_tab(self.ui.genome_editor_tab);
        }
        self.restore_active_tab_view_state();
    }
}

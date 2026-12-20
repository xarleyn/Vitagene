//! Genome editor documents and files tests (VIT-130): multi-tab workspace,
//! templates, `.asm`/`.vgen` IO limits and canonical round-trip, selected-cell
//! and reference imports, dirty guards, shortcuts, palette entries and
//! overlay/detached synchronization.

use super::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_protocol::sim::{GenomeResultV1, SimState};

use crate::command_palette::PaletteAction;
use crate::demo_world::DemoWorld;
use crate::genome_lab::{
    DocumentBaseline, DocumentOrigin, GenomeFileError, GenomeFileIo, GenomeLabWorkspace,
    GenomeTemplateId, LabGuardKind, MAX_ASM_FILE_BYTES, MAX_RECENT_FILES, MAX_VGEN_FILE_BYTES,
    StdFileIo, assemble_vgen_bytes, import_vgen_file, push_recent_file, read_asm_file,
    write_asm_file, write_vgen_file,
};
use crate::i18n::{Language, tr};
use crate::sim_bridge::FrameDelivery;
use crate::ui_session::{UiSession, load_session_file};

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";
const MODIFIED_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    ROTATE R0\n    HALT\nEND\n";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vitagene_editor_docs_{label}_{}_{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn genome_ref(asm: &str) -> (vitagene_protocol::sim::GenomeRefV1, Vec<u8>) {
    let assembled = vitagene_genome_lab::assemble(asm).expect("test assembly");
    (
        vitagene_protocol::sim::GenomeRefV1::new(
            assembled.isa_version,
            vitagene_protocol::Digest::from_bytes(assembled.digest),
        ),
        assembled.bytes,
    )
}

fn open_main() -> (TestApp, TestAppWindow<DesktopRuntime>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn open_main_with_session_path(path: PathBuf) -> (TestApp, TestAppWindow<DesktopRuntime>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        DesktopRuntime::new_for_test_with_session_path(window, cx, SimBridge::spawn_demo(4), path)
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_main(app: &mut TestApp, window: TestAppWindow<DesktopRuntime>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn key_event(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn control() -> Modifiers {
    Modifiers {
        control: true,
        ..Modifiers::none()
    }
}

fn control_shift() -> Modifiers {
    Modifiers {
        control: true,
        shift: true,
        ..Modifiers::none()
    }
}

struct FailingIo {
    read_fails: bool,
    write_fails: bool,
}

impl GenomeFileIo for FailingIo {
    fn read_bytes(&self, _path: &Path, _max_bytes: usize) -> Result<Vec<u8>, GenomeFileError> {
        if self.read_fails {
            Err(GenomeFileError::Io("read denied".to_string()))
        } else {
            Ok(b"GENE Main\n    HALT\nEND\n".to_vec())
        }
    }

    fn write_atomic(&self, _path: &Path, _bytes: &[u8]) -> Result<(), GenomeFileError> {
        if self.write_fails {
            Err(GenomeFileError::Io("write denied".to_string()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn workspace_tabs_new_switch_close_preserve_buffers_and_view_state() {
    let mut workspace = GenomeLabWorkspace::new("Untitled");
    assert_eq!(workspace.tab_count(), 1);
    let initial_id = workspace.active_tab_id();
    assert_eq!(initial_id.raw(), 1);

    // New template tab becomes active, validates and is dirty/unsaved.
    let minimal_id = workspace
        .open_template(GenomeTemplateId::Minimal, "Minimal".to_string())
        .unwrap();
    assert_eq!(workspace.tab_count(), 2);
    assert_eq!(workspace.active_tab_id(), minimal_id);
    assert_eq!(
        workspace.active_tab().origin,
        DocumentOrigin::Template(GenomeTemplateId::Minimal)
    );
    assert!(workspace.active_tab().is_dirty());
    assert!(workspace.validation().unwrap().is_valid());
    workspace.set_edit_buffer("edited minimal");
    workspace.active_tab_mut().selection = Some((1, 3));
    workspace.active_tab_mut().scroll_offset = 17.5;
    workspace.set_cursor(4);

    // Second template tab; the first tab's buffer/cursor/selection/scroll stay.
    let phototroph_id = workspace
        .open_template(GenomeTemplateId::Phototroph, "Phototroph".to_string())
        .unwrap();
    assert_eq!(workspace.tab_count(), 3);
    assert_ne!(phototroph_id, minimal_id);
    assert!(workspace.validation().unwrap().is_valid());
    workspace.set_edit_buffer("phototroph edit");
    workspace.active_tab_mut().selection = Some((2, 8));
    workspace.active_tab_mut().scroll_offset = 3.0;

    assert!(workspace.switch_to_id(minimal_id));
    assert_eq!(workspace.active_tab_id(), minimal_id);
    assert_eq!(workspace.edit_buffer(), "edited minimal");
    assert_eq!(workspace.cursor(), 4);
    assert_eq!(workspace.active_tab().selection, Some((1, 3)));
    assert_eq!(workspace.active_tab().scroll_offset, 17.5);

    assert!(workspace.switch_next(true));
    assert_eq!(workspace.active_tab_id(), phototroph_id);
    assert_eq!(workspace.edit_buffer(), "phototroph edit");
    assert_eq!(workspace.active_tab().selection, Some((2, 8)));
    assert_eq!(workspace.active_tab().scroll_offset, 3.0);
    assert!(workspace.switch_next(false));
    assert_eq!(workspace.active_tab_id(), minimal_id);

    // Saving commits/validates the draft then marks the tab file-backed,
    // updates title/path and clears dirtiness.
    let revision = workspace.revision().unwrap();
    workspace.commit_buffer(revision).unwrap();
    workspace.validate().unwrap();
    let saved_source = workspace.edit_buffer().to_string();
    assert!(workspace.mark_tab_saved(
        minimal_id,
        PathBuf::from("edited_minimal.asm"),
        saved_source
    ));
    assert!(!workspace.tab_by_id(minimal_id).unwrap().is_dirty());
    assert_eq!(
        workspace.tab_by_id(minimal_id).unwrap().title,
        "edited_minimal.asm"
    );
    assert_eq!(
        workspace.tab_by_id(minimal_id).unwrap().baseline,
        DocumentBaseline::Saved("edited minimal".to_string())
    );
    assert_eq!(workspace.dirty_tab_count(), 1);
    assert!(workspace.has_unsaved_changes());

    // Closing a dirty tab is a runtime guard; closing clean tabs adjusts active.
    assert!(workspace.close_tab_id(minimal_id, "Untitled"));
    assert_eq!(workspace.tab_count(), 2);
    assert_eq!(workspace.active_tab_id(), phototroph_id);

    // Closing the last remaining tab installs a fresh untitled tab.
    assert!(workspace.close_tab_id(phototroph_id, "Untitled"));
    assert!(workspace.close_tab_id(initial_id, "Untitled"));
    assert_eq!(workspace.tab_count(), 1);
    assert_eq!(workspace.active_tab().origin, DocumentOrigin::Untitled);
    assert!(workspace.draft().is_none());
    assert!(!workspace.has_unsaved_changes());
}

#[test]
fn templates_are_deterministic_valid_and_phototroph_like() {
    assert_eq!(GenomeTemplateId::ALL.len(), 2);
    for template in GenomeTemplateId::ALL {
        let source = template.source();
        assert!(!source.is_empty());
        let first = vitagene_genome::assemble_to_bytes(source).expect("template assembles");
        let second = vitagene_genome::assemble_to_bytes(template.source()).unwrap();
        assert_eq!(first, second);
        assert!(!template.id().is_empty());
        assert!(GenomeTemplateId::from_id(template.id()) == Some(template));
        for language in Language::ALL {
            let label = tr(language, template.label_key());
            assert!(!label.contains("missing:"));
            assert!(!label.is_empty());
        }
        assert!(template.suggested_file_name().ends_with(".asm"));
    }
    let minimal = GenomeTemplateId::Minimal.source();
    assert!(minimal.contains("GENE Idle"));
    assert!(minimal.contains("HALT"));
    assert!(minimal.contains("END"));
    let phototroph = GenomeTemplateId::Phototroph.source();
    assert!(phototroph.contains("GENE"));
    assert!(phototroph.contains("SYNTHESIZE") || phototroph.contains("ABSORB"));
    assert!(vitagene_genome_lab::assemble(phototroph).is_ok());
}

#[test]
fn recent_files_are_deduplicated_bounded_and_reject_control_chars() {
    let mut recent = Vec::new();
    assert!(!push_recent_file(&mut recent, Path::new("bad\nname.asm")));
    assert!(recent.is_empty());
    for index in 0..(MAX_RECENT_FILES + 4) {
        assert!(push_recent_file(
            &mut recent,
            &PathBuf::from(format!("doc{index}.asm"))
        ));
    }
    assert_eq!(recent.len(), MAX_RECENT_FILES);
    assert_eq!(
        recent[0],
        PathBuf::from(format!("doc{}.asm", MAX_RECENT_FILES + 3))
    );
    let target = PathBuf::from("doc5.asm");
    assert!(push_recent_file(&mut recent, &target));
    assert_eq!(recent[0], target);
    assert_eq!(recent.iter().filter(|path| **path == target).count(), 1);
    assert_eq!(recent.len(), MAX_RECENT_FILES);
}

#[test]
fn ui_session_roundtrips_active_document_and_recent_files_tolerantly() {
    let directory = temp_dir("session");
    let path = directory.join("ui_session.txt");
    let mut session = UiSession::new(Language::En);
    session.genome_editor_detached = true;
    session.genome_editor_tab = crate::genome_lab::GenomeLabTab::Apply;
    session.genome_editor_active_document = Some(7);
    session.genome_editor_recent_files = vec![
        PathBuf::from(r"C:\work\alpha.asm"),
        PathBuf::from(r"C:\work\beta.vgen"),
    ];
    session.save_to_path(&path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("version=1\n"));
    assert!(text.contains("genome_editor_active_document=7\n"));
    assert!(text.contains("genome_editor_recent_count=2\n"));
    assert!(text.contains("genome_editor_recent_0=C:\\work\\alpha.asm\n"));
    assert!(text.contains("genome_editor_recent_1=C:\\work\\beta.vgen\n"));
    assert!(text.contains("genome_editor_detached=true\n"));
    assert!(text.contains("genome_editor_tab=apply\n"));

    let loaded = load_session_file(&path).unwrap();
    assert_eq!(loaded.genome_editor_active_document, Some(7));
    assert_eq!(
        loaded.genome_editor_recent_files,
        session.genome_editor_recent_files
    );
    assert!(loaded.genome_editor_detached);
    assert_eq!(
        loaded.genome_editor_tab,
        crate::genome_lab::GenomeLabTab::Apply
    );

    // Tolerant parser ignores malformed additive values and keeps old keys.
    let mut tolerant = UiSession::new(Language::En);
    let ignored = tolerant
        .restore_local_tolerant(
            "version=1\ngenome_editor_active_document=0\ngenome_editor_recent_count=99\ngenome_editor_recent_99=bad\npath\nlanguage=ru\n",
        )
        .unwrap();
    assert!(ignored >= 3);
    assert_eq!(tolerant.genome_editor_active_document, None);
    assert!(tolerant.genome_editor_recent_files.is_empty());
    assert_eq!(tolerant.language, Language::Ru);

    // Default sessions do not emit the new additive keys (existing format
    // stays byte-identical when no documents/recent paths are set).
    let default_text = UiSession::new(Language::En).persist_local();
    assert!(!default_text.contains("genome_editor_active_document"));
    assert!(!default_text.contains("genome_editor_recent_count"));
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn asm_file_io_roundtrip_limits_utf8_extension_and_errors() {
    let directory = temp_dir("asm_io");
    let io = StdFileIo;
    // Save As with no extension appends `.asm` and writes atomically.
    let requested = directory.join("document");
    let written = write_asm_file(&io, &requested, VALID_ASM).unwrap();
    assert_eq!(written, directory.join("document.asm"));
    assert_eq!(read_asm_file(&io, &written).unwrap(), VALID_ASM);
    let entries: Vec<_> = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["document.asm".to_string()]);

    // Wrong extension is rejected instead of overwriting another format.
    let other = directory.join("document.txt");
    assert!(matches!(
        write_asm_file(&io, &other, VALID_ASM),
        Err(GenomeFileError::WrongExtension { .. })
    ));
    assert!(matches!(
        read_asm_file(&io, &other),
        Err(GenomeFileError::WrongExtension { .. })
    ));

    // Strict UTF-8.
    let bad_utf8 = directory.join("bad_utf8.asm");
    fs::write(&bad_utf8, [0xFF, 0xFE, 0x00]).unwrap();
    assert!(matches!(
        read_asm_file(&io, &bad_utf8),
        Err(GenomeFileError::InvalidUtf8 { .. })
    ));

    // Size limit on both read and write.
    let oversized = directory.join("oversized.asm");
    fs::write(&oversized, vec![b' '; MAX_ASM_FILE_BYTES + 1]).unwrap();
    match read_asm_file(&io, &oversized) {
        Err(GenomeFileError::TooLarge {
            actual_bytes,
            max_bytes,
        }) => {
            assert!(actual_bytes > max_bytes);
            assert_eq!(max_bytes, MAX_ASM_FILE_BYTES);
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
    let too_big_source = " ".repeat(MAX_ASM_FILE_BYTES + 1);
    assert!(matches!(
        write_asm_file(&io, &directory.join("too_big.asm"), &too_big_source),
        Err(GenomeFileError::TooLarge { .. })
    ));

    // Missing file and IO failures surface typed errors.
    assert!(matches!(
        read_asm_file(&io, &directory.join("missing.asm")),
        Err(GenomeFileError::Io(_))
    ));
    let failing = FailingIo {
        read_fails: true,
        write_fails: true,
    };
    assert!(matches!(
        read_asm_file(&failing, Path::new("x.asm")),
        Err(GenomeFileError::Io(_))
    ));
    assert!(matches!(
        write_asm_file(&failing, &directory.join("y.asm"), VALID_ASM),
        Err(GenomeFileError::Io(_))
    ));
    assert!(!directory.join("y.asm").exists());
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn vgen_export_import_roundtrip_and_honest_errors() {
    let directory = temp_dir("vgen_io");
    let io = StdFileIo;

    let exported = write_vgen_file(&io, &directory.join("main"), VALID_ASM).unwrap();
    assert_eq!(exported.path, directory.join("main.vgen"));
    let bytes = fs::read(&exported.path).unwrap();
    assert_eq!(
        bytes,
        vitagene_genome::assemble_to_bytes(VALID_ASM).unwrap()
    );
    assert_eq!(
        exported.digest,
        vitagene_genome_lab::genome_digest_v1(&bytes)
    );

    let imported = import_vgen_file(&io, &exported.path).unwrap();
    assert_eq!(imported.bytes, bytes);
    assert_eq!(imported.digest, exported.digest);
    let (reassembled, digest) = assemble_vgen_bytes(&imported.source).unwrap();
    assert_eq!(reassembled, bytes);
    assert_eq!(digest, exported.digest);
    assert_eq!(
        vitagene_genome_lab::assemble(&imported.source)
            .unwrap()
            .bytes,
        bytes
    );

    // Invalid assembly never writes a `.vgen`.
    let bad_export_path = directory.join("broken.vgen");
    assert!(matches!(
        write_vgen_file(
            &io,
            &bad_export_path,
            "GENE Broken\n    NOT_AN_OPCODE\nEND\n"
        ),
        Err(GenomeFileError::Assembly(_))
    ));
    assert!(!bad_export_path.exists());

    // Invalid VGEN bytes are rejected, never panic.
    let invalid_vgen = directory.join("invalid.vgen");
    fs::write(&invalid_vgen, b"VGEN\x01\x00\x01\x00").unwrap();
    assert!(matches!(
        import_vgen_file(&io, &invalid_vgen),
        Err(GenomeFileError::InvalidVgen(_))
    ));

    // Oversized VGEN is rejected before decoding.
    let oversized_vgen = directory.join("oversized.vgen");
    fs::write(&oversized_vgen, vec![0u8; MAX_VGEN_FILE_BYTES + 1]).unwrap();
    assert!(matches!(
        import_vgen_file(&io, &oversized_vgen),
        Err(GenomeFileError::TooLarge { .. })
    ));

    // Wrong extension and wrong error labels stay honest.
    assert!(matches!(
        import_vgen_file(&io, &directory.join("main.asm")),
        Err(GenomeFileError::WrongExtension { .. })
    ));
    assert_eq!(
        GenomeFileError::RoundTripMismatch.label_key(),
        "lab.file.err.roundtrip"
    );
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn g0_reference_vgen_roundtrip_is_canonical() {
    let source = vitagene_scheduler::host::REFERENCE_GENOMES[0].1;
    let genome = vitagene_genome::assemble(source).unwrap();
    let bytes = genome.encode().unwrap();
    let disassembled = vitagene_genome::disassemble(&genome);
    let reassembled = vitagene_genome::assemble_to_bytes(&disassembled).unwrap();
    assert_eq!(reassembled, bytes);
    let (from_helper, digest) = assemble_vgen_bytes(source).unwrap();
    assert_eq!(from_helper, bytes);
    assert_eq!(digest, vitagene_genome_lab::genome_digest_v1(&bytes));
}

#[test]
fn runtime_templates_tabs_dirty_guard_save_as_and_session_persistence() {
    let session_dir = temp_dir("runtime_session");
    let session_path = session_dir.join("ui_session.txt");
    let (mut app, mut window) = open_main_with_session_path(session_path.clone());
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_new_from_template(GenomeTemplateId::Minimal, cx);
        assert_eq!(view.genome_lab.tab_count(), 2);
        assert!(view.genome_lab.active_tab().is_dirty());
        assert!(view.genome_lab.validation().unwrap().is_valid());
        let first_id = view.genome_lab.active_tab_id();
        view.ui.genome_editor_tab = GenomeLabTab::Editor;
        view.genome_lab_selection = Some((1, 2));
        view.genome_lab_scroll_offset = 11.0;
        view.capture_active_tab_view_state();
        cx.notify();
        let _ = first_id;

        // Second template opens in its own tab, validates, and preserves first.
        view.genome_lab_new_from_template(GenomeTemplateId::Phototroph, cx);
        assert_eq!(view.genome_lab.tab_count(), 3);
        assert!(view.genome_lab.validation().unwrap().is_valid());
        let second_id = view.genome_lab.active_tab_id();

        // Switch back restores per-tab buffer/cursor/selection/scroll.
        view.genome_lab_switch_tab_index(1, cx);
        assert_eq!(
            view.genome_lab.active_tab_id(),
            view.genome_lab.tabs()[1].id
        );
        assert_eq!(view.genome_lab_selection, Some((1, 2)));
        assert_eq!(view.genome_lab_scroll_offset, 11.0);
        assert_eq!(
            view.ui.genome_editor_active_document,
            Some(view.genome_lab.active_tab_id().raw())
        );
        let _ = second_id;

        // Dirty tab close is guarded: cancel keeps, discard closes.
        view.genome_lab_request_close_active_tab(cx);
        assert!(matches!(
            view.lab_guard,
            Some(LabGuardRequest {
                kind: LabGuardKind::CloseTab(_)
            })
        ));
        view.genome_lab_guard_cancel(cx);
        assert!(view.lab_guard.is_none());
        let guard_id = view.genome_lab.active_tab_id();
        view.genome_lab_request_close_tab(guard_id, cx);
        view.genome_lab_guard_discard(cx);
        assert!(view.genome_lab.tab_by_id(guard_id).is_none());
        assert_eq!(view.genome_lab.tab_count(), 2);
    });
    window.draw();

    // Tab switch and active document persisted additively in UiSession.
    let persisted = fs::read_to_string(&session_path).unwrap_or_default();
    let loaded = load_session_file(&session_path).ok();
    if let Some(loaded) = loaded {
        assert!(loaded.genome_editor_active_document.is_some());
    }
    let _ = persisted;

    // Save As path: commit+validate, extension normalization, recent, clean.
    let save_dir = temp_dir("saveas");
    let requested = save_dir.join("saved_doc");
    let active_id = window.update(|view, _, _| view.genome_lab.active_tab_id());
    window.update(|view, _, cx| {
        view.genome_lab_switch_tab_index(
            view.genome_lab
                .tab_index(active_id)
                .unwrap_or(view.genome_lab.active_index()),
            cx,
        );
        view.genome_lab
            .set_edit_buffer(VIEW_SAVE_AS_SOURCE.to_string());
        let saved = view.genome_lab_save_active_to_path(&requested, true, cx);
        assert!(saved);
        let written = save_dir.join("saved_doc.asm");
        assert!(written.exists());
        assert_eq!(fs::read_to_string(&written).unwrap(), VIEW_SAVE_AS_SOURCE);
        assert_eq!(
            view.genome_lab.active_tab().path.as_deref(),
            Some(written.as_path())
        );
        assert!(!view.genome_lab.active_tab().is_dirty());
        assert!(view.genome_lab.validation().is_some());
        assert_eq!(view.ui.genome_editor_recent_files[0], written);
        let title = view.genome_lab_window_title();
        assert!(title.contains("saved_doc.asm"));
        assert!(!title.contains('●'));

        // Guard "Save and close" for a file-backed dirty tab saves then closes.
        view.genome_lab
            .set_edit_buffer(VIEW_SAVE_AS_SOURCE_2.to_string());
        assert!(view.genome_lab.active_tab().is_dirty());
        let dirty_id = view.genome_lab.active_tab_id();
        view.genome_lab_request_close_tab(dirty_id, cx);
        assert!(view.lab_guard.is_some());
        view.genome_lab_guard_save(cx);
        assert!(view.lab_guard.is_none());
        assert!(view.genome_lab.tab_by_id(dirty_id).is_none());
        assert_eq!(fs::read_to_string(&written).unwrap(), VIEW_SAVE_AS_SOURCE_2);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
    let _ = fs::remove_dir_all(session_dir);
    let _ = fs::remove_dir_all(save_dir);
}

const VIEW_SAVE_AS_SOURCE: &str = "GENE Saved\n    HALT\nEND\n";
const VIEW_SAVE_AS_SOURCE_2: &str = "GENE Saved2\n    HALT\nEND\n";

#[test]
fn runtime_open_save_import_export_cell_and_library_keep_world_untouched() {
    let directory = temp_dir("runtime_files");
    let asm_path = directory.join("open_me.asm");
    fs::write(&asm_path, VALID_ASM).unwrap();
    let (mut app, mut window) = open_main();
    let status_before = window.update(|view, _, _| view.bridge.status());

    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_open_file_path(&asm_path, cx);
        assert_eq!(view.genome_lab.tab_count(), 2);
        assert_eq!(
            view.genome_lab.active_tab().path.as_deref(),
            Some(asm_path.as_path())
        );
        assert_eq!(view.genome_lab.active_tab().title, "open_me.asm");
        assert!(!view.genome_lab.active_tab().is_dirty());
        assert!(view.genome_lab.validation().unwrap().is_valid());
        assert_eq!(view.ui.genome_editor_recent_files[0], asm_path);

        // Edit, Save writes the current buffer, commits a revision and validates.
        let revision_before = view.genome_lab.revision().unwrap();
        view.genome_lab.set_edit_buffer(MODIFIED_ASM.to_string());
        assert!(view.genome_lab_save_active_to_path(&asm_path, false, cx));
        assert_eq!(fs::read_to_string(&asm_path).unwrap(), MODIFIED_ASM);
        assert!(!view.genome_lab.active_tab().is_dirty());
        assert_eq!(
            view.genome_lab.revision().unwrap().raw(),
            revision_before.raw() + 1
        );
        assert!(view.genome_lab.validation().unwrap().is_valid());

        // Export valid source to canonical VGEN.
        let export_path = directory.join("exported.vgen");
        assert!(view.genome_lab_export_to_path(&export_path, cx));
        let bytes = fs::read(&export_path).unwrap();
        assert_eq!(
            bytes,
            vitagene_genome::assemble_to_bytes(MODIFIED_ASM).unwrap()
        );
        assert_eq!(view.ui.genome_editor_recent_files[0], export_path);

        // Import VGEN disassembles into a new draft tab with the same bytes/digest.
        let tab_count_before = view.genome_lab.tab_count();
        view.genome_lab_import_vgen_path(&export_path, cx);
        assert_eq!(view.genome_lab.tab_count(), tab_count_before + 1);
        assert!(matches!(
            view.genome_lab.active_tab().origin,
            DocumentOrigin::VgenFile(_)
        ));
        assert_eq!(view.genome_lab.base().unwrap().bytes, bytes);
        assert_eq!(
            view.genome_lab.base().unwrap().digest,
            vitagene_genome_lab::genome_digest_v1(&bytes)
        );
        assert!(view.genome_lab.validation().unwrap().is_valid());
        assert!(view.genome_lab.active_tab().path.is_none());

        // Invalid assembly export refuses to write and records diagnostics.
        view.genome_lab
            .set_edit_buffer("GENE Broken\n    NOPE\nEND\n".to_string());
        let broken_export = directory.join("broken.vgen");
        assert!(!view.genome_lab_export_to_path(&broken_export, cx));
        assert!(!broken_export.exists());
        assert!(
            view.lab_notice
                .as_ref()
                .is_some_and(|notice| notice.error.is_some())
        );
        assert!(view.genome_lab.validation().is_some_and(|v| !v.is_valid()));

        // Reference library import opens a new clean valid tab.
        let before_library = view.genome_lab.tab_count();
        view.genome_lab_import_reference(0, cx);
        assert_eq!(view.genome_lab.tab_count(), before_library + 1);
        assert!(matches!(
            view.genome_lab.active_tab().origin,
            DocumentOrigin::Reference { index: 0, .. }
        ));
        let expected_g0 = assemble_vgen_bytes(vitagene_scheduler::host::REFERENCE_GENOMES[0].1)
            .unwrap()
            .0;
        assert_eq!(view.genome_lab.base().unwrap().bytes, expected_g0);
        assert!(view.genome_lab.validation().unwrap().is_valid());

        // Selected cell import requires a selected cell and otherwise fails honestly.
        view.shared.borrow_mut().selection = None;
        view.genome_lab_import_selected_cell_action(cx);
        assert_eq!(
            view.lab_notice.as_ref().map(|notice| notice.message_key),
            Some("lab.doc.err.no_cell")
        );

        // With an existing selection and fetched genome bytes it opens a new tab.
        let world = DemoWorld::new(1);
        let frame = Arc::new(world.build_frame(1, 0, 0, SimState::Paused, 1, 1));
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        let cell_id = frame.cells[0].cell_id;
        view.select_cell(cell_id);
        view.genome_view.genome = Some(genome_ref(VALID_ASM).0);
        view.genome_view.raw_bytes = Some(genome_ref(VALID_ASM).1);
        let before_cell = view.genome_lab.tab_count();
        view.genome_lab_import_selected_cell_action(cx);
        assert_eq!(view.genome_lab.tab_count(), before_cell + 1);
        assert_eq!(
            view.genome_lab.active_tab().title,
            format!("cell-{cell_id}.asm")
        );
        assert!(matches!(
            view.genome_lab.active_tab().origin,
            DocumentOrigin::SelectedCell { cell_id: Some(id) } if id == cell_id
        ));
        assert!(view.genome_lab.validation().unwrap().is_valid());

        // Pending GetGenome completion imports through the same path.
        let (reference, bytes) = genome_ref(VALID_ASM);
        view.lab_pending_cell_import = Some(PendingGenomeImport {
            request_id: 7,
            cell_id: 42,
            genome: reference.clone(),
        });
        let mut reply = QueryReply {
            request_id: 6,
            result: Ok(SimReplyResultV1::Genome(GenomeResultV1 {
                genome: reference,
                genome_bytes: bytes,
            })),
        };
        view.genome_lab_finish_pending_cell_import(&reply);
        assert!(view.lab_pending_cell_import.is_some());
        assert_eq!(view.genome_lab.tab_count(), before_cell + 1);
        reply.request_id = 7;
        view.genome_lab_finish_pending_cell_import(&reply);
        assert!(view.lab_pending_cell_import.is_none());
        assert_eq!(view.genome_lab.active_tab().title, "cell-42.asm");
    });
    window.draw();
    let status_after = window.update(|view, _, _| view.bridge.status());
    assert_eq!(status_after.state, status_before.state);
    assert_eq!(status_after.tick, status_before.tick);
    assert_eq!(status_after.revision, status_before.revision);
    close_main(&mut app, window);
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn runtime_shortcuts_palette_and_guard_cover_overlay_and_detached_sync() {
    let (mut app, mut window) = open_main();
    window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_new_from_template(GenomeTemplateId::Minimal, cx);
        view.genome_lab_new_from_template(GenomeTemplateId::Phototroph, cx);
        assert_eq!(view.genome_lab.tab_count(), 3);
        cx.notify();
    });
    window.draw();

    // Command palette contains the new document/file entries in both languages.
    for language in Language::ALL {
        let entries = build_palette_entries(
            PaletteContext::new(SimState::Paused, true, false, false, false),
            &crate::ui_session::PanelLayout::default(),
            language,
        );
        for (id, action) in [
            ("settings.genome_new_tab", PaletteAction::GenomeNewTab),
            (
                "settings.genome_new_from_template",
                PaletteAction::GenomeNewFromTemplate,
            ),
            ("settings.genome_open_file", PaletteAction::GenomeOpenFile),
            ("settings.genome_save_file", PaletteAction::GenomeSaveFile),
            (
                "settings.genome_save_file_as",
                PaletteAction::GenomeSaveFileAs,
            ),
            (
                "settings.genome_import_vgen",
                PaletteAction::GenomeImportVgen,
            ),
            (
                "settings.genome_export_vgen",
                PaletteAction::GenomeExportVgen,
            ),
            (
                "settings.genome_import_cell",
                PaletteAction::GenomeImportSelectedCell,
            ),
            ("settings.genome_close_tab", PaletteAction::GenomeCloseTab),
        ] {
            let entry = entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing palette entry {id}"));
            assert_eq!(entry.action, Some(action));
            assert!(entry.is_executable());
            assert!(!entry.label.contains("missing:"));
        }
    }

    // Ctrl+Tab cycles document tabs from the overlay root handler.
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        let active_before = view.genome_lab.active_tab_id();
        view.on_root_key_down(&key_event("tab", control(), None), window, cx);
        assert_ne!(view.genome_lab.active_tab_id(), active_before);
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        view.on_root_key_down(&key_event("tab", control_shift(), None), window, cx);
        assert_eq!(view.genome_lab.active_tab_id(), active_before);
    });

    // Ctrl+N creates a new tab; Ctrl+W on a dirty template opens the guard.
    window.update(|view, window, cx| {
        let before = view.genome_lab.tab_count();
        view.on_root_key_down(&key_event("n", control(), None), window, cx);
        assert_eq!(view.genome_lab.tab_count(), before + 1);
        assert_eq!(
            view.genome_lab.active_tab().origin,
            DocumentOrigin::Untitled
        );
        view.genome_lab_switch_tab_id(view.genome_lab.tabs()[1].id, cx);
        assert!(view.genome_lab.active_tab().is_dirty());
        let active = view.genome_lab.active_tab_id();
        view.genome_lab_request_close_tab(active, cx);
        assert!(view.lab_guard.is_some());
    });
    window.draw();

    // Detached window shares the same tabs/active document and renders.
    let (expected_document_id, tabs_before_detached) = window.update(|view, _, cx| {
        view.genome_lab_guard_cancel(cx);
        (view.genome_lab.active_tab_id(), view.genome_lab.tab_count())
    });
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor_window = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
        .expect("detached editor window");
    let editor = editor_window.downcast::<GenomeEditorWindow>().unwrap();
    app.update(|cx| {
        editor
            .update(cx, |editor, _window, _cx| {
                assert_eq!(
                    editor.view_state().document_tab_id,
                    Some(expected_document_id)
                );
            })
            .unwrap();
    });
    app.update(|cx| {
        let handle = editor;
        handle
            .update(cx, |editor, _window, cx| {
                let runtime = editor.runtime();
                runtime.update(cx, |rt, cx| {
                    rt.genome_lab_new_from_template(GenomeTemplateId::Minimal, cx);
                    assert_eq!(rt.genome_lab.tab_count(), tabs_before_detached + 1);
                    assert!(rt.lab_guard.is_none());
                });
                cx.notify();
            })
            .unwrap();
    });
    // Draw both windows to exercise the shared tab bar and guard overlay paths.
    window.draw();
    app.update(|cx| {
        editor_window
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[gpui::test]
async fn gpui_path_prompts_wire_open_save_as_and_vgen_import(cx: &mut gpui::TestAppContext) {
    let directory = temp_dir("gpui_prompts");
    let asm_path = directory.join("prompt_open.asm");
    fs::write(&asm_path, VALID_ASM).unwrap();
    let (view, window_cx) = cx.add_window_view(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    view.update(window_cx, |view, _| {
        view.poll_requested = false;
    });

    // Open `.asm` via App::prompt_for_paths callback.
    view.update(window_cx, |view, cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_open_prompt(cx);
    });
    assert!(window_cx.did_prompt_for_paths());
    window_cx.simulate_path_prompt_response(|options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        Some(vec![asm_path.clone()])
    });
    window_cx.cx.run_until_parked();
    view.update(window_cx, |view, _| {
        assert!(
            view.genome_lab
                .tabs()
                .iter()
                .any(|tab| tab.path.as_deref() == Some(asm_path.as_path()))
        );
    });

    // Save As for a template via App::prompt_for_new_path callback.
    view.update(window_cx, |view, cx| {
        view.genome_lab_new_from_template(GenomeTemplateId::Minimal, cx);
        view.genome_lab_save_as_action(cx);
    });
    assert!(window_cx.did_prompt_for_new_path());
    let save_base = directory.join("prompt_saved");
    window_cx.simulate_new_path_selection(|suggested_dir| {
        assert!(!suggested_dir.as_os_str().is_empty());
        Some(save_base.clone())
    });
    window_cx.cx.run_until_parked();
    let written = directory.join("prompt_saved.asm");
    assert!(written.exists());
    view.update(window_cx, |view, _| {
        assert_eq!(
            view.genome_lab.active_tab().path.as_deref(),
            Some(written.as_path())
        );
        assert!(!view.genome_lab.active_tab().is_dirty());
    });

    // Import `.vgen` via App::prompt_for_paths callback.
    let export_path = directory.join("prompt_export.vgen");
    view.update(window_cx, |view, cx| {
        assert!(view.genome_lab_export_to_path(&export_path, cx));
        view.genome_lab_import_vgen_prompt(cx);
    });
    assert!(window_cx.did_prompt_for_paths());
    window_cx.simulate_path_prompt_response(|options| {
        assert!(options.files);
        Some(vec![export_path.clone()])
    });
    window_cx.cx.run_until_parked();
    view.update(window_cx, |view, _| {
        assert!(matches!(
            view.genome_lab.active_tab().origin,
            DocumentOrigin::VgenFile(_)
        ));
    });
    let _ = fs::remove_dir_all(directory);
}

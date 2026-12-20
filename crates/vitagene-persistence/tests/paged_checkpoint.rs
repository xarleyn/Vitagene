//! ADR-0033. Transaction and integrity checks against a real file-backed CAS.
use std::fs;
use tempfile::TempDir;
use vitagene_persistence::{CommitRequest, FsckOptions, GcOptions, WorldRepository};
use vitagene_protocol::snapshot_v2::{
    CellInstructionCounterV2, SchedulerLongStateV2, V2_MAX_CELLS,
};
use vitagene_protocol::{BranchId, ObjectKind, PAGED_SECTION_SCHEMA, WorldSnapshotV2};

#[test]
fn interrupted_page_write_and_damaged_page_never_replace_an_older_checkpoint() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let branch = BranchId::from_u128(209);
    let initial = WorldSnapshotV2::fixture_v2();
    let head = repo
        .commit_snapshot_v2(
            &initial,
            CommitRequest::manual(branch, None, "small").with_pinned(true),
        )
        .unwrap();
    let mut snapshot = initial.clone();
    let end = V2_MAX_CELLS as u64 + 2;
    snapshot.cells.next_cell_id = end;
    let big = u128::from(u64::MAX) + 1;
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 0,
        vm_instructions_u128: big,
        cell_instructions: (1..end)
            .map(|cell_id| CellInstructionCounterV2 {
                cell_id,
                instructions: if cell_id == end - 1 { big } else { 0 },
            })
            .collect(),
    });
    let pages: Vec<_> = snapshot
        .encode_sections()
        .unwrap()
        .into_iter()
        .filter(|s| {
            s.kind == ObjectKind::SchedulerState && s.schema_version == PAGED_SECTION_SCHEMA
        })
        .map(|s| s.object_digest)
        .collect();
    assert_eq!(pages.len(), 7);
    let request = CommitRequest::manual(branch, Some(head), "large").with_pinned(true);
    // A conflicting directory at the second immutable object forces an IO
    // failure after page zero has been written. The first page must roll back.
    let blocked = repo.cas().object_path(&pages[1]);
    fs::create_dir_all(&blocked).unwrap();
    assert!(repo.commit_snapshot_v2(&snapshot, request.clone()).is_err());
    assert!(!repo.cas().object_path(&pages[0]).exists());
    assert_eq!(repo.branch_head(branch).unwrap(), Some(head));
    assert!(repo.load_checkpoint_v2(head).unwrap() == initial);
    fs::remove_dir(&blocked).unwrap();

    let id = repo.commit_snapshot_v2(&snapshot, request).unwrap();
    // An extension 13 stream must not be accepted as a plain scheduler v2.
    let mut joined = Vec::new();
    for digest in &pages {
        let payload = repo.cas().get_payload(digest).unwrap();
        let mut dec = vitagene_protocol::canonical::Decoder::new(&payload);
        assert_eq!(dec.read_u16().unwrap(), PAGED_SECTION_SCHEMA);
        let _length = dec.read_u64().unwrap();
        let _index = dec.read_u32().unwrap();
        joined.extend_from_slice(dec.read_bytes(dec.remaining()).unwrap());
    }
    assert!(vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&joined).is_err());
    drop(joined);
    repo.gc(
        &GcOptions {
            grace_period_secs: 0,
            ..GcOptions::default()
        },
        false,
    )
    .unwrap();
    assert!(repo.load_checkpoint_v2(id).unwrap() == snapshot);
    assert!(repo.verify(true).unwrap().is_ok());
    let report = repo.fsck(&FsckOptions::inspect()).unwrap();
    assert!(report.is_ok(), "{:?}", report.remaining_issues);
    let original = fs::read(&blocked).unwrap();
    fs::remove_file(&blocked).unwrap();
    assert!(repo.load_checkpoint_v2(id).is_err());
    assert!(!repo.verify_checkpoint(id).unwrap().healthy);
    assert!(
        repo.export_vgs_v2(&[id], dir.path().join("broken.vgs"))
            .is_err()
    );
    assert!(repo.load_checkpoint_v2(head).unwrap() == initial);
    fs::write(&blocked, &original[..original.len() - 1]).unwrap();
    assert!(repo.load_checkpoint_v2(id).is_err());
    assert!(!repo.verify_checkpoint(id).unwrap().healthy);
    assert!(!repo.fsck(&FsckOptions::inspect()).unwrap().is_ok());
    assert!(repo.load_checkpoint_v2(head).unwrap() == initial);
    fs::write(&blocked, &original).unwrap();
    assert!(repo.load_checkpoint_v2(id).unwrap() == snapshot);
    assert_eq!(repo.branch_head(branch).unwrap(), Some(id));
}

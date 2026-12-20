//! VIT-217. A real portable world across live feeding, darkness, gas
//! exhaustion, mineralization and one complete cycle after the last fork.
use std::process::Command;
use tempfile::TempDir;
use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
use vitagene_protocol::snapshot_v2::MAX_PAGE_RAW_BYTES;
use vitagene_protocol::{BranchId, CheckpointId, ObjectKind, PAGED_SECTION_SCHEMA};
use vitagene_scheduler::{GasFailure, GasMonitor, Simulation};

#[test]
fn lagoon_resumes_across_dusk_and_all_food_paths() {
    let dir = TempDir::new().unwrap();
    let source = dir.path().join("source");
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .args([
            "--scenario",
            "scenarios/breathing_lagoon.json",
            "--ticks",
            "0",
            "--no-timing",
            "--gas-region",
            "0,0",
            "--checkpoint-out",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let repo = WorldRepository::open(&source).unwrap();
    let original = repo.list_branches().unwrap().remove(0);
    let genesis = original.head_checkpoint.unwrap();
    let world = original.world_id;
    let mut reference =
        Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(genesis).unwrap()).unwrap();
    let cycle = reference.config().light_cycle.unwrap();
    let initial = reference.gas_inventory().unwrap().closed_sums();
    let mut ids: Vec<CheckpointId> = vec![genesis];
    let mut phases = [false; 4];
    for tick in 1..=cycle.period_ticks {
        reference.step().unwrap();
        let activity = reference.gas_activity();
        let events = [
            activity.bites.iter().any(|b| b.fuel_raw > 0),
            activity
                .flows
                .iter()
                .any(|f| f.cell_id.is_none() && f.amount_raw > 0),
            activity
                .flows
                .iter()
                .any(|f| f.failure == Some(GasFailure::Oxygen)),
            tick == cycle.on_ticks,
        ];
        if events.iter().zip(phases).any(|(&hit, seen)| hit && !seen) {
            for (hit, seen) in events.into_iter().zip(&mut phases) {
                *seen |= hit;
            }
            let snapshot = reference.to_snapshot_v2_complete(world).unwrap();
            let request =
                CommitRequest::manual(original.id, ids.last().copied(), "dusk").with_pinned(true);
            ids.push(repo.commit_snapshot_v2(&snapshot, request).unwrap());
        }
    }
    assert_eq!(phases, [true; 4]);
    let path = dir.path().join("lagoon.vgs");
    repo.export_vgs_v2(&ids, &path).unwrap();
    let dest = WorldRepository::open(dir.path().join("destination")).unwrap();
    dest.import_vgs(&path, &VgsImportOptions::default())
        .unwrap();
    let mut forks = Vec::new();
    for (i, &id) in ids.iter().enumerate().skip(1) {
        let snapshot = dest.load_checkpoint_v2(id).unwrap();
        assert!(snapshot == repo.load_checkpoint_v2(id).unwrap());
        let branch = BranchId::from_u128(10_000 + i as u128);
        dest.create_branch(branch, &format!("copy-{i}"), Some(id))
            .unwrap();
        let mut sim = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert!(sim.to_snapshot_v2_complete(world).unwrap() == snapshot);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial);
        assert!(sim.gas_activity().flows.is_empty());
        let observer = GasMonitor::new(&sim).unwrap();
        assert_eq!(observer.report(&sim).start_tick, sim.tick().get());
        sim.run_ticks(cycle.period_ticks - sim.tick().get())
            .unwrap();
        assert!(
            sim.to_snapshot_v2_complete(world).unwrap()
                == reference.to_snapshot_v2_complete(world).unwrap()
        );
        forks.push((branch, id, sim));
    }
    for _ in 0..cycle.period_ticks {
        reference.step().unwrap();
        for (_, _, sim) in &mut forks {
            sim.step().unwrap();
            assert_eq!(sim.gas_activity(), reference.gas_activity());
            assert_eq!(sim.gas_inventory(), reference.gas_inventory());
            assert!(sim.audit().balanced);
        }
    }
    assert_eq!(reference.gas_inventory().unwrap().closed_sums(), initial);
    let end = reference.to_snapshot_v2_complete(world).unwrap();
    for (branch, id, sim) in forks {
        let after = sim.to_snapshot_v2_complete(world).unwrap();
        assert_eq!(after.replay, end.replay);
        assert_eq!(
            after.state_root_v2().unwrap().root(),
            end.state_root_v2().unwrap().root()
        );
        assert!(after == end);
        let request = CommitRequest::manual(branch, Some(id), "continued");
        let committed = dest.commit_snapshot_v2(&after, request).unwrap();
        assert_eq!(dest.branch_head(branch).unwrap(), Some(committed));
    }
    assert!(dest.verify(true).unwrap().is_ok());
}

#[test]
#[ignore = "large: real gas fields in a million-site checkpoint and portable world"]
fn gas_fields_cross_the_legacy_object_limit_without_increasing_the_page_size() {
    let dir = TempDir::new().unwrap();
    let source = dir.path().join("source");
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .args([
            "--scenario",
            "scenarios/breathing_lagoon.json",
            "--width",
            "1024",
            "--height",
            "1024",
            "--ticks",
            "6",
            "--no-timing",
            "--checkpoint-out",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let repo = WorldRepository::open(&source).unwrap();
    let original = repo.list_branches().unwrap().remove(0);
    let checkpoint = original.head_checkpoint.unwrap();
    let manifest = repo.load_manifest(checkpoint).unwrap();
    let pages: Vec<_> = manifest
        .sections
        .iter()
        .filter(|s| s.kind == ObjectKind::FieldTile.as_u16())
        .map(|s| {
            assert!(s.required && s.schema_version == PAGED_SECTION_SCHEMA);
            repo.cas().get_payload(&s.object_digest).unwrap().len() as u64
        })
        .collect();
    assert_eq!(pages.len(), 21);
    assert_eq!(pages.iter().max(), Some(&MAX_PAGE_RAW_BYTES));
    let before = repo.load_checkpoint_v2(checkpoint).unwrap();
    let raw = before.fields.encode_payload().unwrap().len();
    assert!(raw as u64 > vitagene_protocol::DEFAULT_MAX_RAW_OBJECT_BYTES);
    let path = dir.path().join("million.vgs");
    repo.export_vgs_v2(&[checkpoint], &path).unwrap();
    let dest = WorldRepository::open(dir.path().join("destination")).unwrap();
    dest.import_vgs(&path, &VgsImportOptions::default())
        .unwrap();
    let after = dest.load_checkpoint_v2(checkpoint).unwrap();
    assert!(after == before);
    println!(
        "field_raw={raw} pages={} max_page_raw={} vgs_bytes={}",
        pages.len(),
        pages.iter().max().unwrap(),
        path.metadata().unwrap().len()
    );
    let mut reference = Simulation::from_snapshot_v2(&before).unwrap();
    let mut imported = Simulation::from_snapshot_v2(&after).unwrap();
    reference.run_ticks(6).unwrap();
    imported.run_ticks(6).unwrap();
    assert_eq!(reference.state_hash(), imported.state_hash());
    assert_eq!(reference.gas_inventory(), imported.gas_inventory());
    assert!(dest.verify(true).unwrap().is_ok());
}

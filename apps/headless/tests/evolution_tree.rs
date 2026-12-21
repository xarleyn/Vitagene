//! CLI integration tests for paired continuations of a verified checkpoint.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use vitagene_core::Tick;
use vitagene_persistence::WorldRepository;
use vitagene_protocol::sim_v2::{
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
    InterventionKindV1, SelectionOriginV1,
};
use vitagene_protocol::{BranchId, CheckpointId};
use vitagene_replay::{
    ExternalInputKind, InputRecord, Phase, export_replay_jsonl, import_replay_jsonl,
};
use vitagene_scheduler::Simulation;

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .current_dir(dir)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .args(args)
        .output()
        .unwrap()
}

fn success(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = cli(dir, args);
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn grid(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&success(dir, args)).unwrap()
}

fn source(dir: &Path, seed: &str) -> (BranchId, CheckpointId) {
    success(
        dir,
        &[
            "--seed",
            seed,
            "--ticks",
            "3",
            "--width",
            "32",
            "--height",
            "32",
            "--cells",
            "4",
            "--checkpoint-out",
            seed,
            "--replay-out",
            "source.jsonl",
        ],
    );
    let repo = WorldRepository::open(dir.join(seed)).unwrap();
    let original = repo.list_branches().unwrap().remove(0);
    let parent = original.head_checkpoint.unwrap();
    repo.export_vgs_v2(&[parent], dir.join(format!("{seed}.vgs")))
        .unwrap();
    (original.id, parent)
}

fn fork<'a>(parent: &'a str, name: &'a str, ticks: &'a str) -> Vec<&'a str> {
    vec![
        "grid",
        "fork",
        "--repo",
        "tree",
        "--checkpoint",
        parent,
        "--branch",
        name,
        "--ticks",
        ticks,
    ]
}

fn compare<'a>(left: &'a Value, right: &'a Value) -> [&'a str; 8] {
    [
        "grid",
        "compare",
        "--repo",
        "tree",
        "--left",
        left["branch_id"].as_str().unwrap(),
        "--right",
        right["branch_id"].as_str().unwrap(),
    ]
}

#[test]
fn vgs_and_local_forks_are_reproducible_and_keep_the_original_head() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (branch, parent) = source(dir, "41");
    let original = fs::read(dir.join("41.vgs")).unwrap();
    let args = fork("41.vgs", "контроль", "2");
    let control = grid(dir, &args);
    assert_eq!(control["parent_checkpoint_id"], parent.to_hex());
    assert_eq!(control["parent_tick"], 3);
    assert_eq!(control["tick"], 5);
    assert_eq!(control["seed"], 41);
    assert_eq!(control["independent"], false);
    assert_eq!(control["applied_inputs"], 0);
    assert_eq!(control, grid(dir, &args));
    let mut another_repo = args.clone();
    another_repo[3] = "repeat";
    assert_eq!(control, grid(dir, &another_repo));
    let twin = grid(dir, &fork(&parent.to_hex(), "repeat", "2"));
    let later = grid(dir, &fork("41.vgs", "later", "4"));
    assert_ne!(control["branch_id"], twin["branch_id"]);
    assert_ne!(control["checkpoint_id"], twin["checkpoint_id"]);
    assert_eq!(control["state_hash"], twin["state_hash"]);
    let same = grid(dir, &compare(&control, &twin));
    assert_eq!(same["snapshots_equal"], true);
    assert_eq!(same["state_hash_equal"], true);
    assert_eq!(same["changed_collections"], serde_json::json!([]));
    let pair = grid(dir, &compare(&control, &later));
    assert_eq!(pair["independent"], false);
    assert_eq!(pair["same_tick"], false);
    assert_eq!(pair["common_ancestor_checkpoint_id"], parent.to_hex());
    assert_eq!(pair["common_ancestor_tick"], 3);
    assert_eq!(pair["left"]["tick"], 5);
    assert_eq!(pair["right"]["tick"], 7);
    assert_eq!(pair["state_hash_equal"], false);
    assert!(!cli(dir, &fork("41.vgs", "контроль", "4")).status.success());
    assert_eq!(pair, grid(dir, &compare(&control, &later)));
    let repo = WorldRepository::open(dir.join("tree")).unwrap();
    assert_eq!(repo.branch_head(branch).unwrap(), Some(parent));
    assert_eq!(repo.list_branches().unwrap().len(), 4);
    let mut continued =
        Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(parent).unwrap()).unwrap();
    continued.run_ticks(4).unwrap();
    assert_eq!(later["state_hash"], continued.state_hash_hex());
    assert_eq!(fs::read(dir.join("41.vgs")).unwrap(), original);
}

fn light_journal(dir: &Path, tick: u64) {
    let mut log =
        import_replay_jsonl(&fs::read_to_string(dir.join("source.jsonl")).unwrap()).unwrap();
    let delta = ExternalConservationDeltaV1::default();
    let edit = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::SetLightChunk {
            field_id: 1,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            target_q16_16: 0,
        }],
        declared_external_delta: delta,
        audit_label: "paired-illumination".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let mut payload = b"VGV2INT1".to_vec();
    payload.extend_from_slice(&delta.matter_raw.to_le_bytes());
    payload.extend_from_slice(&delta.energy_raw.to_le_bytes());
    payload.extend_from_slice(&edit.encode().unwrap());
    log.append(InputRecord::new(
        log.next_seq(),
        Tick::new(tick),
        Phase::COMMIT_BARRIER,
        ExternalInputKind::EnvironmentEdit,
        payload,
    ))
    .unwrap();
    fs::write(dir.join("light.jsonl"), export_replay_jsonl(&log).unwrap()).unwrap();
}

#[test]
fn intervention_at_the_same_horizon_is_replayed_and_reported() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (_, parent) = source(dir, "42");
    let control = grid(dir, &fork("42.vgs", "control", "2"));
    let mut args = fork("42.vgs", "dark", "2");
    args.extend(["--journal", "light.jsonl"]);
    light_journal(dir, 6);
    assert!(!cli(dir, &args).status.success());
    light_journal(dir, 3);
    let dark = grid(dir, &args);
    assert_eq!(dark["applied_inputs"], 1);
    assert_eq!(dark, grid(dir, &args));
    let pair = grid(dir, &compare(&control, &dark));
    assert_eq!(pair["common_ancestor_checkpoint_id"], parent.to_hex());
    assert_eq!(pair["independent"], false);
    assert_eq!(pair["same_tick"], true);
    assert_eq!(pair["state_hash_equal"], false);
    assert_eq!(pair["right"]["state_hash"], dark["state_hash"]);
    let changed = pair["changed_collections"].as_array().unwrap();
    assert!(changed.iter().any(|entry| entry["collection"] == "replay"));
    assert!(changed.iter().any(|entry| entry["collection"] == "fields"));
    let repo = WorldRepository::open(dir.join("tree")).unwrap();
    let id = CheckpointId::from_hex(dark["checkpoint_id"].as_str().unwrap()).unwrap();
    let sim = Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(id).unwrap()).unwrap();
    assert!(sim.audit().balanced);
    assert_eq!(
        sim.replay_log().records().last().unwrap().kind,
        ExternalInputKind::EnvironmentEdit
    );
}

#[test]
fn matching_world_ids_do_not_establish_a_common_ancestor() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    source(dir, "43");
    source(dir, "44");
    let first = grid(dir, &fork("43.vgs", "first", "1"));
    let second = grid(dir, &fork("44.vgs", "second", "1"));
    assert_eq!(first["world_id"], second["world_id"]);
    let output = cli(dir, &compare(&first, &second));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Unavailable"));
    assert!(!cli(dir, &compare(&first, &first)).status.success());
    assert!(
        !cli(dir, &fork("43.vgs", "overflow", &u64::MAX.to_string()))
            .status
            .success()
    );
    let repo = WorldRepository::open(dir.join("tree")).unwrap();
    assert_eq!(repo.list_branches().unwrap().len(), 3);
}

#[test]
fn nested_forks_match_a_longer_grid_trial_without_changing_the_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let trial = |ticks, out| {
        success(
            dir,
            &[
                "grid",
                "run",
                "--scenario",
                "genesis_phototroph",
                "--seeds",
                "41",
                "--ticks",
                ticks,
                "--out",
                out,
            ],
        );
        let bundle: Value =
            serde_json::from_slice(&fs::read(dir.join(out).join("bundle.json")).unwrap()).unwrap();
        bundle["runs"][0].clone()
    };
    let short = trial("3", "short");
    let long = trial("8", "long");
    let archive = format!("short/{}", short["checkpoint"]["path"].as_str().unwrap());
    let first = grid(dir, &fork(&archive, "first", "2"));
    let nested = grid(
        dir,
        &fork(first["checkpoint_id"].as_str().unwrap(), "nested", "3"),
    );
    let later = grid(dir, &fork(&archive, "later", "5"));
    let pair = grid(dir, &compare(&nested, &later));
    assert_eq!(
        pair["common_ancestor_checkpoint_id"],
        short["checkpoint"]["id"]
    );
    assert_eq!(pair["state_hash_equal"], true);
    assert_eq!(nested["state_hash"], long["state_hash"]);
    assert_eq!(
        blake3::hash(&fs::read(dir.join(&archive)).unwrap())
            .to_hex()
            .as_str(),
        short["checkpoint"]["blake3"].as_str().unwrap()
    );
}

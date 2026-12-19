use super::*;

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn parses_run_flags() {
    let command = parse_args(args(&[
        "run",
        "--benchmark-id",
        "P10K",
        "--seed",
        "7",
        "--ticks",
        "12",
        "--warmup-ticks",
        "3",
        "--repeat-index",
        "2",
        "--notes",
        "quiet",
        "--out",
        "r.json",
        "--deterministic-out",
        "d.json",
        "--run-id",
        "fixed",
    ]))
    .unwrap();
    let Command::Run(run) = command else {
        panic!("expected run command");
    };
    assert_eq!(run.benchmark_id, "P10K");
    assert_eq!(run.seed, Some(7));
    assert_eq!(run.ticks, Some(12));
    assert_eq!(run.warmup_ticks, Some(3));
    assert_eq!(run.repeat_index, 2);
    assert_eq!(run.workers, 1);
    assert_eq!(run.notes, "quiet");
    assert_eq!(run.out, Some(PathBuf::from("r.json")));
    assert_eq!(run.deterministic_out, Some(PathBuf::from("d.json")));
    assert_eq!(run.run_id.as_deref(), Some("fixed"));
}

#[test]
fn parses_suite_flags_and_rejects_bad_input() {
    let command = parse_args(args(&[
        "suite",
        "--out-dir",
        "out",
        "--benchmarks",
        "P1K,E10K",
        "--seeds",
        "42,7",
        "--repeats",
        "3",
        "--ticks",
        "10",
    ]))
    .unwrap();
    let Command::Suite(suite) = command else {
        panic!("expected suite command");
    };
    assert_eq!(suite.out_dir, PathBuf::from("out"));
    assert_eq!(suite.benchmarks, vec!["P1K", "E10K"]);
    assert_eq!(suite.seeds, vec![42, 7]);
    assert_eq!(suite.repeats, 3);
    assert_eq!(suite.ticks, Some(10));

    assert!(parse_args(args(&["run"])).is_err());
    assert!(parse_args(args(&["run", "--benchmark-id", "NOPE"])).is_err());
    assert!(parse_args(args(&["run", "--benchmark-id", "P1K", "--workers", "4"])).is_ok());
    assert!(parse_args(args(&["run", "--benchmark-id", "P1K", "--workers", "3"])).is_err());
    assert!(parse_args(args(&["suite"])).is_err());
    assert!(
        parse_args(args(&[
            "suite",
            "--out-dir",
            "x",
            "--benchmarks",
            "P1K,NOPE"
        ]))
        .is_err()
    );
    assert!(parse_args(args(&["suite", "--out-dir", "x", "--repeats", "0"])).is_err());
    assert!(parse_args(args(&["bogus"])).is_err());
    assert_eq!(parse_args(args(&["list"])).unwrap(), Command::List);
    assert_eq!(parse_args(Vec::new()).unwrap(), Command::Help);
}

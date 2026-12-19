//! Verification of artifact reports, experiment bundles and hash-check
//! comparison.

use std::path::PathBuf;

use vitagene_replay::{HashCheckFile, compare_hash_check_files};

use crate::artifacts::{ARTIFACTS_SCHEMA, VerifyReport, verify_artifacts};
use crate::bundle::{EXPERIMENT_BUNDLE_SCHEMA, verify_experiment_bundle};
use crate::cli::{CliArgs, CompareHashFormat};
use crate::export::parent_or_dot;

fn write_verify_report(
    args: &CliArgs,
    target_path: &str,
    report: &VerifyReport,
) -> Result<PathBuf, String> {
    let report_path = args
        .verify_report
        .clone()
        .unwrap_or_else(|| format!("{target_path}.verify.json"));
    let json = report.to_json_pretty()?;
    std::fs::write(&report_path, json.as_bytes())
        .map_err(|error| format!("failed to write verify report `{report_path}`: {error}"))?;
    print!("{json}");
    Ok(PathBuf::from(report_path))
}

pub(crate) fn run_verify(args: &CliArgs) -> Result<(), String> {
    let (is_bundle, target_path) = match (&args.verify_artifacts, &args.verify_bundle) {
        (Some(path), None) => (false, path.as_str()),
        (None, Some(path)) => (true, path.as_str()),
        _ => {
            return Err(
                "exactly one of --verify-artifacts or --verify-bundle is required".to_owned(),
            );
        }
    };
    let base_dir = parent_or_dot(target_path);
    let report = match std::fs::read_to_string(target_path) {
        Ok(text) => {
            if is_bundle {
                verify_experiment_bundle(&text, target_path, &base_dir)
            } else {
                verify_artifacts(&text, target_path, &base_dir)
            }
        }
        Err(error) => {
            let schema = if is_bundle {
                EXPERIMENT_BUNDLE_SCHEMA
            } else {
                ARTIFACTS_SCHEMA
            };
            let mut report = VerifyReport::new(schema, target_path);
            report.push(
                "target:read",
                "file_missing",
                Err(format!("failed to read `{target_path}`: {error}")),
            );
            report
        }
    };
    let report_path = write_verify_report(args, target_path, &report)?;
    if report.is_ok() {
        Ok(())
    } else {
        Err(format!(
            "verification failed (report `{}`): {:?}",
            report_path.display(),
            report.failures
        ))
    }
}

pub(crate) fn run_compare_hash_files(args: &CliArgs) -> Result<(), String> {
    let (expected_path, actual_path) = args
        .compare_hash_files
        .as_ref()
        .ok_or_else(|| "internal error: missing compare paths".to_owned())?;
    let expected_text = std::fs::read_to_string(expected_path)
        .map_err(|error| format!("failed to read hash check file `{expected_path}`: {error}"))?;
    let actual_text = std::fs::read_to_string(actual_path)
        .map_err(|error| format!("failed to read hash check file `{actual_path}`: {error}"))?;
    let expected = HashCheckFile::from_json(&expected_text)
        .map_err(|error| format!("failed to parse hash check file `{expected_path}`: {error}"))?;
    let actual = HashCheckFile::from_json(&actual_text)
        .map_err(|error| format!("failed to parse hash check file `{actual_path}`: {error}"))?;
    let report = compare_hash_check_files(&expected, &actual)
        .map_err(|error| format!("failed to compare hash check files: {error}"))?;
    match args.compare_hash_format.unwrap_or(CompareHashFormat::Json) {
        CompareHashFormat::Json => {
            let json = report
                .to_json_pretty()
                .map_err(|error| format!("failed to serialize comparison report: {error}"))?;
            print!("{json}");
        }
        CompareHashFormat::Text => print!("{}", report.to_text()),
    }
    Ok(())
}

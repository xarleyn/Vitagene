
use super::*;

#[test]
fn kind_names_codes_and_tags_are_stable() {
    assert_eq!(ExternalInputKind::Command.as_str(), "command");
    assert_eq!(ExternalInputKind::Command.name(), "command");
    assert_eq!(
        ExternalInputKind::EnvironmentEdit.to_string(),
        "environment_edit"
    );
    assert_eq!(ExternalInputKind::ScenarioChange.code(), 2);
    assert_eq!(ExternalInputKind::GenomeInject.code(), 3);
    assert_eq!(ExternalInputKind::Other(9).code(), 4);
    assert_eq!(ExternalInputKind::Other(9).other_tag(), Some(9));
    assert_eq!(ExternalInputKind::Other(9).to_string(), "other(9)");
    assert_eq!(ExternalInputKind::Command.other_tag(), None);
    assert!(ExternalInputKind::Command < ExternalInputKind::Other(0));
}

#[test]
fn phase_and_record_helpers() {
    assert_eq!(Phase::default(), Phase::INTAKE);
    assert_eq!(Phase::COMMIT_BARRIER.code(), 3);
    assert_eq!(Phase::from(7).code(), 7);
    assert_eq!(Phase::new(2).to_string(), "phase(2)");
    let record = InputRecord::new(
        4,
        Tick(11),
        Phase::PRE_TICK,
        ExternalInputKind::Command,
        vec![1, 2, 3],
    );
    assert_eq!(record.seq, 4);
    assert_eq!(record.tick, Tick(11));
    assert_eq!(record.raw_size(), RECORD_HEADER_BYTES + 3);
}

use super::*;
#[test]
fn chronicle_strings_distinguish_copy_from_division_and_sanitize_input() {
    let edit = ProgramChange::Moved {
        command: "REPLICATE".into(),
        from: "GENE Spread".into(),
        to: "GENE Reserve\nWHEN LIGHT < 0.1".into(),
    };
    for lang in Language::ALL {
        let lines = program_lines(lang, &edit).join(" ");
        assert!(lines.contains("DIVIDE"));
        assert!(lines.contains("REPLICATE"));
        assert!(lines.contains("LIGHT < 0.1"));
        assert!(!lines.contains('\n') && !lines.contains("⟦"));
        assert_eq!(
            TimelineTab::from_id("chronicle"),
            Some(TimelineTab::Chronicle)
        );
    }
}

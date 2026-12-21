use super::*;

#[test]
fn kind_ids_are_permanent() {
    for (idx, kind) in ObjectKind::ALL.iter().enumerate() {
        assert_eq!(kind.as_u16(), (idx as u16) + 1);
        assert_eq!(ObjectKind::from_u16(kind.as_u16()).unwrap(), *kind);
    }
    assert_eq!(
        ObjectKind::from_u16(0).unwrap_err(),
        ProtocolError::UnknownObjectKind(0)
    );
    assert_eq!(
        ObjectKind::from_u16(15).unwrap_err(),
        ProtocolError::UnknownObjectKind(15)
    );
    assert_eq!(ObjectKind::Manifest.name(), "Manifest");
    assert_eq!(ObjectKind::EvolutionState.as_u16(), 14);
}

#[test]
fn registry_checks_versions() {
    let reg = VersionRegistry::V1;
    reg.check(ObjectKind::Manifest, 1).unwrap();
    assert_eq!(
        reg.check(ObjectKind::CellPage, 0).unwrap_err(),
        ProtocolError::InvalidSchemaVersionZero {
            kind: ObjectKind::CellPage
        }
    );
    assert_eq!(
        reg.check(ObjectKind::CellPage, 2).unwrap_err(),
        ProtocolError::UnsupportedSchemaVersion {
            kind: ObjectKind::CellPage,
            version: 2
        }
    );
}

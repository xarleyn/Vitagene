use super::*;

#[test]
fn top_level_framing_rejects_unknown_kind_and_schema_version() {
    let req = SimRequestV1::command(
        1,
        2,
        WorldId::from_bytes([1u8; 16]),
        BranchId::from_bytes([2u8; 16]),
        3,
        4,
        SimCommandV1::Play,
    );
    let msg = SimMessageV1::from(req);
    let bytes = msg.encode().unwrap();
    assert_eq!(&bytes[0..2], &1u16.to_le_bytes());
    assert_eq!(&bytes[2..4], &1u16.to_le_bytes());
    assert_eq!(SimMessageV1::decode(&bytes).unwrap(), msg);

    let mut bad_kind = bytes.clone();
    bad_kind[0..2].copy_from_slice(&9u16.to_le_bytes());
    assert_eq!(
        SimMessageV1::decode(&bad_kind).unwrap_err(),
        ProtocolError::UnknownMessageKind(9)
    );

    let mut bad_schema = bytes.clone();
    bad_schema[2..4].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimMessageV1::decode(&bad_schema).unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim.message",
            version: 2
        }
    );

    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(
        SimMessageV1::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
}

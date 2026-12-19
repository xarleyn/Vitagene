use super::*;

#[test]
fn v2_registries_are_stable_and_separate() {
    assert_eq!(SimV2MessageKindV1::Request.as_u16(), 0x0201);
    assert_eq!(SimV2MessageKindV1::Reply.as_u16(), 0x0202);
    assert_eq!(SimV2RequestType::ProposeIntervention.as_u16(), 0x3001);
    assert_eq!(SimV2RequestType::ApproveProposal.as_u16(), 0x3002);
    assert_eq!(SimV2RequestType::ExecuteIntervention.as_u16(), 0x3003);
    assert!(SimV2RequestType::from_u16(0x3000).is_err());
    assert!(SimV2RequestType::from_u16(0x3004).is_err());
    assert!(SimV2RequestType::from_u16(0x0001).is_err());
    for kind in SimV2MessageKindV1::ALL {
        assert!(crate::sim::SimMessageKindV1::from_u16(kind.as_u16()).is_err());
        assert!(crate::sim::CommandId::from_u16(kind.as_u16()).is_err());
        assert!(crate::sim::QueryId::from_u16(kind.as_u16()).is_err());
    }
    for origin in SelectionOriginV1::ALL {
        assert_eq!(
            SelectionOriginV1::from_u16(origin.as_u16()).unwrap(),
            *origin
        );
    }
    for kind in ProvenanceKindV1::ALL {
        assert_eq!(ProvenanceKindV1::from_u16(kind.as_u16()).unwrap(), *kind);
    }
    for code in SimV2ExtensionCode::ALL {
        assert_eq!(SimV2ExtensionCode::from_u16(code.as_u16()).unwrap(), *code);
    }
    assert_eq!(
        SimV2ExtensionCode::TargetBusyWithPendingLifecycle.as_u16(),
        1
    );
    assert_eq!(SimV2ExtensionCode::ProposalExpired.as_u16(), 10);
}

#[test]
fn bounded_ids_validate_limits_and_control_chars() {
    assert!(ActorId::new("").is_err());
    assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES)).is_ok());
    assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES + 1)).is_err());
    assert!(ActorId::new("bad\nactor").is_err());
    assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES)).is_ok());
    assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES + 1)).is_err());
    assert!(ProposalId::from_hex("00112233445566778899aabbccddeeff").is_ok());
    assert!(ProposalId::from_hex("00").is_err());
}

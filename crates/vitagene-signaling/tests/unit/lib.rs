use super::*;

#[test]
fn default_is_legacy_and_valid() {
    let config = SignalingConfig::default();
    assert!(config.is_legacy());
    assert_eq!(config.validate(), Ok(()));
    assert_eq!(config.channel_count(), 1);
    for channel in 0..16u8 {
        assert_eq!(config.emit_target(channel), Some(0));
        assert_eq!(config.receive_target(channel), Some(0));
    }
    assert_eq!(config.emit_target(16), None);
    assert_eq!(config.receive_target(16), None);
    let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::from_ratio(1, 4));
    assert_eq!(config.effective_channel_rate(0, legacy), Some(legacy));
    assert_eq!(config.effective_channel_rate(1, legacy), None);
}

#[test]
fn multichannel_routes_are_independent_config_data() {
    let config = SignalingConfig::default()
        .with_channel_count(3)
        .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 8)))
        .with_emit_route(0, 0)
        .with_emit_route(1, 2)
        .without_emit_route(2)
        .with_receive_slot(0, 2)
        .with_receive_slot(1, 1)
        .without_receive_slot(2);
    assert!(!config.is_legacy());
    assert_eq!(config.validate(), Ok(()));
    assert_eq!(config.emit_target(0), Some(0));
    assert_eq!(config.emit_target(1), Some(2));
    assert_eq!(config.emit_target(2), None);
    assert_eq!(config.receive_target(0), Some(2));
    assert_eq!(config.receive_target(1), Some(1));
    assert_eq!(config.receive_target(2), None);
    let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::from_ratio(1, 4));
    assert_eq!(config.effective_channel_rate(0, legacy), Some(legacy));
    assert_eq!(
        config.effective_channel_rate(1, legacy),
        Some(SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 8)))
    );
    assert_eq!(
        config.effective_channel_rate(2, legacy),
        Some(SignalChannelRate::ZERO)
    );
}

#[test]
fn invalid_configs_are_rejected_with_typed_errors() {
    assert_eq!(
        SignalingConfig::new(0).validate(),
        Err(SignalingError::InvalidChannelCount(0))
    );
    assert_eq!(
        SignalingConfig::new(17).validate(),
        Err(SignalingError::InvalidChannelCount(17))
    );
    let bad_rate = SignalingConfig::new(2)
        .with_channel_rate(1, SignalChannelRate::new(Fx::from_int(2), Fx::ZERO));
    assert!(matches!(
        bad_rate.validate(),
        Err(SignalingError::InvalidSignalRate {
            channel: 1,
            kind: "diffusion",
            ..
        })
    ));
    let bad_decay =
        SignalingConfig::new(2).with_channel_rate(1, SignalChannelRate::new(Fx::ZERO, Fx::NEG_ONE));
    assert!(matches!(
        bad_decay.validate(),
        Err(SignalingError::InvalidSignalRate {
            channel: 1,
            kind: "decay",
            ..
        })
    ));
    let stale =
        SignalingConfig::new(2).with_channel_rate(2, SignalChannelRate::new(Fx::ZERO, Fx::ZERO));
    assert_eq!(
        stale.validate(),
        Err(SignalingError::InvalidChannelCount(2))
    );
    let bad_route = SignalingConfig::new(2).with_emit_route(0, 2);
    assert_eq!(
        bad_route.validate(),
        Err(SignalingError::InvalidEmitRoute {
            channel: 0,
            target: 2,
            channel_count: 2
        })
    );
    let bad_slot = SignalingConfig::new(2).with_receive_slot(3, 2);
    assert_eq!(
        bad_slot.validate(),
        Err(SignalingError::InvalidReceiveSlot {
            slot: 3,
            target: 2,
            channel_count: 2
        })
    );
}

#[test]
fn cfl_validation_covers_extra_signal_channels() {
    let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::ZERO);
    // Species 0 inherits legacy 0.25, species 1 has 0.5, advection 0.25,
    // flow 0.5: species 0 -> 0.25 + 0.5 = 0.75; species 1 -> 1.0 exact.
    let config =
        SignalingConfig::new(2).with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::ZERO));
    assert_eq!(
        config.validate_with_flow(Fx::from_ratio(1, 4), Fx::HALF, legacy),
        Ok(())
    );
    // Advection alone just over the bound rejects species 0 first.
    let over_flow = Fx::from_raw(Fx::from_ratio(1, 2).raw() + 1);
    let over = SignalingConfig::new(2)
        .with_channel_rate(1, SignalChannelRate::new(Fx::from_ratio(1, 2), Fx::ZERO));
    assert!(matches!(
        over.validate_with_flow(Fx::from_ratio(1, 2), over_flow, legacy),
        Err(SignalingError::CflViolation { channel: 0, .. })
    ));
    // With species 0 forced to zero, species 1 (0.5 + 4*0.25*0.5 just
    // over 1.0) is the violating channel.
    let config_over = over.with_channel_rate(0, SignalChannelRate::new(Fx::ZERO, Fx::ZERO));
    let half_over_flow = Fx::from_raw(Fx::from_ratio(1, 2).raw() + 1);
    assert!(matches!(
        config_over.validate_with_flow(Fx::from_ratio(1, 4), half_over_flow, legacy),
        Err(SignalingError::CflViolation { channel: 1, .. })
    ));
    let exact_flow = Fx::from_ratio(1, 2);
    assert_eq!(
        config_over.validate_with_flow(Fx::from_ratio(1, 4), exact_flow, legacy),
        Ok(())
    );
    assert_eq!(
        SignalingConfig::new(2).validate_with_flow(Fx::ZERO, Fx::NEG_ONE, legacy),
        Err(SignalingError::InvalidFlowMagnitude(Fx::NEG_ONE))
    );
}

#[test]
fn from_parts_roundtrips_and_validates() {
    let config = SignalingConfig::new(2)
        .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 4)))
        .with_emit_route(1, 1)
        .without_receive_slot(15);
    let rebuilt = SignalingConfig::from_parts(
        config.channel_count(),
        config.rate_overrides(),
        config.emit_routes(),
        config.receive_slots(),
    )
    .unwrap();
    assert_eq!(rebuilt, config);
}

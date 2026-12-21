use super::*;
use vitagene_core::{BondId, Fx};

fn enabled_config() -> TransmissionConfig {
    TransmissionConfig::default().with_enabled(true)
}

#[test]
fn default_transmission_config_is_disabled_legacy_and_valid() {
    let config = TransmissionConfig::default();
    assert!(config.is_default());
    assert!(!config.enabled);
    assert_eq!(config.validate(&SignalingConfig::default()), Ok(()));
}

#[test]
fn enabled_config_requires_matching_configured_receptor_route() {
    let signaling = SignalingConfig::new(2)
        .with_emit_route(1, 1)
        .with_receive_slot(2, 1);
    let config = enabled_config().with_channels(1, 2);
    assert_eq!(config.validate(&signaling), Ok(()));

    let mismatch = enabled_config().with_channels(1, 0);
    assert!(matches!(
        mismatch.validate(&signaling),
        Err(TransmissionError::RouteMismatch {
            emit_species: Some(1),
            receive_species: Some(0),
            ..
        })
    ));

    let unmapped = SignalingConfig::new(2).without_emit_route(3);
    let bad = enabled_config().with_channels(3, 0);
    assert!(matches!(
        bad.validate(&unmapped),
        Err(TransmissionError::RouteMismatch {
            emit_species: None,
            ..
        })
    ));
}

#[test]
fn invalid_transmission_bounds_are_rejected() {
    let signaling = SignalingConfig::default();
    let mut config = enabled_config();
    config.emit_channel = 16;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.min_weight = Fx::from_int(2);
    config.max_weight = Fx::from_int(1);
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.threshold = Fx::ZERO;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.decay_rate = Fx::from_int(2);
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.delay_ticks = 5;
    config.max_delay_ticks = 4;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.max_pending_impulses = 0;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.max_pending_impulses = MAX_TRANSMISSION_QUEUE_CAPACITY + 1;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.transmit_cost_raw = -1;
    assert!(config.validate(&signaling).is_err());
    config = enabled_config();
    config.plasticity_rate = Fx::NEG_ONE;
    assert!(config.validate(&signaling).is_err());
}

#[test]
fn impulse_queue_is_bounded_fifo_ring_and_roundtrips() {
    let mut queue = ImpulseQueue::new(3);
    assert!(queue.is_empty());
    assert_eq!(queue.capacity(), 3);
    for index in 0..3 {
        assert!(queue.push(Impulse {
            due_tick: 10 + index as u64,
            amplitude_raw: index,
        }));
    }
    assert_eq!(queue.len(), 3);
    assert!(!queue.push(Impulse {
        due_tick: 99,
        amplitude_raw: 99,
    }));
    assert_eq!(queue.front().unwrap().due_tick, 10);
    let first = queue.pop_front().unwrap();
    assert_eq!(first.due_tick, 10);
    assert!(queue.push(Impulse {
        due_tick: 20,
        amplitude_raw: 3,
    }));
    let fifo: Vec<Impulse> = queue.iter().collect();
    assert_eq!(
        fifo.iter().map(|i| i.due_tick).collect::<Vec<_>>(),
        vec![11, 12, 20]
    );
    let rebuilt = ImpulseQueue::from_fifo(3, &fifo).unwrap();
    assert_eq!(rebuilt.iter().collect::<Vec<_>>(), fifo);
    assert!(ImpulseQueue::from_fifo(2, &fifo).is_none());
    assert!(ImpulseQueue::from_fifo(0, &[]).is_none());
}

#[test]
fn junction_defaults_state_and_validation_and_plasticity_clamp() {
    let config = enabled_config().with_weight_range(
        Fx::from_int(1),
        Fx::from_raw(-2 * Fx::ONE_RAW),
        Fx::from_int(2),
    );
    let mut config = config;
    config.threshold = Fx::from_int(2);
    config.potential_cap = Fx::from_int(4);
    config.delay_ticks = 3;
    config.decay_rate = Fx::HALF;
    let junction = JunctionState::new(BondId(7), &config);
    assert_eq!(junction.bond_id, BondId(7));
    assert_eq!(junction.weight_raw, Fx::ONE_RAW);
    assert_eq!(junction.threshold_raw, 2 * Fx::ONE_RAW);
    assert_eq!(junction.delay_ticks, 3);
    assert_eq!(junction.decay_rate_raw, Fx::HALF.raw());
    assert_eq!(junction.a_to_b.pending.capacity(), 8);
    assert_eq!(junction.incoming_potential_raw(true), 0);
    assert_eq!(junction.validate(&config), Ok(()));

    // Firing strengthens (+rate), subthreshold delivery weakens (-rate).
    let strengthened = junction.plastic_weight(true, &config).unwrap();
    assert!(strengthened.1);
    assert!(strengthened.0 > junction.weight_raw);
    let weakened = junction.plastic_weight(false, &config).unwrap();
    assert!(!weakened.1);
    assert!(weakened.0 < junction.weight_raw);

    // Clamp at both bounds reports no further change.
    let mut at_max = junction.clone();
    at_max.weight_raw = config.max_weight.raw();
    assert_eq!(at_max.plastic_weight(true, &config), None);
    assert!(at_max.plastic_weight(false, &config).unwrap().0 < at_max.weight_raw,);
    let mut at_min = junction.clone();
    at_min.weight_raw = config.min_weight.raw();
    assert_eq!(at_min.plastic_weight(false, &config), None);

    let mut bad = junction.clone();
    bad.weight_raw = config.max_weight.raw() + 1;
    assert!(bad.validate(&config).is_err());
    let mut bad = junction.clone();
    bad.delay_ticks = config.max_delay_ticks + 1;
    assert!(bad.validate(&config).is_err());
    let mut bad = junction;
    bad.a_to_b.potential_raw = config.potential_cap.raw() + 1;
    assert!(bad.validate(&config).is_err());
}

#[test]
fn q16_helpers_scale_signed_weight_and_leak() {
    assert_eq!(
        q16_mul_raw(Fx::from_int(2).raw(), Fx::NEG_ONE.raw()),
        -2 * Fx::ONE_RAW
    );
    assert_eq!(
        q16_mul_raw(Fx::from_ratio(1, 2).raw(), Fx::ONE.raw()),
        Fx::from_ratio(1, 2).raw()
    );
    // Positive and negative potentials leak toward zero.
    assert_eq!(
        q16_decay_raw(Fx::from_int(4).raw(), Fx::HALF.raw()),
        Fx::from_int(2).raw()
    );
    assert_eq!(
        q16_decay_raw(Fx::from_raw(-4 * Fx::ONE_RAW).raw(), Fx::HALF.raw()),
        -2 * Fx::ONE_RAW
    );
    assert_eq!(
        q16_decay_raw(Fx::from_int(4).raw(), 0),
        Fx::from_int(4).raw()
    );
    assert_eq!(q16_decay_raw(Fx::from_int(4).raw(), Fx::ONE.raw()), 0);
}

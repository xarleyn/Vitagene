use super::*;

const ALL: [FieldChannel; FieldChannel::COUNT] = FieldChannel::ALL;

#[test]
fn channel_indices_names_and_roundtrip() {
    assert_eq!(ALL.len(), FieldChannel::COUNT);
    for (i, channel) in ALL.into_iter().enumerate() {
        assert_eq!(channel.index(), i);
        assert_eq!(FieldChannel::from_index(i), Some(channel));
        assert_eq!(FieldChannel::from_index(u8::MAX as usize), None);
        assert!(!channel.name().is_empty());
    }
    assert_eq!(FieldChannel::Light.name(), "light");
    assert_eq!(FieldChannel::CarbonDioxide.to_string(), "carbon_dioxide");
    let mut sorted = ALL;
    sorted.sort();
    assert_eq!(sorted, ALL);
}

#[test]
fn channel_matter_classification_is_exhaustive_partition() {
    // Explicit expectations per channel variant.
    let expected = [
        (FieldChannel::Light, false),
        (FieldChannel::Nutrients, true),
        (FieldChannel::Temperature, false),
        (FieldChannel::Toxins, true),
        (FieldChannel::Oxygen, false),
        (FieldChannel::CarbonDioxide, false),
        (FieldChannel::Signal, false),
    ];
    assert_eq!(expected.len(), FieldChannel::COUNT);
    for (channel, is_matter) in expected {
        assert_eq!(channel.is_matter(), is_matter, "channel {channel}");
        assert_eq!(channel.is_non_matter(), !is_matter, "channel {channel}");
        assert_eq!(
            FieldChannel::MATTER_CHANNELS.contains(&channel),
            is_matter,
            "MATTER_CHANNELS membership for {channel}"
        );
        assert_eq!(
            FieldChannel::NON_MATTER_CHANNELS.contains(&channel),
            !is_matter,
            "NON_MATTER_CHANNELS membership for {channel}"
        );
    }

    let mut matter = Vec::new();
    let mut non_matter = Vec::new();
    for channel in FieldChannel::ALL {
        if channel.is_matter() {
            matter.push(channel);
        } else {
            non_matter.push(channel);
        }
    }
    assert_eq!(matter, FieldChannel::MATTER_CHANNELS);
    assert_eq!(non_matter, FieldChannel::NON_MATTER_CHANNELS);
    assert_eq!(MATTER_CHANNELS, FieldChannel::MATTER_CHANNELS);
    assert_eq!(NON_MATTER_CHANNELS, FieldChannel::NON_MATTER_CHANNELS);
    assert_eq!(MATTER_CHANNELS.len(), MATTER_CHANNEL_COUNT);
    assert_eq!(NON_MATTER_CHANNELS.len(), NON_MATTER_CHANNEL_COUNT);
    assert_eq!(
        MATTER_CHANNEL_COUNT + NON_MATTER_CHANNEL_COUNT,
        FieldChannel::COUNT
    );
    assert!(FieldChannel::Nutrients.is_matter());
    assert!(FieldChannel::Toxins.is_matter());
    assert!(!FieldChannel::Oxygen.is_matter());
    assert!(!FieldChannel::CarbonDioxide.is_matter());
    assert!(!FieldChannel::Light.is_matter());
    assert!(!FieldChannel::Temperature.is_matter());
    assert!(!FieldChannel::Signal.is_matter());

    // Both partitions are sorted by stable channel index.
    for channels in [MATTER_CHANNELS.as_slice(), NON_MATTER_CHANNELS.as_slice()] {
        assert!(
            channels
                .windows(2)
                .all(|pair| pair[0].index() < pair[1].index())
        );
    }
}

#[test]
fn invalid_dimensions_are_rejected() {
    assert_eq!(FieldStorage::new(0, 4), Err(FieldError::ZeroDimensions));
    assert_eq!(FieldStorage::new(4, 0), Err(FieldError::ZeroDimensions));
    assert_eq!(FlowField::new(0, 4), Err(FieldError::ZeroDimensions));
}

#[test]
fn get_set_and_bounds_checks() {
    let mut storage = FieldStorage::new(3, 2).unwrap();
    assert_eq!(storage.cell_count(), 6);
    assert_eq!(storage.get(FieldChannel::Light, 2, 1), Fx::ZERO);
    storage.set(FieldChannel::Light, 2, 1, Fx::from_int(7));
    assert_eq!(storage.get(FieldChannel::Light, 2, 1), Fx::from_int(7));
    assert_eq!(
        storage.try_get(FieldChannel::Light, 2, 1),
        Some(Fx::from_int(7))
    );
    assert_eq!(storage.try_get(FieldChannel::Light, 3, 1), None);
    assert_eq!(storage.try_get(FieldChannel::Light, 2, 2), None);
    assert_eq!(
        storage.try_set(FieldChannel::Light, 3, 0, Fx::ONE),
        Err(FieldError::OutOfBounds { x: 3, y: 0 })
    );
    // Channels are independent.
    assert_eq!(storage.get(FieldChannel::Nutrients, 2, 1), Fx::ZERO);
}

#[test]
fn double_buffer_operations() {
    let mut storage = FieldStorage::new(2, 2).unwrap();
    storage.set(FieldChannel::Oxygen, 0, 0, Fx::ONE);
    assert_eq!(storage.get_next(FieldChannel::Oxygen, 0, 0), Fx::ZERO);
    storage.copy_current_to_next_channel(FieldChannel::Oxygen);
    assert_eq!(storage.get_next(FieldChannel::Oxygen, 0, 0), Fx::ONE);
    storage.set_next(FieldChannel::Oxygen, 1, 0, Fx::from_int(2));
    assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
    storage.swap_channel(FieldChannel::Oxygen);
    assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::from_int(2));
    assert_eq!(storage.get_next(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
    storage.swap_buffers();
    assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
    assert_eq!(
        storage.get_next(FieldChannel::Oxygen, 1, 0),
        Fx::from_int(2)
    );
}

#[test]
fn fill_totals_and_mutable_slices() {
    let mut storage = FieldStorage::new(2, 2).unwrap();
    storage.fill(FieldChannel::Signal, Fx::from_int(3));
    assert_eq!(storage.total_raw(FieldChannel::Signal), 4 * 3 * 65536);
    assert_eq!(storage.totals_raw()[FieldChannel::Signal.index()], 786432);
    assert_eq!(
        storage.get_next(FieldChannel::Signal, 1, 1),
        Fx::from_int(3)
    );
    storage.set(FieldChannel::Signal, 0, 0, Fx::from_raw(-65536));
    assert_eq!(storage.total_raw(FieldChannel::Signal), 3 * 196608 - 65536);

    let (current, next) = storage.current_and_next_mut(FieldChannel::Light);
    assert_eq!(current.len(), 4);
    assert_eq!(next.len(), 4);
    storage.clear();
    assert_eq!(storage.total_raw(FieldChannel::Signal), 0);
}

#[test]
fn matter_totals_exclude_non_matter_channels() {
    let mut storage = FieldStorage::new(2, 2).unwrap();
    storage.set(FieldChannel::Light, 0, 0, Fx::from_int(5));
    storage.set(FieldChannel::Nutrients, 0, 0, Fx::from_int(2));
    storage.set(FieldChannel::Nutrients, 1, 0, Fx::from_raw(-Fx::ONE_RAW));
    storage.set(FieldChannel::Temperature, 0, 0, Fx::from_int(7));
    storage.set(FieldChannel::Toxins, 0, 0, Fx::from_int(3));
    storage.set(FieldChannel::Oxygen, 0, 0, Fx::from_int(4));
    storage.set(FieldChannel::CarbonDioxide, 0, 0, Fx::from_int(6));
    storage.set(FieldChannel::Signal, 0, 0, Fx::from_int(9));

    let nutrients_raw = Fx::from_int(2).raw() as i64 + Fx::from_raw(-Fx::ONE_RAW).raw() as i64;
    assert_eq!(storage.total_raw(FieldChannel::Nutrients), nutrients_raw);
    // VIT-113 policy: O2/CO2 are reserved gas-state channels excluded from
    // the v1 matter registry, so only Nutrients + Toxins contribute.
    assert_eq!(
        storage.total_raw_matter(),
        nutrients_raw + Fx::from_int(3).raw() as i64
    );
    assert_eq!(
        storage.total_raw(FieldChannel::Oxygen),
        Fx::from_int(4).raw() as i64
    );
    assert_eq!(
        storage.total_raw(FieldChannel::CarbonDioxide),
        Fx::from_int(6).raw() as i64
    );

    // Subset totals are indexed by channel index and zero elsewhere.
    let subset = storage.totals_raw_for(&[
        FieldChannel::Signal,
        FieldChannel::Nutrients,
        FieldChannel::Nutrients,
    ]);
    assert_eq!(subset[FieldChannel::Nutrients.index()], nutrients_raw);
    assert_eq!(
        subset[FieldChannel::Signal.index()],
        Fx::from_int(9).raw() as i64
    );
    for channel in FieldChannel::ALL {
        if channel != FieldChannel::Nutrients && channel != FieldChannel::Signal {
            assert_eq!(subset[channel.index()], 0);
        }
    }
    // Order and duplicates in the filter do not affect the result.
    let reversed = storage.totals_raw_for(&[FieldChannel::Nutrients, FieldChannel::Signal]);
    assert_eq!(subset, reversed);

    let matter = storage.totals_raw_for(&FieldChannel::MATTER_CHANNELS);
    assert_eq!(matter.iter().sum::<i64>(), storage.total_raw_matter());
    for channel in FieldChannel::NON_MATTER_CHANNELS {
        assert_eq!(matter[channel.index()], 0);
    }
}

#[test]
fn resize_preserves_overlap_and_resets_next() {
    let mut storage = FieldStorage::new(2, 2).unwrap();
    storage.set(FieldChannel::Temperature, 0, 0, Fx::from_int(1));
    storage.set(FieldChannel::Temperature, 1, 0, Fx::from_int(2));
    storage.set(FieldChannel::Temperature, 0, 1, Fx::from_int(3));
    storage.set(FieldChannel::Temperature, 1, 1, Fx::from_int(4));
    storage.set_next(FieldChannel::Temperature, 0, 0, Fx::from_int(9));

    storage.resize(3, 1).unwrap();
    assert_eq!(storage.width(), 3);
    assert_eq!(storage.height(), 1);
    assert_eq!(
        storage.get(FieldChannel::Temperature, 0, 0),
        Fx::from_int(1)
    );
    assert_eq!(
        storage.get(FieldChannel::Temperature, 1, 0),
        Fx::from_int(2)
    );
    assert_eq!(storage.get(FieldChannel::Temperature, 2, 0), Fx::ZERO);
    assert_eq!(
        storage.get_next(FieldChannel::Temperature, 0, 0),
        Fx::from_int(1)
    );
    assert_eq!(storage.get_next(FieldChannel::Temperature, 2, 0), Fx::ZERO);
    assert_eq!(storage.resize(0, 1), Err(FieldError::ZeroDimensions));
}

#[test]
fn signal_layers_are_independent_and_default_allocates_single_legacy_layer() {
    let legacy = FieldStorage::new(2, 2).unwrap();
    assert_eq!(legacy.signal_channel_count(), 1);
    assert_eq!(
        FieldStorage::new_with_signal_channels(2, 2, 0).unwrap_err(),
        FieldError::InvalidSignalChannelCount(0)
    );
    assert_eq!(
        FieldStorage::new_with_signal_channels(2, 2, 17).unwrap_err(),
        FieldError::InvalidSignalChannelCount(17)
    );

    let mut storage = FieldStorage::new_with_signal_channels(3, 2, 3).unwrap();
    assert_eq!(storage.signal_channel_count(), 3);
    storage.set_signal(0, 0, 0, Fx::ONE);
    storage.set_signal(1, 0, 0, Fx::from_int(2));
    storage.set_signal(2, 1, 1, Fx::from_int(3));
    assert_eq!(storage.get(FieldChannel::Signal, 0, 0), Fx::ONE);
    assert_eq!(storage.get_signal(0, 0, 0), Fx::ONE);
    assert_eq!(storage.get_signal(1, 0, 0), Fx::from_int(2));
    assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(3));
    // Independent channels.
    assert_eq!(storage.get_signal(1, 0, 1), Fx::ZERO);
    assert_eq!(storage.get_signal(2, 0, 0), Fx::ZERO);
    assert_eq!(storage.total_signal_raw(1), 2 * 65_536);
    assert_eq!(
        storage.extra_signal_totals_raw()[0],
        storage.total_signal_raw(1)
    );
    assert_eq!(
        storage.extra_signal_totals_raw()[1],
        storage.total_signal_raw(2)
    );

    // Double-buffer operations cover extra signal layers.
    storage.copy_current_to_next();
    assert_eq!(storage.get_signal_next(1, 0, 0), Fx::from_int(2));
    storage.set_signal_next(1, 1, 0, Fx::from_int(5));
    storage.swap_signal_channel(1);
    assert_eq!(storage.get_signal(1, 1, 0), Fx::from_int(5));
    assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(3));
    storage.set_signal_next(2, 1, 1, Fx::from_int(4));
    storage.swap_buffers();
    assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(4));
    assert_eq!(storage.get_signal_next(2, 1, 1), Fx::from_int(3));

    // fill_all and resize include extra signal layers.
    storage.fill_all(Fx::ZERO);
    assert_eq!(storage.get_signal(1, 0, 0), Fx::ZERO);
    storage.set_signal(2, 1, 1, Fx::from_int(7));
    storage.resize(2, 2).unwrap();
    assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(7));
    assert_eq!(storage.get_signal(2, 0, 0), Fx::ZERO);
    assert_eq!(storage.signal_channel_count(), 3);
}

#[test]
fn flow_field_max_abs_component_covers_both_axes() {
    let mut flow = FlowField::new(2, 2).unwrap();
    assert_eq!(flow.max_abs_component(), Fx::ZERO);
    flow.set(0, 0, Vec2::new(Fx::from_ratio(-3, 2), Fx::HALF));
    flow.set(1, 0, Vec2::new(Fx::from_ratio(1, 4), Fx::from_ratio(7, 4)));
    flow.set(0, 1, Vec2::new(Fx::ONE, Fx::NEG_ONE));
    assert_eq!(flow.max_abs_component(), Fx::from_ratio(7, 4));
    flow.set(1, 1, Vec2::new(Fx::ZERO, Fx::from_int(-5)));
    assert_eq!(flow.max_abs_component(), Fx::from_int(5));
    // Saturation avoids overflow on the most negative fixed-point value.
    flow.set(0, 0, Vec2::new(Fx::MIN, Fx::ZERO));
    assert_eq!(flow.max_abs_component(), Fx::MAX);
}

#[test]
fn flow_field_set_get_fill_and_resize() {
    let mut flow = FlowField::new(2, 2).unwrap();
    assert_eq!(flow.get(0, 0), Vec2::ZERO);
    let wind = Vec2::new(Fx::ONE, Fx::HALF);
    flow.set(1, 1, wind);
    assert_eq!(flow.try_get(1, 1), Some(wind));
    assert_eq!(flow.try_get(2, 0), None);
    assert_eq!(
        flow.try_set(2, 0, wind),
        Err(FieldError::OutOfBounds { x: 2, y: 0 })
    );
    flow.fill(Vec2::from_ints(1, 0));
    assert_eq!(flow.get(0, 0), Vec2::from_ints(1, 0));
    flow.set(0, 0, Vec2::from_ints(5, 6));
    flow.resize(1, 2).unwrap();
    assert_eq!(flow.width(), 1);
    assert_eq!(flow.height(), 2);
    assert_eq!(flow.get(0, 0), Vec2::from_ints(5, 6));
    assert_eq!(flow.get(0, 1), Vec2::from_ints(1, 0));
}

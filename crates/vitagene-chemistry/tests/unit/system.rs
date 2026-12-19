use super::*;
use proptest::prelude::*;
use vitagene_core::{Fx, Pcg32, Vec2};
use vitagene_signaling::{SignalChannelRate, SignalingConfig, SignalingError};
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

use crate::config::{ChemistryConfig, ChemistryError};
use crate::report::{ChannelAudit, MAX_EXTRA_SIGNAL_CHANNELS, SignalChannelAudit, StepReport};

const S: i64 = 65536;

fn make_world(width: u32, height: u32, boundary: Boundary) -> World {
    World::new(
        WorldConfig::new(width, height, Fx::ONE)
            .with_chunk_size(4)
            .with_boundary(boundary),
    )
    .unwrap()
}

#[test]
fn diffusion_conserves_mass_and_keeps_fields_nonnegative() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world = make_world(9, 7, boundary);
        let mut rng = Pcg32::from_parts(123, 0, 0, 0);
        for channel in FieldChannel::ALL {
            for y in 0..7 {
                for x in 0..9 {
                    let raw = rng.next_bounded_u32(20 * 65536) as i32;
                    world.set_field(channel, x, y, Fx::from_raw(raw));
                }
            }
        }
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Light, Fx::from_ratio(1, 8))
            .with_diffusion_rate(FieldChannel::Nutrients, Fx::HALF)
            .with_diffusion_rate(FieldChannel::Temperature, Fx::ONE)
            .with_diffusion_rate(FieldChannel::Signal, Fx::from_ratio(3, 4))
            .with_decay_rate(FieldChannel::Oxygen, Fx::from_ratio(1, 10));
        let initial = world.field_totals_raw();
        let mut previous = initial;
        let mut cumulative_sink = [0i64; FieldChannel::COUNT];
        for _ in 0..5 {
            let report = update_fields(&mut world, &config).unwrap();
            assert!(report.is_conserved(), "report: {report:?}");
            assert_eq!(report.max_abs_imbalance_raw(), 0);
            assert!(report.diffusion_applied);
            assert!(report.decay_applied);
            assert!(!report.advection_applied);
            let after = world.field_totals_raw();
            for channel in FieldChannel::ALL {
                let idx = channel.index();
                let audit = report.audit(channel);
                assert_eq!(audit.channel, channel);
                assert_eq!(audit.before_raw, previous[idx]);
                assert_eq!(audit.after_raw, after[idx]);
                assert_eq!(audit.imbalance_raw, 0);
                assert!(audit.sink_raw >= 0);
                assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
                cumulative_sink[idx] += audit.sink_raw;
                // Once decayed, mass never returns: after <= previous.
                assert!(after[idx] <= previous[idx]);
            }
            for channel in FieldChannel::ALL {
                for y in 0..7 {
                    for x in 0..9 {
                        assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                    }
                }
            }
            previous = after;
        }
        for channel in FieldChannel::ALL {
            let idx = channel.index();
            assert_eq!(initial[idx] - previous[idx], cumulative_sink[idx]);
        }
        assert_eq!(cumulative_sink[FieldChannel::Light.index()], 0);
        assert!(cumulative_sink[FieldChannel::Oxygen.index()] > 0);
    }
}

#[test]
fn uniform_field_stays_uniform() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for decay in [Fx::ZERO, Fx::from_ratio(1, 4)] {
            let mut world = make_world(8, 6, boundary);
            for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
                world.fill_field(channel, Fx::from_int(4 + index as i32));
            }
            let config = ChemistryConfig::uniform(Fx::from_ratio(2, 5), decay);
            let report = update_fields(&mut world, &config).unwrap();
            assert!(report.is_conserved());
            for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
                let initial = Fx::from_int(4 + index as i32);
                let removed_raw = if initial.is_positive() {
                    ((initial.raw() as i128 * decay.raw() as i128) / S as i128) as i32
                } else {
                    0
                };
                let expected = Fx::from_raw(initial.raw() - removed_raw);
                for y in 0..6 {
                    for x in 0..8 {
                        assert_eq!(world.get_field(channel, x, y), expected);
                    }
                }
                let cells = 48i64;
                let audit = report.audit(channel);
                assert_eq!(audit.before_raw, initial.raw() as i64 * cells);
                assert_eq!(audit.sink_raw, removed_raw as i64 * cells);
                assert_eq!(audit.after_raw, expected.raw() as i64 * cells);
                assert_eq!(audit.imbalance_raw, 0);
            }
        }
    }
}

#[test]
fn gradient_spreads_monotonically() {
    let mut world =
        World::new(WorldConfig::new(9, 1, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    for x in 0..9u32 {
        let value = if x < 4 {
            Fx::from_int(10)
        } else if x == 4 {
            Fx::from_int(5)
        } else {
            Fx::ZERO
        };
        world.set_field(FieldChannel::Nutrients, x, 0, value);
    }
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 2));
    let gradient_energy = |world: &World| -> i128 {
        (0..8u32)
            .map(|x| {
                let diff = (world.get_field(FieldChannel::Nutrients, x + 1, 0).raw()
                    - world.get_field(FieldChannel::Nutrients, x, 0).raw())
                    as i128;
                diff * diff
            })
            .sum()
    };
    let initial_total = world.field_total_raw(FieldChannel::Nutrients);
    assert_eq!(initial_total, 45 * S);
    let mut prev_energy = gradient_energy(&world);
    let initial_high_edge = world.get_field(FieldChannel::Nutrients, 3, 0);
    let mut prev_high_edge = initial_high_edge;
    let mut prev_low_edge = world.get_field(FieldChannel::Nutrients, 4, 0);
    assert_eq!(prev_high_edge, Fx::from_int(10));
    assert_eq!(prev_low_edge, Fx::from_int(5));

    for _ in 0..4 {
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        let high_edge = world.get_field(FieldChannel::Nutrients, 3, 0);
        let low_edge = world.get_field(FieldChannel::Nutrients, 4, 0);
        assert!(high_edge <= prev_high_edge);
        assert!(low_edge >= prev_low_edge);
        prev_high_edge = high_edge;
        prev_low_edge = low_edge;

        let energy = gradient_energy(&world);
        assert!(
            energy < prev_energy,
            "gradient energy {prev_energy} -> {energy}"
        );
        prev_energy = energy;
        assert_eq!(
            world.field_total_raw(FieldChannel::Nutrients),
            initial_total
        );
    }
    // The peak-side edge lost mass and the low side gained mass further out.
    assert!(prev_high_edge < initial_high_edge);
    assert!(world.get_field(FieldChannel::Nutrients, 5, 0) > Fx::ZERO);
    assert!(world.get_field(FieldChannel::Nutrients, 6, 0) > Fx::ZERO);
}

#[test]
fn torus_and_walled_boundaries_diffuse_differently() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world = make_world(5, 5, boundary);
        world.set_field(FieldChannel::Light, 0, 0, Fx::ONE);
        let config = ChemistryConfig::default().with_diffusion_rate(FieldChannel::Light, Fx::ONE);
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        let quarter = Fx::from_ratio(1, 4);
        assert_eq!(world.get_field(FieldChannel::Light, 1, 0), quarter);
        assert_eq!(world.get_field(FieldChannel::Light, 0, 1), quarter);
        assert_eq!(world.get_field(FieldChannel::Light, 2, 0), Fx::ZERO);
        if boundary == Boundary::Toroidal {
            assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ZERO);
            assert_eq!(world.get_field(FieldChannel::Light, 4, 0), quarter);
            assert_eq!(world.get_field(FieldChannel::Light, 0, 4), quarter);
        } else {
            assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::HALF);
            assert_eq!(world.get_field(FieldChannel::Light, 4, 0), Fx::ZERO);
            assert_eq!(world.get_field(FieldChannel::Light, 0, 4), Fx::ZERO);
        }
        assert_eq!(world.field_total_raw(FieldChannel::Light), S);
    }
}

fn build_repeatable_world(boundary: Boundary) -> (World, ChemistryConfig) {
    let mut world = make_world(11, 9, boundary);
    let mut rng = Pcg32::from_parts(0xC0FFEE, 0, 0, 0);
    for channel in FieldChannel::ALL {
        for y in 0..9 {
            for x in 0..11 {
                let raw = rng.next_bounded_u32(10 * 65536) as i32;
                world.set_field(channel, x, y, Fx::from_raw(raw));
            }
        }
    }
    for y in 0..9 {
        for x in 0..11 {
            let fx = Fx::from_raw(rng.next_bounded_u32(8192) as i32 - 4096);
            let fy = Fx::from_raw(rng.next_bounded_u32(8192) as i32 - 4096);
            world.set_flow(x, y, Vec2::new(fx, fy));
        }
    }
    let config = ChemistryConfig::uniform(Fx::from_ratio(1, 8), Fx::from_ratio(1, 20))
        .with_diffusion_rate(FieldChannel::Light, Fx::from_ratio(1, 2))
        .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4))
        .with_advection_strength(Fx::from_ratio(1, 4));
    (world, config)
}

#[test]
fn repeated_runs_are_identical() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let (mut a, config) = build_repeatable_world(boundary);
        let (mut b, _) = build_repeatable_world(boundary);
        for _ in 0..8 {
            let report_a = update_fields(&mut a, &config).unwrap();
            let report_b = update_fields(&mut b, &config).unwrap();
            assert_eq!(report_a, report_b);
            assert!(report_a.is_conserved());
            assert_eq!(a.fields(), b.fields());
            assert_eq!(a.flow(), b.flow());
            assert_eq!(a.field_totals_raw(), b.field_totals_raw());
        }
        assert_eq!(a, b);

        let mut chem_a = Chemistry::new(config).unwrap();
        let mut chem_b = Chemistry::default();
        chem_b.set_config(config).unwrap();
        let (mut c, _) = build_repeatable_world(boundary);
        let (mut d, _) = build_repeatable_world(boundary);
        let report_c = chem_a.step(&mut c).unwrap();
        let report_d = chem_b.step(&mut d).unwrap();
        assert_eq!(report_c, report_d);
        assert_eq!(chem_a.cumulative_sinks_raw(), chem_b.cumulative_sinks_raw());
        assert_eq!(c, d);
    }
}

#[test]
fn decay_removes_expected_amount_into_sink() {
    let mut world = make_world(4, 3, Boundary::Toroidal);
    world.fill_field(FieldChannel::Nutrients, Fx::ONE);
    let config =
        ChemistryConfig::default().with_decay_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 4));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert!(report.decay_applied);
    assert!(!report.diffusion_applied);
    assert!(!report.advection_applied);
    let audit = report.audit(FieldChannel::Nutrients);
    assert_eq!(audit.before_raw, 12 * S);
    assert_eq!(audit.sink_raw, 12 * S / 4);
    assert_eq!(audit.after_raw, 12 * 3 * S / 4);
    assert_eq!(audit.imbalance_raw, 0);
    for y in 0..3 {
        for x in 0..4 {
            assert_eq!(
                world.get_field(FieldChannel::Nutrients, x, y),
                Fx::from_raw((3 * S / 4) as i32)
            );
        }
    }
    // Undecayed channels are untouched (zero stays zero).
    for channel in FieldChannel::ALL {
        if channel != FieldChannel::Nutrients {
            assert_eq!(world.field_total_raw(channel), 0);
        }
    }

    // Negative and tiny values are not decayed into mass creation.
    let mut world = make_world(2, 1, Boundary::Walled);
    world.set_field(FieldChannel::Nutrients, 0, 0, Fx::NEG_ONE);
    world.set_field(FieldChannel::Nutrients, 1, 0, Fx::from_raw(1));
    let report = update_fields(
        &mut world,
        &ChemistryConfig::default().with_decay_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 2)),
    )
    .unwrap();
    assert!(report.is_conserved());
    assert_eq!(report.audit(FieldChannel::Nutrients).sink_raw, 0);
    assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 0), Fx::NEG_ONE);
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 0),
        Fx::from_raw(1)
    );
}

#[test]
fn advection_moves_mass_upwind_and_conserves() {
    let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));

    // Rightward flow from cell (1,1).
    let mut world =
        World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
    world.set_flow(1, 1, Vec2::from_ints(1, 0));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert!(report.advection_applied);
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 1),
        Fx::from_raw((3 * S / 4) as i32)
    );
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 2, 1),
        Fx::from_raw((S / 4) as i32)
    );
    assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 1), Fx::ZERO);

    // Leftward flow is driven by negative velocity.
    let mut world =
        World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    world.set_field(FieldChannel::Nutrients, 2, 1, Fx::ONE);
    world.set_flow(1, 1, Vec2::from_ints(-1, 0));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 2, 1),
        Fx::from_raw((3 * S / 4) as i32)
    );
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 1),
        Fx::from_raw((S / 4) as i32)
    );

    // Downward flow (positive Y direction in grid rows).
    let mut world =
        World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
    world.set_flow(1, 1, Vec2::from_ints(0, 1));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 1),
        Fx::from_raw((3 * S / 4) as i32)
    );
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 2),
        Fx::from_raw((S / 4) as i32)
    );
}

#[test]
fn advection_wraps_on_torus_and_stops_at_walls() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world = make_world(5, 3, boundary);
        world.set_field(FieldChannel::Nutrients, 4, 1, Fx::ONE);
        world.set_flow(4, 1, Vec2::from_ints(1, 0));
        let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        if boundary == Boundary::Toroidal {
            assert_eq!(
                world.get_field(FieldChannel::Nutrients, 4, 1),
                Fx::from_raw((3 * S / 4) as i32)
            );
            assert_eq!(
                world.get_field(FieldChannel::Nutrients, 0, 1),
                Fx::from_raw((S / 4) as i32)
            );
        } else {
            assert_eq!(world.get_field(FieldChannel::Nutrients, 4, 1), Fx::ONE);
            assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 1), Fx::ZERO);
        }
        assert_eq!(world.field_total_raw(FieldChannel::Nutrients), S);
    }

    // Uniform field with uniform flow on a torus stays uniform.
    let mut world = make_world(6, 4, Boundary::Toroidal);
    world.fill_field(FieldChannel::Nutrients, Fx::from_int(2));
    world.fill_flow(Vec2::from_ints(1, 0));
    let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    for y in 0..4 {
        for x in 0..6 {
            assert_eq!(
                world.get_field(FieldChannel::Nutrients, x, y),
                Fx::from_int(2)
            );
        }
    }
}

#[test]
fn invalid_config_does_not_mutate_world() {
    let mut world = make_world(4, 4, Boundary::Toroidal);
    world.set_field(FieldChannel::Light, 0, 0, Fx::ONE);
    let before = world.fields().clone();
    let bad = ChemistryConfig::default().with_global_diffusion_rate(Fx::from_int(2));
    assert!(update_fields(&mut world, &bad).is_err());
    assert_eq!(world.fields(), &before);
    assert!(Chemistry::new(bad).is_err());
}

fn balanced_report() -> StepReport {
    let audits = std::array::from_fn(|index| {
        let channel = FieldChannel::ALL[index];
        ChannelAudit {
            channel,
            before_raw: 100,
            after_raw: 90,
            sink_raw: 10,
            imbalance_raw: 0,
        }
    });
    StepReport {
        audits,
        signal_audits: [SignalChannelAudit::default(); MAX_EXTRA_SIGNAL_CHANNELS],
        signal_audit_count: 0,
        diffusion_applied: true,
        advection_applied: true,
        decay_applied: true,
    }
}

#[test]
fn matter_audit_view_filters_non_matter_channels() {
    let report = balanced_report();
    assert!(report.is_conserved());
    assert!(report.matter_is_conserved());
    assert_eq!(report.max_abs_imbalance_raw(), 0);
    assert_eq!(report.max_abs_matter_imbalance_raw(), 0);

    let matter = report.matter_audits();
    assert_eq!(matter.len(), FieldChannel::MATTER_CHANNELS.len());
    assert_eq!(
        matter.map(|audit| audit.channel),
        FieldChannel::MATTER_CHANNELS
    );
    assert!(matter.iter().all(|audit| audit.channel.is_matter()));
    for (index, audit) in report.audits.iter().enumerate() {
        assert_eq!(audit.channel, FieldChannel::ALL[index]);
    }

    // Non-matter imbalances do not fail the v1 matter audit.
    for channel in FieldChannel::NON_MATTER_CHANNELS {
        let mut report = balanced_report();
        report.audits[channel.index()].imbalance_raw = 7;
        assert!(!report.is_conserved());
        assert!(report.matter_is_conserved());
        assert_eq!(report.max_abs_imbalance_raw(), 7);
        assert_eq!(report.max_abs_matter_imbalance_raw(), 0);
        assert!(report.matter_audits().iter().all(ChannelAudit::is_balanced));
    }

    // Any matter imbalance is surfaced by the matter view.
    for channel in FieldChannel::MATTER_CHANNELS {
        let mut report = balanced_report();
        report.audits[channel.index()].imbalance_raw = -5;
        assert!(!report.is_conserved());
        assert!(!report.matter_is_conserved());
        assert_eq!(report.max_abs_matter_imbalance_raw(), 5);
        assert!(
            report
                .matter_audits()
                .iter()
                .any(|audit| audit.channel == channel)
        );
    }
}

#[test]
fn matter_channels_conserve_under_diffusion_decay_and_advection() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world = make_world(7, 5, boundary);
        for (i, channel) in FieldChannel::ALL.into_iter().enumerate() {
            for y in 0..5u32 {
                for x in 0..7u32 {
                    let value = if channel == FieldChannel::Light {
                        Fx::from_int(10 + x as i32)
                    } else {
                        Fx::from_int(1 + ((x + y + i as u32) % 5) as i32)
                    };
                    world.set_field(channel, x, y, value);
                }
            }
        }
        world.fill_flow(Vec2::new(Fx::from_ratio(1, 16), Fx::from_ratio(-1, 16)));
        let config = ChemistryConfig::default()
            .with_global_diffusion_rate(Fx::from_ratio(1, 4))
            .with_decay_rate(FieldChannel::Light, Fx::from_ratio(1, 2))
            .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 2))
            .with_decay_rate(FieldChannel::Toxins, Fx::from_ratio(1, 8))
            .with_advection_strength(Fx::from_ratio(1, 4));
        assert_eq!(
            config.validate_with_flow(world.max_abs_flow_component()),
            Ok(())
        );
        let initial_matter = world.field_total_matter_raw();
        let mut matter_sink = 0i64;
        for _ in 0..4 {
            let report = update_fields_checked(&mut world, &config).unwrap();
            assert!(report.is_conserved(), "report: {report:?}");
            assert!(report.matter_is_conserved(), "report: {report:?}");
            assert_eq!(report.max_abs_matter_imbalance_raw(), 0);
            let matter = report.matter_audits();
            assert_eq!(matter.len(), FieldChannel::MATTER_CHANNELS.len());
            assert!(matter.iter().all(|audit| audit.channel.is_matter()));
            for non_matter in FieldChannel::NON_MATTER_CHANNELS {
                assert!(!matter.iter().any(|audit| audit.channel == non_matter));
            }
            let light = report.audit(FieldChannel::Light);
            assert!(light.sink_raw > 0);
            assert_eq!(light.before_raw - light.after_raw, light.sink_raw);
            let signal = report.audit(FieldChannel::Signal);
            assert!(signal.sink_raw > 0);
            let toxins = report.audit(FieldChannel::Toxins);
            assert!(toxins.sink_raw > 0);
            for channel in FieldChannel::ALL {
                for y in 0..5 {
                    for x in 0..7 {
                        assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                    }
                }
            }
            for channel in FieldChannel::MATTER_CHANNELS {
                matter_sink += report.audit(channel).sink_raw;
            }
        }
        // Only Toxins decays among matter channels, so its sink equals the field loss.
        assert!(matter_sink > 0);
        assert_eq!(initial_matter - world.field_total_matter_raw(), matter_sink);
    }
}

#[test]
fn validate_for_world_uses_flow_field_max() {
    let mut world = make_world(4, 3, Boundary::Toroidal);
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 4))
        .with_advection_strength(Fx::from_ratio(3, 4));
    let chemistry = Chemistry::new(config).unwrap();
    assert_eq!(chemistry.validate_for_world(&world), Ok(()));
    // Exact boundary: 0.25 + 4 * 0.75 * 0.25 = 1.0.
    world.set_flow(2, 1, Vec2::new(Fx::from_ratio(1, 4), Fx::from_ratio(-1, 8)));
    assert_eq!(world.max_abs_flow_component(), Fx::from_ratio(1, 4));
    assert_eq!(chemistry.validate_for_world(&world), Ok(()));
    // One raw unit beyond the boundary violates CFL for Nutrients.
    let over = Fx::from_raw(Fx::from_ratio(1, 4).raw() + 1);
    world.set_flow(0, 0, Vec2::new(Fx::ZERO, -over));
    assert_eq!(world.max_abs_flow_component(), over);
    assert_eq!(
        chemistry.validate_for_world(&world),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Nutrients,
            diffusion_rate: Fx::from_ratio(1, 4),
            advection_strength: Fx::from_ratio(3, 4),
            max_abs_flow_component: over,
        })
    );
}

#[test]
fn checked_step_rejects_cfl_violation_without_mutating_world_or_sinks() {
    let mut world = make_world(4, 4, Boundary::Walled);
    world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
    world.set_flow(1, 1, Vec2::new(Fx::from_ratio(1, 4), Fx::ZERO));
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(9, 10))
        .with_advection_strength(Fx::from_ratio(1, 4));
    let mut chemistry = Chemistry::new(config).unwrap();
    let before_world = world.clone();
    let before_sinks = *chemistry.cumulative_sinks_raw();

    assert!(matches!(
        chemistry.validate_for_world(&world),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Nutrients,
            ..
        })
    ));
    assert!(matches!(
        chemistry.step_checked(&mut world),
        Err(ChemistryError::CflViolation { .. })
    ));
    assert_eq!(world, before_world);
    assert_eq!(*chemistry.cumulative_sinks_raw(), before_sinks);
    assert!(matches!(
        update_fields_checked(&mut world, &config),
        Err(ChemistryError::CflViolation { .. })
    ));
    assert_eq!(world, before_world);

    // Removing the flow satisfies the bound: the checked step succeeds.
    let before_fields = world.fields().clone();
    world.set_flow(1, 1, Vec2::ZERO);
    let report = chemistry.step_checked(&mut world).unwrap();
    assert!(report.matter_is_conserved());
    assert_ne!(world.fields(), &before_fields);
}

#[test]
fn checked_step_at_exact_bound_never_goes_negative() {
    let mut world =
        World::new(WorldConfig::new(3, 3, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
    let quarter = Fx::from_ratio(1, 4);
    let neg_quarter = Fx::from_ratio(-1, 4).raw();
    // Four outflow edges from the center cell (1, 1).
    world.set_flow(1, 1, Vec2::new(quarter, quarter));
    world.set_flow(0, 1, Vec2::new(Fx::from_raw(neg_quarter), Fx::ZERO));
    world.set_flow(1, 0, Vec2::new(Fx::ZERO, Fx::from_raw(neg_quarter)));
    assert_eq!(world.max_abs_flow_component(), quarter);
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, quarter)
        .with_advection_strength(Fx::from_ratio(3, 4));
    // 0.25 + 4 * 0.75 * 0.25 = 1.0 exactly.
    assert_eq!(config.validate_with_flow(quarter), Ok(()));
    let report = update_fields_checked(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert!(report.matter_is_conserved());
    assert_eq!(world.get_field(FieldChannel::Nutrients, 1, 1), Fx::ZERO);
    for (x, y) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, x, y),
            Fx::from_ratio(1, 4),
            "cell ({x}, {y})"
        );
    }
    for channel in FieldChannel::ALL {
        for y in 0..3 {
            for x in 0..3 {
                assert!(world.get_field(channel, x, y) >= Fx::ZERO);
            }
        }
    }
    let audit = report.audit(FieldChannel::Nutrients);
    assert_eq!(audit.before_raw, Fx::ONE_RAW as i64);
    assert_eq!(audit.after_raw, Fx::ONE_RAW as i64);
    assert_eq!(audit.sink_raw, 0);
    assert_eq!(audit.imbalance_raw, 0);
}

#[test]
fn chunk_boundary_crosses_are_processed() {
    let mut world = World::new(
        WorldConfig::new(10, 1, Fx::ONE)
            .with_chunk_size(4)
            .with_boundary(Boundary::Walled),
    )
    .unwrap();
    // Cell (3,0) is the last cell of chunk 0; its right neighbour is in chunk 1.
    world.set_field(FieldChannel::Light, 3, 0, Fx::ONE);
    let config = ChemistryConfig::default().with_diffusion_rate(FieldChannel::Light, Fx::ONE);
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert_eq!(world.get_field(FieldChannel::Light, 3, 0), Fx::HALF);
    assert_eq!(
        world.get_field(FieldChannel::Light, 2, 0),
        Fx::from_raw((S / 4) as i32)
    );
    assert_eq!(
        world.get_field(FieldChannel::Light, 4, 0),
        Fx::from_raw((S / 4) as i32)
    );
    assert_eq!(world.get_field(FieldChannel::Light, 5, 0), Fx::ZERO);
    assert_eq!(world.field_total_raw(FieldChannel::Light), S);
}

#[test]
fn chemistry_tracks_cumulative_sinks_and_reset() {
    let mut chemistry =
        Chemistry::new(ChemistryConfig::default().with_global_decay_rate(Fx::from_ratio(1, 4)))
            .unwrap();
    let mut world =
        World::new(WorldConfig::new(4, 1, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    world.fill_field(FieldChannel::Nutrients, Fx::ONE);
    let r1 = chemistry.step(&mut world).unwrap();
    assert!(r1.is_conserved());
    let first_sink = 4 * S / 4;
    assert_eq!(r1.audit(FieldChannel::Nutrients).sink_raw, first_sink);
    assert_eq!(
        chemistry.cumulative_sink_raw(FieldChannel::Nutrients),
        first_sink
    );
    let r2 = chemistry.step(&mut world).unwrap();
    assert!(r2.is_conserved());
    let second_sink = 4 * (3 * S / 4) / 4;
    assert_eq!(r2.audit(FieldChannel::Nutrients).sink_raw, second_sink);
    assert_eq!(
        chemistry.cumulative_sink_raw(FieldChannel::Nutrients),
        first_sink + second_sink
    );
    assert_eq!(chemistry.cumulative_sink_raw(FieldChannel::Signal), 0);
    chemistry.reset_sinks();
    assert_eq!(chemistry.cumulative_sink_raw(FieldChannel::Nutrients), 0);
}

#[test]
fn inert_default_chemistry_leaves_fields_unchanged() {
    let mut world = make_world(4, 4, Boundary::Toroidal);
    let mut rng = Pcg32::from_parts(7, 0, 0, 0);
    for x in 0..4 {
        for y in 0..4 {
            world.set_field(
                FieldChannel::Light,
                x,
                y,
                Fx::from_raw(rng.next_bounded_u32(100) as i32),
            );
        }
    }
    let before: Vec<Vec<Fx>> = FieldChannel::ALL
        .into_iter()
        .map(|channel| world.fields().current(channel).to_vec())
        .collect();
    let report = update_fields(&mut world, &ChemistryConfig::default()).unwrap();
    assert!(report.is_conserved());
    assert!(!report.diffusion_applied);
    assert!(!report.advection_applied);
    assert!(!report.decay_applied);
    for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
        assert_eq!(world.fields().current(channel), before[index].as_slice());
    }
}

#[test]
fn extra_signal_channels_diffuse_and_decay_independently_with_exact_audit() {
    let signaling = SignalingConfig::new(2)
        .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 2)));
    let world_config = WorldConfig::new(5, 1, Fx::ONE).with_boundary(Boundary::Walled);
    let mut world = World::with_signaling(world_config, signaling).unwrap();
    // Species 0 (legacy Signal) stays fixed: its legacy chemistry rate is zero.
    let species0_before = Fx::from_int(3);
    world.set_signal_field(0, 0, 0, species0_before);
    world.set_signal_field(0, 4, 0, species0_before);
    // Species 1 starts concentrated in one cell and diffuses/decays.
    world.set_signal_field(1, 2, 0, Fx::ONE);
    let before1 = world.signal_total_raw(1);
    let config = ChemistryConfig::default();
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert!(report.diffusion_applied);
    assert!(report.decay_applied);
    assert_eq!(report.signal_audit_count, 1);
    let audit = report.signal_audit(1).expect("species 1 audit");
    assert_eq!(audit.signal_channel, 1);
    assert_eq!(audit.before_raw, before1);
    assert!(audit.sink_raw > 0);
    assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
    assert_eq!(audit.imbalance_raw, 0);
    assert_eq!(world.signal_total_raw(1), audit.after_raw);
    // Species 0 is untouched by species 1 chemistry.
    assert_eq!(world.get_signal_field(0, 0, 0), species0_before);
    assert_eq!(world.get_signal_field(0, 4, 0), species0_before);
    assert_eq!(
        world.signal_total_raw(0),
        2 * i64::from(species0_before.raw())
    );
    // Diffusion spread species 1 to its direct neighbours before decay.
    assert!(world.get_signal_field(1, 1, 0) > Fx::ZERO);
    assert!(world.get_signal_field(1, 3, 0) > Fx::ZERO);
    assert_eq!(world.get_signal_field(1, 0, 0), Fx::ZERO);

    // Chemistry driver accumulates the extra species sink exactly.
    let mut chemistry = Chemistry::new(config).unwrap();
    let mut world2 = World::with_signaling(world_config, signaling).unwrap();
    world2.set_signal_field(1, 0, 0, Fx::from_int(2));
    chemistry.step(&mut world2).unwrap();
    let first_sink = chemistry.cumulative_signal_sink_raw(1);
    assert!(first_sink > 0);
    let second = chemistry.step(&mut world2).unwrap();
    let second_sink = second
        .signal_audit(1)
        .expect("second species audit")
        .sink_raw;
    assert_eq!(
        chemistry.cumulative_signal_sink_raw(1),
        first_sink + second_sink
    );
}

#[test]
fn signaling_cfl_violation_is_rejected_without_mutating_world() {
    let signaling = SignalingConfig::new(2)
        .with_channel_rate(1, SignalChannelRate::new(Fx::from_ratio(9, 10), Fx::ZERO));
    let world_config = WorldConfig::new(3, 3, Fx::ONE).with_boundary(Boundary::Walled);
    let mut world = World::with_signaling(world_config, signaling).unwrap();
    world.fill_flow(Vec2::new(Fx::from_ratio(1, 4), Fx::ZERO));
    world.set_signal_field(1, 1, 1, Fx::ONE);
    let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
    // Species 0 legacy diffusion 0 passes (4*0.25*0.25 = 0.25); species 1
    // 0.9 + 0.25 = 1.15 violates the bound.
    let mut chemistry = Chemistry::new(config).unwrap();
    assert_eq!(
        chemistry.validate_for_world(&world),
        Err(ChemistryError::Signaling(SignalingError::CflViolation {
            channel: 1,
            diffusion_rate: Fx::from_ratio(9, 10),
            advection_strength: Fx::from_ratio(1, 4),
            max_abs_flow_component: Fx::from_ratio(1, 4),
        }))
    );
    let before = world.fields().clone();
    assert_eq!(
        update_fields_checked(&mut world, &config),
        Err(ChemistryError::Signaling(SignalingError::CflViolation {
            channel: 1,
            diffusion_rate: Fx::from_ratio(9, 10),
            advection_strength: Fx::from_ratio(1, 4),
            max_abs_flow_component: Fx::from_ratio(1, 4),
        }))
    );
    assert_eq!(world.fields(), &before);
    assert_eq!(
        chemistry.step_checked(&mut world),
        Err(ChemistryError::Signaling(SignalingError::CflViolation {
            channel: 1,
            diffusion_rate: Fx::from_ratio(9, 10),
            advection_strength: Fx::from_ratio(1, 4),
            max_abs_flow_component: Fx::from_ratio(1, 4),
        }))
    );
    assert_eq!(world.fields(), &before);
}

#[test]
fn legacy_default_signaling_has_no_extra_signal_audits() {
    let mut world = make_world(3, 3, Boundary::Walled);
    world.set_field(FieldChannel::Signal, 1, 1, Fx::ONE);
    let config =
        ChemistryConfig::default().with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4));
    let report = update_fields(&mut world, &config).unwrap();
    assert!(report.is_conserved());
    assert_eq!(report.signal_audit_count, 0);
    assert!(report.signal_audits().is_empty());
    assert_eq!(report.audit(FieldChannel::Signal).sink_raw, 65_536 / 4);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn proptest_diffusion_conserves_and_stays_nonnegative(
        width in 1u32..=8,
        height in 1u32..=8,
        toroidal in any::<bool>(),
        alpha_raw in 0i32..=65536,
        decay_raw in 0i32..=65536,
        values in prop::collection::vec(0i32..=20 * 65536, 0..=64),
    ) {
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut world = World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(3)
                .with_boundary(boundary),
        ).unwrap();
        for (i, value) in values.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_field(FieldChannel::Nutrients, x, y, Fx::from_raw(*value));
        }
        let config = ChemistryConfig::uniform(
            Fx::from_raw(alpha_raw),
            Fx::from_raw(decay_raw),
        );
        let mut previous = world.field_totals_raw();
        for _ in 0..3 {
            let report = update_fields(&mut world, &config).unwrap();
            prop_assert!(report.is_conserved(), "report: {:?}", report);
            let after = world.field_totals_raw();
            for channel in FieldChannel::ALL {
                let idx = channel.index();
                let audit = report.audit(channel);
                prop_assert_eq!(audit.before_raw, previous[idx]);
                prop_assert_eq!(audit.after_raw, after[idx]);
                prop_assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
                prop_assert_eq!(audit.imbalance_raw, 0);
                previous[idx] = after[idx];
            }
            for channel in FieldChannel::ALL {
                for y in 0..height {
                    for x in 0..width {
                        prop_assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                    }
                }
            }
        }
    }

    #[test]
    fn proptest_combined_chemistry_conserves_mass(
        width in 1u32..=6,
        height in 1u32..=6,
        toroidal in any::<bool>(),
        diff_raw in 0i32..=32768,
        decay_raw in 0i32..=65536,
        strength_raw in 0i32..=8192,
        values in prop::collection::vec(0i32..=3 * 65536, 0..=36),
        flows in prop::collection::vec((-65536i32..=65536, -65536i32..=65536), 0..=36),
    ) {
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut world = World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(2)
                .with_boundary(boundary),
        ).unwrap();
        for (i, value) in values.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_field(FieldChannel::Nutrients, x, y, Fx::from_raw(*value));
        }
        for (i, &(fx, fy)) in flows.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
        }
        let config = ChemistryConfig::uniform(
            Fx::from_raw(diff_raw),
            Fx::from_raw(decay_raw),
        ).with_advection_strength(Fx::from_raw(strength_raw));
        let initial_total = world.field_total_raw(FieldChannel::Nutrients);
        let mut sink_sum = 0i64;
        for _ in 0..3 {
            let report = update_fields(&mut world, &config).unwrap();
            prop_assert!(report.is_conserved(), "report: {:?}", report);
            let audit = report.audit(FieldChannel::Nutrients);
            prop_assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
            prop_assert_eq!(audit.imbalance_raw, 0);
            sink_sum += audit.sink_raw;
            for y in 0..height {
                for x in 0..width {
                    prop_assert!(world.get_field(FieldChannel::Nutrients, x, y) >= Fx::ZERO);
                }
            }
        }
        prop_assert_eq!(
            world.field_total_raw(FieldChannel::Nutrients),
            initial_total - sink_sum
        );
    }

    #[test]
    fn proptest_advection_conserves_mass_for_any_strength(
        width in 1u32..=6,
        height in 1u32..=6,
        toroidal in any::<bool>(),
        strength_raw in 0i32..=65536,
        values in prop::collection::vec(0i32..=3 * 65536, 0..=36),
        flows in prop::collection::vec((-65536i32..=65536, -65536i32..=65536), 0..=36),
    ) {
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut world = World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(2)
                .with_boundary(boundary),
        ).unwrap();
        for (i, value) in values.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_field(FieldChannel::Signal, x, y, Fx::from_raw(*value));
        }
        for (i, &(fx, fy)) in flows.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
        }
        let config = ChemistryConfig::default()
            .with_advection_strength(Fx::from_raw(strength_raw));
        let initial = world.field_total_raw(FieldChannel::Signal);
        let report = update_fields(&mut world, &config).unwrap();
        prop_assert!(report.is_conserved(), "report: {:?}", report);
        prop_assert_eq!(report.audit(FieldChannel::Signal).sink_raw, 0);
        prop_assert_eq!(world.field_total_raw(FieldChannel::Signal), initial);
    }

    #[test]
    fn proptest_uniform_field_stationary_under_diffusion(
        width in 1u32..=8,
        height in 1u32..=8,
        toroidal in any::<bool>(),
        alpha_raw in 0i32..=65536,
        value_raw in 0i32..=100 * 65536,
    ) {
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut world = World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(3)
                .with_boundary(boundary),
        ).unwrap();
        let value = Fx::from_raw(value_raw);
        world.fill_field(FieldChannel::Temperature, value);
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Temperature, Fx::from_raw(alpha_raw));
        let report = update_fields(&mut world, &config).unwrap();
        prop_assert!(report.is_conserved());
        for y in 0..height {
            for x in 0..width {
                prop_assert_eq!(world.get_field(FieldChannel::Temperature, x, y), value);
            }
        }
    }

    #[test]
    fn proptest_checked_advection_at_bound_stays_nonnegative(
        width in 1u32..=6,
        height in 1u32..=6,
        toroidal in any::<bool>(),
        values in prop::collection::vec(0i32..=5 * 65536, 0..=36),
        flows in prop::collection::vec((-16384i32..=16384, -16384i32..=16384), 0..=36),
    ) {
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut world = World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(2)
                .with_boundary(boundary),
        ).unwrap();
        for (i, value) in values.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_field(FieldChannel::Oxygen, x, y, Fx::from_raw(*value));
        }
        for (i, &(fx, fy)) in flows.iter().enumerate() {
            let x = i as u32 % width;
            let y = i as u32 / width;
            if y >= height {
                break;
            }
            world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
        }
        // strength 1, diffusion 0, max |flow| <= 0.25 => 4 * 1 * 0.25 = 1.
        let config = ChemistryConfig::default().with_advection_strength(Fx::ONE);
        let mut previous_total = world.field_total_raw(FieldChannel::Oxygen);
        for _ in 0..2 {
            let report = update_fields_checked(&mut world, &config).unwrap();
            prop_assert!(report.is_conserved());
            prop_assert!(report.matter_is_conserved());
            prop_assert_eq!(world.field_total_raw(FieldChannel::Oxygen), previous_total);
            for y in 0..height {
                for x in 0..width {
                    prop_assert!(world.get_field(FieldChannel::Oxygen, x, y) >= Fx::ZERO);
                }
            }
            previous_total = world.field_total_raw(FieldChannel::Oxygen);
        }
    }
}

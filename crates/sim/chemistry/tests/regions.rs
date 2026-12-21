//! Exercise edge ordering even when invalid CFL causes intermediate saturation.
#![cfg(feature = "virtual-cluster")]

use vitagene_chemistry::{
    Chemistry, ChemistryConfig,
    regions::{Strip, layers},
};
use vitagene_core::{Fx, Vec2};
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

fn extract<T: Copy>(values: &[T], width: u32, x: u32, end: u32) -> Vec<T> {
    values
        .chunks_exact(width as usize)
        .flat_map(|row| row[x as usize..end as usize].iter().copied())
        .collect()
}

#[test]
fn regional_fields_preserve_reference_saturation_order_for_every_cut() {
    let width = 7;
    let height = 5;
    let strength = Fx::ONE;
    let field = FieldChannel::Temperature;
    let config = ChemistryConfig::default()
        .with_diffusion_rate(field, Fx::from_ratio(1, 8))
        .with_advection_strength(strength)
        .with_decay_rate(field, Fx::from_ratio(1, 13));
    let chemistry = Chemistry::new(config).unwrap();
    let mut observed_saturation = false;
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for chunk_size in [1, 2, 3, 7, 9] {
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(chunk_size)
                    .with_boundary(boundary),
            )
            .unwrap();
            for y in 0..height {
                for x in 0..width {
                    let value = match (x + 2 * y) % 5 {
                        1 => Fx::MIN,
                        2 => Fx::ZERO,
                        _ => Fx::MAX,
                    };
                    let sign = |i: u32| {
                        if i.is_multiple_of(2) {
                            Fx::ONE
                        } else {
                            -Fx::ONE
                        }
                    };
                    world.set_field(field, x, y, value);
                    world.flow_mut().set(x, y, Vec2::new(sign(x), sign(y)));
                }
            }
            let mut reference = world.clone();
            let report = chemistry.clone().step(&mut reference).unwrap();
            observed_saturation |= !report.is_conserved();
            let input = layers(&chemistry, &world).unwrap();
            let layer = &input[field.index()];
            for x in 0..width {
                for end in x + 1..=width {
                    let flow = extract(world.flow().data(), width, x, end);
                    let strip = Strip {
                        world_width: width,
                        height,
                        chunk_size,
                        boundary,
                        x,
                        width: end - x,
                        strength,
                        flow: &flow,
                    };
                    let result = strip
                        .solve(
                            &extract(layer.current, width, x, end),
                            layer.rates,
                            &layer.seam(x, &world, strength),
                            &layer.seam(end % width, &world, strength),
                        )
                        .unwrap();
                    assert_eq!(
                        result.values,
                        extract(reference.fields().current(field), width, x, end),
                        "boundary={boundary:?} chunk={chunk_size} x={x}..{end}"
                    );
                }
            }
        }
    }
    assert!(observed_saturation);
}

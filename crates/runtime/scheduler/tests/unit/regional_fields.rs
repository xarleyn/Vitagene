//! Exercise the real region wire format and commit barrier.
use super::*;
use crate::{SimConfig, Simulation};
use vitagene_chemistry::ChemistryConfig;
use vitagene_signaling::{MAX_SIGNAL_CHANNELS, SignalingConfig};
use vitagene_world::WorldConfig;

#[derive(Default)]
struct Workers {
    partitions: u8,
    side: u8,
    field_calls: usize,
    units: u64,
    fault: Option<&'static str>,
}

impl Workers {
    fn new(partitions: u8) -> Self {
        Self {
            partitions,
            ..Default::default()
        }
    }
}

impl RegionExecutor for Workers {
    fn grid_side(&self) -> u8 {
        self.side
    }

    fn partitions(&self) -> u8 {
        self.partitions
    }

    fn submit(
        &mut self,
        tick: u64,
        phase: RegionPhase,
        tasks: Vec<RegionTask>,
    ) -> Result<Vec<Vec<u8>>, String> {
        assert_eq!(tasks.len(), self.partitions as usize);
        let mut replies = Vec::new();
        let first = blake3::hash(&tasks[0].payload);
        for (index, task) in tasks.into_iter().enumerate() {
            if phase == RegionPhase::Fields {
                self.units += task.units;
                assert_eq!(task.units == 0, task.payload.is_empty());
                if self.side > 0 && task.units > 0 {
                    let shape = layout(&task.payload)?;
                    let cols = shape.world_width / u32::from(self.side);
                    let rows = shape.world_height / u32::from(self.side);
                    let owner =
                        grid_owner((shape.x / cols) as u8, (shape.y / rows) as u8, self.side);
                    assert_eq!(owner as usize, index);
                    assert_eq!(shape.height, rows);
                    assert!(shape.width <= cols);
                    assert_eq!(task.units, shape.cells as u64);
                }
            }
            replies.push(crate::regions::execute(phase, tick, index as u8, task)?);
        }
        if phase == RegionPhase::Fields {
            self.field_calls += 1;
            match self.fault {
                Some("loss") => {
                    replies.pop();
                }
                Some("late") if self.field_calls == 2 => return Err("interrupted".into()),
                Some("swapped") => replies.swap(0, 1),
                Some("changed") => replies[0][0] ^= 1,
                Some("fake_sink") => {
                    // Simulate a fully encoded but arithmetically wrong result.
                    let end = replies[0].len() - blake3::OUT_LEN;
                    replies[0][0] ^= 1;
                    let digest = tag(first, &replies[0][..end]);
                    replies[0][end..].copy_from_slice(digest.as_bytes());
                }
                _ => {}
            }
        }
        Ok(replies)
    }
}

fn example(width: u32, height: u32, chunk: u32, boundary: Boundary) -> (World, Chemistry) {
    let count = MAX_SIGNAL_CHANNELS as u8;
    let mut signaling = SignalingConfig::new(count);
    for species in 0..count {
        signaling = signaling.with_channel_rate(
            species,
            SignalChannelRate::new(
                Fx::from_ratio(1, 8 + i64::from(species)),
                Fx::from_ratio(1, 12 + i64::from(species)),
            ),
        );
    }
    let mut world = World::with_signaling(
        WorldConfig::new(width, height, Fx::ONE)
            .with_chunk_size(chunk)
            .with_boundary(boundary),
        signaling,
    )
    .unwrap();
    let config = ChemistryConfig::uniform(Fx::from_ratio(1, 8), Fx::from_ratio(1, 15))
        .with_advection_strength(Fx::from_ratio(1, 4));
    for y in 0..height {
        for x in 0..width {
            let flow = Vec2::new(
                Fx::from_ratio(i64::from(x) % 5 - 2, 16),
                Fx::from_ratio(i64::from(y) % 5 - 2, 16),
            );
            world.flow_mut().set(x, y, flow);
            let value =
                |i: u32| Fx::from_raw(((x * 10987 + y * 10321 + i * 9821 + 1) % 299993) as i32);
            for channel in FieldChannel::ALL {
                world.set_field(channel, x, y, value(channel.index() as u32));
            }
            for species in 0..count {
                world
                    .fields_mut()
                    .set_signal(species, x, y, value(10 + u32::from(species)));
            }
        }
    }
    let chemistry = Chemistry::new(config).unwrap();
    chemistry.validate_for_world(&world).unwrap();
    (world, chemistry)
}

#[test]
fn regional_fields_all_channels_partial_chunks_and_thin_or_empty_workers() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for (width, height, chunk) in [
            (1, 1, 1),
            (1, 4, 2),
            (2, 2, 1),
            (11, 7, 3),
            (16, 8, 4),
            (23, 1, 32),
        ] {
            let (mut world, mut chemistry) = example(width, height, chunk, boundary);
            let (mut local, mut chemistry_local) = (world.clone(), chemistry.clone());
            for n in [1, 2, 3, 7, MAX_STRIPS] {
                let mut workers = Workers::new(n);
                let actual = step(&mut chemistry, &mut world, 1, &mut workers).unwrap();
                let expected = chemistry_local.step(&mut local).unwrap();
                assert_eq!(workers.units, u64::from(width * height));
                assert_eq!(workers.field_calls, 1);
                assert_eq!(actual, expected);
                assert!(actual.is_conserved());
                assert_eq!(actual.signal_audit_count, MAX_EXTRA_SIGNAL_CHANNELS as u8);
                assert_eq!(world, local);
                assert_eq!(chemistry, chemistry_local);
            }
        }
    }
}

#[test]
fn regional_fields_limit_splits_wide_regions_and_rejects_bad_packets_without_mutation() {
    let (world, chemistry) = example(23, 5, 4, Boundary::Toroidal);
    let limit = 3400;
    for fault in ["loss", "late", "swapped", "changed", "fake_sink"] {
        let (mut distributed_world, mut remote) = (world.clone(), chemistry.clone());
        let mut workers = Workers::new(2);
        workers.fault = Some(fault);
        assert!(
            distributed(&mut remote, &mut distributed_world, 3, &mut workers, limit).is_err(),
            "fault {fault}"
        );
        assert_eq!(world, distributed_world);
        assert_eq!(chemistry, remote);
    }
    let (mut distributed_world, mut remote) = (world.clone(), chemistry.clone());
    let mut workers = Workers::new(2);
    let actual = distributed(&mut remote, &mut distributed_world, 3, &mut workers, limit).unwrap();
    assert!(workers.field_calls > 1);
    assert_eq!(workers.units, 23 * 5);
    let (mut local, mut reference) = (world.clone(), chemistry.clone());
    assert_eq!(actual, reference.step(&mut local).unwrap());
    assert_eq!(local, distributed_world);
    let active = regions::layers(&chemistry, &world).unwrap();
    let strength = chemistry.config().advection_strength;
    let bands = bands(&world, &active, 2, 0, strength, limit).unwrap();
    let mut request = pack(&world, &active, strength, 3, &bands, 0).0.payload;
    assert!(request.len() <= limit);
    for length in [1, HEADER_BYTES - 1, request.len() - 1] {
        assert!(execute(&request[..length]).is_err());
    }
    request[HEADER_BYTES - 4..HEADER_BYTES].fill(0xff);
    assert!(execute(&request).is_err());
}

#[test]
fn regional_fields_inactive_channels_still_swap_buffers() {
    let mut world = World::new(WorldConfig::new(2, 1, Fx::ONE)).unwrap();
    world.set_field(FieldChannel::Light, 0, 0, Fx::ONE);
    let mut local = world.clone();
    let mut workers = Workers::new(4);
    let actual = step(&mut Chemistry::default(), &mut world, 1, &mut workers).unwrap();
    assert_eq!(actual, Chemistry::default().step(&mut local).unwrap());
    assert_eq!(world, local);
    assert_eq!(workers.units, 0);
}

#[test]
fn regional_fields_grid_crosses_both_axes_and_matches_every_channel() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for side in [3u8, 5, 7] {
            let n = u32::from(side);
            for (w, h, chunk) in [(1, 1, 1), (3, 4, 4), (8, 5, 3), (7, 7, 64)] {
                let (mut world, mut chemistry) = example(w * n, h * n, chunk, boundary);
                let mut local = world.clone();
                let mut reference = chemistry.clone();
                let mut workers = Workers {
                    side,
                    ..Workers::new(side * side)
                };
                for tick in 1..=2 {
                    let report = step(&mut chemistry, &mut world, tick, &mut workers).unwrap();
                    assert_eq!(report, reference.step(&mut local).unwrap());
                    assert!(report.is_conserved());
                    assert_eq!(world, local);
                    assert_eq!(chemistry, reference);
                    assert_eq!(workers.units, tick * u64::from(w * h * n * n));
                }
            }
        }
    }
}

#[test]
fn regional_fields_grid_rejects_misaligned_world_and_stale_tile() {
    let (mut world, mut chemistry) = example(15, 9, 4, Boundary::Walled);
    for (side, partitions) in [(3, 8), (5, 25), (7, 49), (2, 4), (0, 17)] {
        let mut workers = Workers {
            side,
            ..Workers::new(partitions)
        };
        assert!(step(&mut chemistry, &mut world, 3, &mut workers).is_err());
        assert_eq!(workers.field_calls, 0);
    }
    let layers = regions::layers(&chemistry, &world).unwrap();
    let strength = chemistry.config().advection_strength;
    let tiles = bands(&world, &layers, 9, 3, strength, MAX_PAYLOAD_BYTES).unwrap();
    let task = |i| pack(&world, &layers, strength, 3, &tiles, i).0.payload;
    let mut first = task(0);
    let below = task(3);
    assert_ne!(resident_band(&first), resident_band(&below));
    assert!(resident_base(&below, &execute(&first).unwrap()).is_none());
    first[HEADER_BYTES..HEADER_BYTES + 4].copy_from_slice(&1u32.to_le_bytes());
    assert!(execute(&first).is_err());
    first[HEADER_BYTES + 4..GRID_HEADER_BYTES].fill(0);
    assert!(resident_band(&first).is_none());
}

#[test]
fn regional_fields_live_simulation_matches_hash_at_every_tick_after_repartitioning() {
    let config = SimConfig {
        world: WorldConfig::new(32, 32, Fx::ONE).with_chunk_size(8),
        light_gradient_raw_per_cell: 377,
        ..SimConfig::default()
    };
    let genome = vitagene_genome::assemble("GENE Test\n    HALT\nEND\n").unwrap();
    let mut local = Simulation::new(config.clone(), &genome).unwrap();
    let mut remote = Simulation::new(config, &genome).unwrap();
    let mut fields = 0;
    for n in [1, 2, 4, 2, 3, 5, 2, 1, 4, 2, 3, 5] {
        let mut workers = Workers::new(n);
        local.step().unwrap();
        remote.step_regions(&mut workers).unwrap();
        fields += workers.field_calls;
        assert_eq!(remote.state_hash(), local.state_hash());
        assert!(remote.summary().balanced);
    }
    assert!(fields > 0);
}

#[test]
fn regional_fields_grid_live_world_matches_hash_and_balance() {
    let genome = vitagene_genome::assemble("GENE Test\n    HALT\nEND\n").unwrap();
    let config = SimConfig {
        world: WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(8),
        initial_cells: 1,
        light_gradient_raw_per_cell: 377,
        ..SimConfig::default()
    };
    let mut local = Simulation::new(config.clone(), &genome).unwrap();
    let mut remote = Simulation::new(config, &genome).unwrap();
    for side in [3u8, 5, 7] {
        local.expand_ring(side - 2).unwrap();
        remote.expand_ring(side - 2).unwrap();
        if side == 3 {
            assert_eq!(
                remote.world().get_field(FieldChannel::Nutrients, 24, 15),
                Fx::ZERO
            );
        }
        let mut workers = Workers {
            side,
            ..Workers::new(side * side)
        };
        for _ in 0..6 {
            local.step().unwrap();
            remote.step_regions(&mut workers).unwrap();
            assert_eq!(remote.state_hash(), local.state_hash());
            assert!(remote.summary().balanced);
        }
        assert!(workers.field_calls > 0);
        if side == 3 {
            // Nutrients diffuse out of the translated centre across both axes.
            for (x, y) in [(24, 15), (15, 24), (24, 32), (32, 24)] {
                assert!(
                    remote
                        .world()
                        .get_field(FieldChannel::Nutrients, x, y)
                        .is_positive()
                );
            }
        }
    }
}

#[test]
fn regional_fields_resident_bands_hold_outputs_until_next_tick_and_seam_delta() {
    let tick = 3;
    let next_tick = 6;
    let limit = 3400;
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for advection in [false, true] {
            for (side, partitions, width, height) in [(0, 2, 23, 5), (3, 9, 15, 12)] {
                let (world, mut chemistry) = example(width, height, 4, boundary);
                if !advection {
                    let config = chemistry.config().with_advection_strength(Fx::ZERO);
                    chemistry.set_config(config).unwrap();
                }
                let strength = chemistry.config().advection_strength;
                let current = regions::layers(&chemistry, &world).unwrap();
                let before = bands(&world, &current, partitions, side, strength, limit).unwrap();
                assert!(before.len() > partitions as usize);
                let mut reference = world.clone();
                chemistry.step(&mut reference).unwrap();
                let next = regions::layers(&chemistry, &reference).unwrap();
                let after = bands(&reference, &next, partitions, side, strength, limit).unwrap();
                for (i, band) in before.iter().enumerate() {
                    let request = pack(&world, &current, strength, tick, &before, i).0.payload;
                    let reply = execute(&request).unwrap();
                    let mut image = resident_base(&request, &reply).unwrap();
                    let key = band.y * width + band.x;
                    assert_eq!(resident_band(&request), Some(key));
                    assert_eq!(resident_band(&image), Some(key));
                    // Independent local solver, old header, old flow and seam values.
                    let expected = pack(&world, &next, strength, tick, &before, i).0.payload;
                    assert_eq!(image, expected);
                    assert_ne!(image, request);

                    let full = pack(&reference, &next, strength, next_tick, &after, i)
                        .0
                        .payload;
                    let shape = layout(&request).unwrap();
                    image[MAGIC.len()..MAGIC.len() + 8].copy_from_slice(&next_tick.to_le_bytes());
                    for layer in 0..shape.count {
                        let start = shape.layers_start() + layer * shape.layer_bytes() + RATE_BYTES;
                        let seams = start..start + 2 * FLUX_BYTES * shape.face_count();
                        image[seams.clone()].copy_from_slice(&full[seams]);
                    }
                    assert_eq!(image, full);
                    assert_eq!(execute(&image).unwrap(), execute(&full).unwrap());
                }
            }
        }
    }
}

#[test]
fn regional_fields_resident_images_reject_malformed_or_mismatched_data() {
    let (world, chemistry) = example(8, 3, 2, Boundary::Toroidal);
    let layers = regions::layers(&chemistry, &world).unwrap();
    let strength = chemistry.config().advection_strength;
    let strips = bands(&world, &layers, 2, 0, strength, MAX_PAYLOAD_BYTES).unwrap();
    let request = pack(&world, &layers, strength, 3, &strips, 0).0.payload;
    let reply = execute(&request).unwrap();
    for length in [0, 1, HEADER_BYTES - 1, request.len() - 1] {
        assert!(resident_band(&request[..length]).is_none());
        assert!(resident_base(&request[..length], &reply).is_none());
    }
    for length in [0, 1, reply.len() - 1] {
        assert!(resident_base(&request, &reply[..length]).is_none());
    }
    for (tick, index) in [(6, 0), (3, 1)] {
        let other = pack(&world, &layers, strength, tick, &strips, index)
            .0
            .payload;
        assert!(resident_base(&other, &reply).is_none());
    }
    let mut damaged = reply.clone();
    damaged[8] ^= 1;
    assert!(resident_base(&request, &damaged).is_none());
    // A correctly retagged payload still has to balance every channel.
    let end = damaged.len() - blake3::OUT_LEN;
    let checksum = tag(blake3::hash(&request), &damaged[..end]);
    damaged[end..].copy_from_slice(checksum.as_bytes());
    assert!(resident_base(&request, &damaged).is_none());
    for offset in [
        0,
        HEADER_BYTES - 4,
        layout(&request).unwrap().layers_start(),
    ] {
        let mut malformed = request.clone();
        malformed[offset..offset + 4].fill(0xff);
        assert!(resident_band(&malformed).is_none());
        assert!(resident_base(&malformed, &reply).is_none());
    }
}

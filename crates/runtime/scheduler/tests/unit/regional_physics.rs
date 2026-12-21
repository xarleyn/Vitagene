use super::*;
use vitagene_physics::{PHYSICS_SOLVER_VERSION, PHYSICS_SOLVER_VERSION_V2};
use vitagene_world::WorldConfig;

#[derive(Default)]
struct Pool {
    side: u8,
    partitions: u8,
    fail_call: Option<usize>,
    loads: Vec<Vec<u64>>,
}

impl RegionExecutor for Pool {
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
        assert_eq!(tasks.len(), usize::from(self.partitions));
        if phase == RegionPhase::Physics {
            self.loads.push(tasks.iter().map(|t| t.units).collect());
        }
        let mut replies = tasks
            .into_iter()
            .enumerate()
            .map(|(i, task)| crate::regions::execute(phase, tick, i as u8, task))
            .collect::<Result<Vec<_>, _>>()?;
        if phase == RegionPhase::Physics && self.fail_call == Some(self.loads.len()) {
            // Correct outer framing, truncated final record of the final region.
            replies.last_mut().unwrap().pop();
        }
        Ok(replies)
    }
}

fn fixture(boundary: Boundary) -> (World, Vec<PhysicsBody>, BondStore) {
    let mut world = World::new(WorldConfig::new(13, 12, Fx::ONE).with_boundary(boundary)).unwrap();
    world.fill_flow(Vec2::new(Fx::from_ratio(1, 3), Fx::from_ratio(-2, 5)));
    world.set_flow(6, 5, Vec2::new(Fx::from_ratio(-7, 9), Fx::ONE));
    let mut bodies = [
        (1, 1, 2),
        (2, 47, 2), // Short last strip on a 13-wide torus.
        (3, 5, 9),
        (4, 43, 9), // Long bond well outside the contact halo.
        (5, 23, 3),
        (6, 30, 3), // Sustained overstretch and contact on break.
        (7, 25, 5),
        (8, 29, 5), // Immediate rupture and contact on break.
        (9, 7, 6),
        (10, 10, 6), // Dead endpoint.
        (11, 25, 7),
        (12, 27, 7),
        (13, 26, 7),
        (14, 26, 7), // Coincident discs.
    ]
    .into_iter()
    .map(|(id, x, y)| {
        let mut body = PhysicsBody::new(
            CellId(id),
            Vec2::new(Fx::from_ratio(x, 4), Fx::from_int(y)),
            Fx::ONE,
            Fx::from_int(2),
        );
        body.vel = Vec2::new(
            Fx::from_ratio(id as i64 - 7, 3),
            Fx::from_ratio(7 - id as i64, 5),
        );
        body.remainders = PhysicsRemainders {
            pos_x: 57,
            pos_y: 1,
            vel_x: 2,
            vel_y: 41,
        };
        body.alive = id != 10;
        body
    })
    .collect::<Vec<_>>();
    // The local solver accepts arbitrary input order.
    bodies.reverse();
    let mut bonds = BondStore::new();
    for (id, a, b, rest, strain_ticks) in [
        (3, 3, 4, Fx::from_int(6), 1),
        (2, 5, 6, Fx::ONE, 2),
        (1, 7, 8, Fx::from_ratio(1, 4), 0),
        (4, 9, 10, Fx::ONE, 0),
        (5, 11, 12, Fx::ONE, 0),
        (6, 13, 99, Fx::ONE, 0),
    ] {
        bonds
            .insert(Bond {
                bond_id: BondId(id),
                cell_a: CellId(a),
                cell_b: CellId(b),
                slot_a: 0,
                slot_b: 0,
                stiffness: Fx::from_int(24),
                damping: Fx::from_int(4),
                rest_length: rest,
                strain_ticks,
            })
            .unwrap();
    }
    (world, bodies, bonds)
}

#[test]
fn square_grid_finds_diagonal_contacts_and_torus_corners() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for side in [3u8, 5, 7] {
            let size = u32::from(side) * 8;
            let world =
                World::new(WorldConfig::new(size, size, Fx::ONE).with_boundary(boundary)).unwrap();
            let mut bodies = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    for d in [1, 31] {
                        bodies.push(PhysicsBody::new(
                            CellId(bodies.len() as u64 + 1),
                            Vec2::new(
                                Fx::from_ratio(i64::from(x) * 32 + d, 4),
                                Fx::from_ratio(i64::from(y) * 32 + d, 4),
                            ),
                            Fx::ONE,
                            Fx::ONE,
                        ));
                    }
                }
            }
            let mut local = bodies.clone();
            let mut pool = Pool {
                partitions: side * side,
                side,
                ..Default::default()
            };
            let config = PhysicsConfig {
                solver_version: PHYSICS_SOLVER_VERSION_V2,
                ..Default::default()
            };
            let expected =
                step_physics_with_flow(&world, &mut local, &mut BondStore::new(), &config, Tick(1))
                    .unwrap();
            let report = step(
                &world,
                &mut bodies,
                &mut BondStore::new(),
                &config,
                Tick(1),
                &mut pool,
            )
            .unwrap();
            assert!(report.contact_pairs > 0);
            assert_eq!(report, expected);
            assert_eq!(bodies, local);
            assert!(pool.loads[0].iter().all(|n| *n == 2));
        }
    }
}

#[test]
fn region_boundaries_preserve_contacts_ruptures_heat_carries_and_saturated_forces() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        for solver_version in [PHYSICS_SOLVER_VERSION, PHYSICS_SOLVER_VERSION_V2] {
            let (world, mut expected, mut expected_bonds) = fixture(boundary);
            let mut actual = expected.clone();
            let mut actual_bonds = expected_bonds.clone();
            let mut pool = Pool::default();
            let config = PhysicsConfig {
                solver_version,
                contact_stiffness: Fx::MAX,
                ..PhysicsConfig::default()
            };
            for tick in 1..=16 {
                pool.partitions = [2, 3, 16, 1][(tick - 1) % 4];
                let expected_report = step_physics_with_flow(
                    &world,
                    &mut expected,
                    &mut expected_bonds,
                    &config,
                    Tick(tick as u64),
                )
                .unwrap();
                let report = step(
                    &world,
                    &mut actual,
                    &mut actual_bonds,
                    &config,
                    Tick(tick as u64),
                    &mut pool,
                )
                .unwrap();
                if tick == 1 {
                    assert!(report.contact_pairs > 1 && report.active_bonds >= 2);
                    assert_eq!(
                        report
                            .ruptured_bonds
                            .iter()
                            .map(|r| r.cause)
                            .collect::<Vec<_>>(),
                        [
                            BondBreakCause::Rupture,
                            BondBreakCause::Overstrain,
                            BondBreakCause::Death,
                            BondBreakCause::Death
                        ]
                    );
                    assert!(report.drag_heat > Fx::ZERO && report.contact_heat > Fx::ZERO);
                }
                assert_eq!(report, expected_report);
                assert_eq!(actual_bonds, expected_bonds);
                assert_eq!(actual, expected);
                assert_eq!(pool.loads[2 * tick - 2], pool.loads[2 * tick - 1]);
                assert_eq!(
                    pool.loads.last().unwrap().iter().sum::<u64>(),
                    u64::from(report.alive_count)
                );
            }
        }
    }
}

#[test]
fn a_failed_region_leaves_positions_velocities_and_bonds_untouched() {
    for call in [1, 2] {
        let (world, mut bodies, mut bonds) = fixture(Boundary::Toroidal);
        let original = (bodies.clone(), bonds.clone());
        let mut pool = Pool {
            partitions: 3,
            fail_call: Some(call),
            ..Pool::default()
        };
        assert!(
            step(
                &world,
                &mut bodies,
                &mut bonds,
                &PhysicsConfig::default(),
                Tick(1),
                &mut pool
            )
            .is_err()
        );
        assert_eq!((bodies, bonds), original);
    }
}

#[test]
fn wide_discs_and_sparse_contact_grids_keep_the_selected_solver_version() {
    // Both pairs were historically skipped by solver 1, for different
    // reasons. A regional worker must use the global grid and radius bound.
    for (side, radius, far) in [
        (30_000, 22_000, 30_000), // Diagonal longer than one signed Q16.16 axis.
        (8_196, 1, 1),            // Grid over the legacy dense allocation cap.
    ] {
        let extent = Fx::from_int(side);
        let world = World::new(
            WorldConfig::new(1, 1, extent)
                .with_spatial_cell_size(extent)
                .with_boundary(Boundary::Walled),
        )
        .unwrap();
        let body = |id, axis| {
            PhysicsBody::new(
                CellId(id),
                Vec2::new(Fx::from_int(axis), Fx::from_int(axis)),
                Fx::from_int(radius),
                Fx::ONE,
            )
        };
        for solver_version in [PHYSICS_SOLVER_VERSION, PHYSICS_SOLVER_VERSION_V2] {
            let config = PhysicsConfig {
                solver_version,
                ..PhysicsConfig::default()
            };
            let mut reference = [body(1, 0), body(2, far)];
            let mut actual = reference;
            let expected = step_physics_with_flow(
                &world,
                &mut reference,
                &mut BondStore::new(),
                &config,
                Tick(1),
            )
            .unwrap();
            let mut pool = Pool {
                partitions: 5,
                ..Pool::default()
            };
            let report = step(
                &world,
                &mut actual,
                &mut BondStore::new(),
                &config,
                Tick(1),
                &mut pool,
            )
            .unwrap();
            assert_eq!(
                report.contact_pairs,
                u32::from(solver_version == PHYSICS_SOLVER_VERSION_V2)
            );
            assert_eq!(report, expected);
            assert_eq!(actual, reference);
        }
    }
}

#[test]
fn thin_strips_include_only_local_samples_and_torus_neighbors() {
    let (world, bodies, _) = fixture(Boundary::Toroidal);
    let config = PhysicsConfig::default();
    let plan = Plan::new(&world, &bodies, &config, Tick(1), 16, 0).unwrap();
    let first = &plan.groups[0];
    assert!(first.samples.contains_key(&CellId(1)));
    assert!(first.samples.contains_key(&CellId(2)));
    assert!(!first.samples.contains_key(&CellId(13)));
    assert!(first.samples.len() < plan.live.len());
    let task = plan.pair_task(0, &bodies).unwrap();
    for n in 0..task.payload.len() {
        assert!(execute(&task.payload[..n]).is_err());
    }
}

#[test]
fn regional_scheduler_matches_every_snapshot_and_recovers_from_a_bad_motion_reply() {
    let mut reference = crate::sim::execution_plan_tests::genesis();
    let mut actual = crate::sim::execution_plan_tests::genesis();
    let mut pool = Pool {
        partitions: 3,
        ..Pool::default()
    };
    for _ in 0..18 {
        reference.step().unwrap();
        actual.step_regions(&mut pool).unwrap();
        assert_eq!(actual.state_hash(), reference.state_hash());
        assert_eq!(
            actual
                .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                .unwrap(),
            reference
                .to_snapshot_v2_complete(crate::HOST_WORLD_ID)
                .unwrap()
        );
    }
    assert_eq!(pool.loads.len(), 36);
    pool.fail_call = Some(38);
    assert!(actual.step_regions(&mut pool).is_err());
    assert_eq!(actual.state_hash(), reference.state_hash());
}

#[test]
fn resident_motion_keeps_body_order_and_replaces_exact_velocity_and_carries() {
    let (world, mut bodies, _) = fixture(Boundary::Toroidal);
    let config = PhysicsConfig::default();
    let plan = Plan::new(&world, &bodies, &config, Tick(7), 2, 0).unwrap();
    let forces = vec![Vec2::new(Fx::ONE, Fx::from_ratio(-5, 3)); bodies.len()];
    for (worker, group) in plan.groups.iter().enumerate() {
        let request = plan.motion_task(worker, &bodies, &forces).unwrap().payload;
        let reply = execute(&request).unwrap();
        let base = resident_base(&request, &reply).unwrap();
        for &idx in &group.owned {
            motion(&mut bodies[idx], plan.flows[idx], forces[idx], &config).unwrap();
        }
        assert_eq!(
            base,
            plan.motion_task(worker, &bodies, &forces).unwrap().payload
        );
        assert_ne!(base, request);
        assert!(execute(&base).is_ok());
        assert!(resident_base(&base, &reply).is_none());
        for n in 0..reply.len() {
            assert!(resident_base(&request, &reply[..n]).is_none());
        }
        let mut foreign = reply;
        foreign[blake3::OUT_LEN] ^= 1;
        assert!(resident_base(&request, &foreign).is_none());
    }
}

#[test]
fn resident_pairs_drop_ruptures_and_carry_sustained_strain() {
    let (world, bodies, mut bonds) = fixture(Boundary::Toroidal);
    let config = PhysicsConfig::default();
    let mut plan = Plan::new(&world, &bodies, &config, Tick(7), 1, 0).unwrap();
    // Keep an overstrained bond alive for another step.
    bonds.get_mut(BondId(2)).unwrap().strain_ticks = 0;
    plan.groups[0].bonds = bonds
        .iter()
        .filter(|(_, bond)| {
            plan.live.contains_key(&bond.cell_a) && plan.live.contains_key(&bond.cell_b)
        })
        .map(|(_, b)| *b)
        .collect();
    let request = plan.pair_task(0, &bodies).unwrap().payload;
    let reply = execute(&request).unwrap();
    let base = resident_base(&request, &reply).unwrap();
    step_physics_with_flow(&world, &mut bodies.clone(), &mut bonds, &config, Tick(7)).unwrap();
    assert_eq!(bonds.get(BondId(2)).unwrap().strain_ticks, 1);
    assert!(bonds.get(BondId(1)).is_none());
    plan.groups[0].bonds = bonds.iter().map(|(_, bond)| *bond).collect();
    assert_eq!(base, plan.pair_task(0, &bodies).unwrap().payload);
    assert!(execute(&base).is_ok());
    for n in 0..reply.len() {
        assert!(resident_base(&request, &reply[..n]).is_none());
    }
    plan.groups[0].bonds.clear();
    let no_bonds = plan.pair_task(0, &bodies).unwrap().payload;
    assert!(resident_base(&no_bonds, &execute(&no_bonds).unwrap()).is_none());
}

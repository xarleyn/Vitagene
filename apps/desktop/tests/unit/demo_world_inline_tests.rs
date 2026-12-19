use super::*;

#[test]
fn demo_world_emits_valid_deterministic_sim_frames() {
    let a = DemoWorld::new(2500);
    let b = DemoWorld::new(2500);
    assert_eq!(a.cell_count(), 2500);
    assert_eq!(a.bond_count(), b.bond_count());
    assert!(a.bond_count() > 100, "demo should include visible bonds");

    let frame_a = a.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    let frame_b = b.build_frame(1, 0, 0, SimState::Paused, 1, 1);
    assert_eq!(frame_a, frame_b);
    frame_a
        .validate()
        .expect("demo frame must satisfy protocol v1");

    assert_eq!(frame_a.world_id, DEMO_WORLD_ID);
    assert_eq!(frame_a.branch_id, DEMO_BRANCH_ID);
    assert_eq!(frame_a.world_epoch, DEMO_WORLD_EPOCH);
    assert_eq!(frame_a.frame_kind, FrameKindV1::Full);
    assert!(frame_a.base_frame_id.is_none());
    assert_eq!(frame_a.summary.cell_count as usize, 2500);
    assert_eq!(frame_a.summary.bond_count as usize, a.bond_count());
    assert_eq!(frame_a.cells.len(), 2500);
    assert_eq!(frame_a.bonds.len(), a.bond_count());
    assert!(frame_a.field_tiles.is_empty());

    // Strictly sorted IDs and canonical bond endpoints.
    assert!(
        frame_a
            .cells
            .windows(2)
            .all(|w| w[0].cell_id < w[1].cell_id)
    );
    assert!(
        frame_a
            .bonds
            .windows(2)
            .all(|w| w[0].bond_id < w[1].bond_id)
    );
    let ids: std::collections::HashSet<u64> =
        frame_a.cells.iter().map(|cell| cell.cell_id).collect();
    for bond in &frame_a.bonds {
        assert!(bond.cell_a_id < bond.cell_b_id);
        assert!(ids.contains(&bond.cell_a_id));
        assert!(ids.contains(&bond.cell_b_id));
        assert!(bond.rest_length_q16_16 >= 0);
    }

    for cell in &frame_a.cells {
        let x = vitagene_render::fixed_to_f32(cell.x_q16_16);
        let y = vitagene_render::fixed_to_f32(cell.y_q16_16);
        let radius = vitagene_render::fixed_to_f32(cell.radius_q16_16);
        let energy = vitagene_render::fixed_to_f32(cell.energy_q16_16);
        assert!(x.abs() < 800.0 && y.abs() < 500.0);
        assert!(radius > 0.5);
        assert!((0.0..=1.0).contains(&energy));
        assert!(cell.radius_q16_16 >= 0);
        assert!(cell.render_id == cell.cell_id);
    }
}

#[test]
fn demo_frames_change_with_tick_and_expose_velocity() {
    let world = DemoWorld::new(400);
    let f0 = world.build_frame(1, 0, 0, SimState::Running, 1, 1);
    let f30 = world.build_frame(2, 30, 30, SimState::Running, 1, 1);
    f30.validate().unwrap();
    assert_ne!(f0.cells, f30.cells);
    assert_eq!(f30.tick, 30);
    assert_eq!(f30.revision, 30);
    // 30 synthetic ticks at 30 Hz = 1 second.
    assert!((f30.summary.sim_time_q32_32 - (1_i64 << 32)).abs() <= 1);
    assert!(
        f0.cells
            .iter()
            .any(|cell| cell.vx_q16_16 != 0 || cell.vy_q16_16 != 0),
        "synthetic drift must expose non-zero velocity"
    );

    // Summary envelope echoes state and speed; speed does not alter geometry.
    let running = world.build_frame(3, 30, 30, SimState::Running, 4, 1);
    running.validate().unwrap();
    assert_eq!(running.summary.state, SimState::Running);
    assert_eq!(running.summary.speed_numerator, 4);
    assert_eq!(running.summary.speed_denominator, 1);
    assert_eq!(running.cells, f30.cells);
}

#[test]
fn density_presets_build_expected_sizes() {
    for count in DENSITY_PRESETS {
        let world = DemoWorld::new(count);
        let frame = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
        frame.validate().unwrap();
        assert_eq!(frame.cells.len(), count);
        assert_eq!(frame.summary.cell_count as usize, count);
        assert!(world.bond_count() > 0);
        // Cell ids are sequential from 1.
        for (index, cell) in frame.cells.iter().enumerate() {
            assert_eq!(cell.cell_id, index as u64 + 1);
        }
    }
}

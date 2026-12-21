//! The metabolic window sees the pre-action light field but live matter pools.
use super::*;
use vitagene_world::WorldConfig;

const PHOTO: ActionIntent = ActionIntent::Convert {
    from: 0,
    to: 1,
    amount: Fx::ONE_RAW,
};

fn queue(sim: &mut Simulation, id: CellId, intents: &[ActionIntent]) {
    let requests = intents
        .iter()
        .enumerate()
        .map(|(ordinal, &intent)| ActionEnvelope::new(sim.tick, id, ordinal as u16, intent));
    sim.pending_metabolic.insert(id, requests.collect());
}

#[test]
fn metabolic_queue_keeps_priority_ties_and_first_amount_across_missing_ids() {
    let config = SimConfig {
        initial_cells: 5,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        nutrients_uniform_raw: Fx::ONE_RAW,
        light_uniform_raw: Fx::ONE_RAW,
        ..SimConfig::default()
    };
    let passive = assemble("GENE Wait\n HALT\nEND\n").unwrap();
    let positions = [Vec2::from_ints(2, 2); 5];
    let mut sim = Simulation::new_with_founders_at(config, &[passive], Some(&positions)).unwrap();
    sim.kill_cell(CellId(2), DeathCause::UserCommand).unwrap();
    sim.tick = Tick(6);
    let absorb = |amount| ActionIntent::Absorb { channel: 0, amount };
    // One missing ID before, inside and after the live range. Cell 5 is idle.
    for id in [0, 2, 6] {
        queue(&mut sim, CellId(id), &[absorb(Fx::ONE_RAW)]);
    }
    // The highest priority in cell 3's queue is not the first entry.
    // ABSORB wins over cell 1's CONVERT despite the smaller converter ID.
    // Cell 3 has no fuel to burn. Its first absorption leaves half for cell 4.
    queue(&mut sim, CellId(1), &[PHOTO]);
    let burn = ActionIntent::Convert {
        from: 1,
        to: 0,
        amount: Fx::ONE_RAW,
    };
    queue(
        &mut sim,
        CellId(3),
        &[burn, absorb(Fx::HALF.raw()), absorb(Fx::ONE_RAW)],
    );
    queue(&mut sim, CellId(4), &[absorb(Fx::ONE_RAW)]);
    sim.metabolism_phase().unwrap();
    assert!(sim.pending_metabolic.is_empty());
    assert_eq!(sim.counters.metabolic_applied, 2);
    assert_eq!(sim.counters.metabolic_rejected, 2);
    assert_eq!(sim.counters.metabolic_deduplicated, 1);
    assert_eq!(sim.world.get_field(FieldChannel::Nutrients, 2, 2), Fx::ZERO);
    for id in [CellId(3), CellId(4)] {
        assert_eq!(sim.cells.get(id).unwrap().n_raw, Fx::HALF.raw());
    }
    assert_eq!(
        sim.cells.get(CellId(5)).unwrap().light_accumulator_raw,
        Fx::ONE_RAW
    );
    assert!(sim.audit().balanced);
}

#[test]
fn metabolic_queue_uniform_and_local_sampling_match_through_cold_and_hot_ticks() {
    let config = SimConfig {
        initial_cells: 2,
        world: WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(4),
        ..SimConfig::default()
    };
    let passive = assemble("GENE Wait\n HALT\nEND\n").unwrap();
    // The first sample interpolates across the torus seam.
    let positions = [
        Vec2::new(Fx::from_ratio(1, 4), Fx::from_int(2)),
        Vec2::from_ints(4, 4),
    ];
    let make = || {
        Simulation::new_with_founders_at(
            config.clone(),
            std::slice::from_ref(&passive),
            Some(&positions),
        )
        .unwrap()
    };
    let (mut uniform, mut local) = (make(), make());
    // 64 samples for two cells. An edit outside both bilinear neighborhoods
    // forces local sampling without changing the inputs visible to either cell.
    for (step, temp) in [Fx::ZERO, -Fx::ONE, -Fx::ONE, Fx::HALF, Fx::ZERO]
        .into_iter()
        .enumerate()
    {
        let light = if step == 0 { Fx::HALF } else { Fx::ONE };
        for sim in [&mut uniform, &mut local] {
            sim.tick = Tick(6 * (step as u64 + 1));
            sim.world.fill_field(FieldChannel::Light, light);
            sim.world.fill_field(FieldChannel::Temperature, temp);
            for id in [CellId(1), CellId(2)] {
                queue(sim, id, &[PHOTO]);
            }
        }
        for (channel, value) in [
            (FieldChannel::Light, light),
            (FieldChannel::Temperature, temp),
        ] {
            local.world.set_field(channel, 7, 7, value - Fx::HALF);
            assert_eq!(local.uniform_field_raw(channel), None);
            assert_eq!(uniform.uniform_field_raw(channel), Some(value.raw()));
        }
        uniform.metabolism_phase().unwrap();
        local.metabolism_phase().unwrap();
        local.world.set_field(FieldChannel::Light, 7, 7, light);
        local.world.set_field(FieldChannel::Temperature, 7, 7, temp);
        assert_eq!(uniform.counters, local.counters);
        assert_eq!(uniform.career_snapshot(), local.career_snapshot());
        assert_eq!(uniform.state_hash(), local.state_hash());
        assert!(uniform.audit().balanced && local.audit().balanced);
    }
    assert!(uniform.counters.metabolic_temperature_deferred > 0);
    assert!(uniform.counters.metabolic_applied > 0);
    uniform
        .kill_cell(CellId(2), DeathCause::UserCommand)
        .unwrap();
    assert_eq!(uniform.uniform_field_raw(FieldChannel::Light), None);
}

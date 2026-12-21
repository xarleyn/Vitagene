use super::*;
use crate::{G0_PHOTOTROPH_ASM, HOST_WORLD_ID, SimConfig};
use vitagene_genome::assemble;

fn world() -> Simulation {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        ..SimConfig::default()
    };
    config.offspring.mutation_enabled = true;
    config.offspring.mutation_rate_ppm = 1_000_000;
    Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap()
}

fn edit() -> Option<(GenomeId, GenomeId)> {
    Some((GenomeId(1), GenomeId(2)))
}

#[test]
fn same_code_does_not_merge_independent_births_and_new_mutations_keep_real_ancestors() {
    let sim = world();
    let mut c = Chronicle::new(&sim);
    c.birth(&sim, 1, 1, 3, edit());
    c.birth(&sim, 1, 2, 4, edit());
    c.finish(1, 4);
    c.birth(&sim, 2, 3, 5, edit());
    c.birth(&sim, 2, 3, 6, None);
    c.death(3);
    c.death(1);
    c.death(2);
    c.finish(2, 3);
    let r = c.report();
    let m = &r.stories[0];
    assert_eq!(
        (
            m.founder,
            m.living,
            m.peak,
            m.peak_tick,
            m.descendants,
            m.majority_tick
        ),
        (3, 2, 2, 2, 2, Some(2))
    );
    assert_eq!(r.stories.iter().find(|f| f.founder == 4).unwrap().living, 1);
    c.death(5);
    c.finish(3, 2);
    c.birth(&sim, 4, 4, 7, edit());
    c.death(6);
    c.finish(4, 2);
    let r = c.report();
    assert_eq!(r.archived, 2);
    assert_eq!(
        r.stories
            .iter()
            .find(|f| f.founder == 3)
            .unwrap()
            .extinct_tick,
        Some(4)
    );
    assert_eq!(r.stories.iter().find(|f| f.founder == 7).unwrap().living, 1);
}

#[test]
fn program_difference_identifies_the_actual_move_and_its_promoter() {
    let a = "GENE Reserve WHEN ALL LIGHT < 0.1\n CONVERT R0, ENERGY, NUTRIENTS\nEND\nGENE Spread WHEN ALL BIOMASS >= 16 AND ENERGY >= 1280\n REPLICATE\n DIVIDE\nEND\n";
    let b = a
        .replace(" REPLICATE\n", "")
        .replace(" CONVERT", " REPLICATE\n CONVERT");
    let before = assemble(a).unwrap();
    let after = assemble(&b).unwrap();
    let ProgramChange::Moved { command, from, to } = program_change(&before, &after) else {
        panic!("expected a cross-gene move")
    };
    assert_eq!(command, "REPLICATE");
    assert!(from.contains("Spread") && from.contains("ENERGY >= 1280"));
    assert!(to.contains("Reserve") && to.contains("LIGHT < 0.1"));
    let regulatory = assemble(&a.replace("1280", "256")).unwrap();
    let ProgramChange::Edit { before, after, .. } = program_change(&before, &regulatory) else {
        panic!()
    };
    assert!(before.contains("1280") && after.contains("256"));
}

#[test]
fn bounded_history_reports_losses_and_reuses_only_vacant_slots() {
    let sim = world();
    let mut c = Chronicle::default();
    for i in 0..MAX_ACTIVE as u64 + 1 {
        c.birth(&sim, 1, 1, i + 2, edit());
    }
    c.finish(1, MAX_ACTIVE as u64 + 2);
    assert_eq!(c.report().skipped_births, 1);
    assert_eq!(c.report().stories.len(), MAX_STORIES);
    for i in 0..MAX_ACTIVE as u64 {
        c.death(i + 2);
    }
    c.finish(2, 2);
    let r = c.report();
    assert_eq!(r.archived, MAX_ARCHIVED);
    assert_eq!(r.forgotten_families, (MAX_ACTIVE - MAX_ARCHIVED) as u64);
    assert_eq!(r.active, 0);
    assert!(c.members.is_empty());
    c.birth(&sim, 3, 1, 500, edit());
    c.finish(3, 3);
    assert!(
        c.report()
            .stories
            .iter()
            .any(|f| f.founder == 500 && f.living == 1)
    );
}

#[test]
fn digest_in_code_only_becomes_an_observed_bite_on_real_transfer() {
    let active = assemble("GENE Feed\n DIGEST R1, R0\nEND").unwrap();
    let passive = assemble("GENE Feed\n LOAD R0, #1\nEND").unwrap();
    assert!(gained_digest(&passive, &active));
    assert!(!gained_digest(&active, &active));
    assert!(!gained_digest(&active, &passive));
    let sim = world();
    let mut c = Chronicle::new(&sim);
    c.birth(&sim, 1, 1, 2, edit());
    c.active[0].as_mut().unwrap().gained_digest = true;
    c.birth(&sim, 2, 2, 3, None);
    c.finish(2, 3);
    let mut bite = crate::GasBite {
        x: 0,
        y: 0,
        eater: vitagene_core::CellId(3),
        donor: vitagene_core::CellId(1),
        fuel_raw: 0,
        biomass_raw: 0,
        membrane_raw: 0,
    };
    c.bite(3, &bite);
    assert_eq!(c.report().stories[0].successful_bites, 0);
    bite.fuel_raw = 6;
    bite.biomass_raw = 2;
    bite.membrane_raw = 1;
    c.bite(4, &bite);
    c.bite(5, &bite);
    c.death(3);
    c.death(2);
    c.finish(5, 1);
    for i in 0..50 {
        c.birth(&sim, 6, 1, i + 4, edit());
        c.birth(&sim, 7, i + 4, i + 100, None);
    }
    c.finish(7, 101);
    let r = c.report();
    let f = r.stories.iter().find(|f| f.gained_digest).unwrap();
    assert_eq!(
        (
            f.successful_bites,
            f.transferred_raw,
            f.first_eater,
            f.first_bite_tick
        ),
        (2, 18, Some(3), Some(4))
    );
    assert_eq!(f.extinct_tick, Some(5));
}

#[test]
fn nested_mutations_stop_at_depth_limit_but_still_credit_earlier_families() {
    let sim = world();
    let mut book = Chronicle::new(&sim);
    for id in 1..=MAX_NESTING as u64 + 1 {
        book.birth(&sim, id, id, id + 1, edit());
        book.finish(id, id + 1);
    }
    let r = book.report();
    assert_eq!(r.skipped_births, 1);
    assert_eq!(r.active, MAX_NESTING);
    assert_eq!(r.stories[0].living, MAX_NESTING as u64 + 1);
    assert_eq!(r.stories[0].descendants, MAX_NESTING as u64);
}

#[test]
fn real_mutations_survive_restore_without_altering_simulation() {
    let mut sim = world();
    let mut c = Chronicle::new(&sim);
    for _ in 0..150 {
        sim.step().unwrap();
        let hash = sim.state_hash();
        c.observe(&sim);
        assert_eq!(hash, sim.state_hash());
        if c.report().active >= 2 {
            break;
        }
    }
    let before = c.report();
    assert!(before.active > 0);
    for f in &before.stories {
        let row = sim.career(vitagene_core::CellId(f.founder)).unwrap();
        assert_eq!(row.parent, Some(f.parent));
        assert_eq!(row.birth_tick, f.birth_tick);
        assert_ne!(f.parent_genome, f.genome);
        assert_ne!(f.change.as_ref(), &ProgramChange::Unavailable);
    }
    let restored =
        Simulation::from_snapshot_v2(&sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    let after = Chronicle::new(&restored).report();
    assert_eq!(before, after);
}

#[test]
fn empty_archive_after_eviction_has_an_explicit_observation_boundary() {
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            ..SimConfig::default()
        },
        "GENE Idle\n LOAD R0, #1\nEND\n",
    )
    .unwrap();
    sim.set_career_retention(0).unwrap();
    for _ in 0..10_000 {
        sim.step().unwrap();
        if sim.cells().is_empty() {
            break;
        }
    }
    assert!(sim.careers_evicted() > 0);
    let r = Chronicle::new(&sim).report();
    assert_eq!(r.since_tick, sim.tick().get());
    assert_eq!(r.lost_careers, sim.careers_evicted());
    assert!(r.stories.is_empty());
}

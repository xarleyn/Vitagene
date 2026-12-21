//! VIT-222. Measure the one-shot X response separately from the lateral escape.
use vitagene_cell::units::{Q_RAW, U_RAW, q_raw, u_raw};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{
    HOST_WORLD_ID, LightCycle, Ruleset, SimConfig, Simulation, TickCapturePlan,
};
use vitagene_world::FieldChannel;

const INK: &str = include_str!("../../../assets/genomes/defense/ink_sail.asm");
const SAIL: &str = include_str!("../../../assets/genomes/reference/g21_sail.asm");
const NEEDLE: &str = include_str!("../../../assets/genomes/reference/g19_needle.asm");
const EMBER: &str = include_str!("../../../assets/genomes/reference/g20_ember.asm");
const BOUGH: &str = include_str!("../../../assets/genomes/reference/g24_bough.asm");
const GUARD: CellId = CellId(1);
const VISITOR: CellId = CellId(2);
const PROFILES: [Ruleset; 2] = [Ruleset::Ecology, Ruleset::EcologyV4];
const CHARGE: u64 = 6;
const RELEASE: u64 = 8;
const END: u64 = 120;

#[derive(Clone, Copy)]
enum Light {
    Day,
    Sunset,
    Night,
}

fn pair(profile: Ruleset, first: &str, second: &str, gap: i32, light: Light) -> Simulation {
    let mut cfg = SimConfig::default();
    cfg.set_ruleset_profile(profile);
    cfg.world.width_cells = 32;
    cfg.world.height_cells = 32;
    cfg.initial_cells = 2;
    cfg.max_cells = 48;
    cfg.nutrients_uniform_raw = q_raw(24);
    cfg.offspring.mutation_enabled = false;
    cfg.abiotic.oxygen_uniform_raw = q_raw(4);
    cfg.abiotic.carbon_dioxide_uniform_raw = q_raw(24);
    match light {
        Light::Day => (),
        Light::Night => cfg.light_uniform_raw = 0,
        Light::Sunset => {
            cfg.light_cycle = Some(LightCycle {
                period_ticks: END,
                on_ticks: CHARGE + 1,
                on_level_raw: Fx::ONE.raw(),
                off_level_raw: 0,
            });
        }
    }
    let founders = [first, second].map(|src| assemble(src).unwrap());
    // Start at (12.5, 16.5) and offset the second founder along x.
    let positions = [0, gap].map(|d| {
        Vec2::new(
            Fx::from_ratio(25 + 2 * i64::from(d), 2),
            Fx::from_ratio(33, 2),
        )
    });
    let mut sim = Simulation::new_with_founders_at(cfg, &founders, Some(&positions)).unwrap();
    sim.set_capture_plan(TickCapturePlan {
        instruction_cells: [GUARD, VISITOR].into(),
    });
    sim
}

// LOAD uses the same VM fuel as SYNTHESIZE, EMIT, REINFORCE and MOVE.
// R15 is unused by this program, so the control keeps the branch and its cost.
const IDLE: &str = "LOAD R15, #0";

fn without_x() -> String {
    INK.replace("SYNTHESIZE 5, R0", IDLE)
        .replace("EMIT TOXINS, R0", IDLE)
}

fn step(sim: &mut Simulation) {
    sim.step().unwrap();
    assert_eq!(sim.counters().vm_faults, 0);
    for entry in &sim.tick_capture().entries {
        assert!(
            entry.budget_after > 0,
            "instruction limit reached at tick {}",
            entry.tick
        );
    }
}

#[test]
fn charge_and_release_are_paid_before_the_escape_even_at_sunset() {
    for profile in PROFILES {
        for light in [Light::Day, Light::Sunset] {
            let mut ink = pair(profile, INK, EMBER, 4, light);
            let mut control = pair(profile, &without_x(), EMBER, 4, light);
            for tick in 1..=RELEASE {
                step(&mut ink);
                step(&mut control);
                let sail = ink.cells().get(GUARD).unwrap();
                let plain = control.cells().get(GUARD).unwrap();
                let charged = (CHARGE..RELEASE).contains(&tick);
                assert_eq!(sail.x_raw, if charged { q_raw(1) } else { 0 });
                if tick == CHARGE {
                    assert_eq!(plain.f_raw - sail.f_raw, q_raw(1));
                    assert_eq!(plain.energy_raw - sail.energy_raw, u_raw(8));
                }
                if tick < RELEASE {
                    assert_eq!(ink.counters().toxin_excretions, 0);
                } else {
                    assert_eq!(plain.energy_raw - sail.energy_raw, u_raw(8 + 3));
                    assert_eq!(sail.position, plain.position);
                    assert!(sail.position.y > Fx::from_int(24));
                }
            }
            let [release] = ink.tick_capture().excretions.as_slice() else {
                panic!("expected exactly one successful release");
            };
            assert_eq!(release.cell_id, GUARD);
            assert_eq!(release.amount_raw, q_raw(1));
            assert_eq!(release.energy_spent_raw, 3 * U_RAW);
            assert_eq!(ink.counters().reinforce_energy_spent_raw, 4 * U_RAW);
            assert_eq!(ink.world().get_field(FieldChannel::Toxins, 12, 16), Fx::ONE);
            assert_eq!(control.world().field_total_raw(FieldChannel::Toxins), 0);
            let mut restored =
                Simulation::from_snapshot_v2(&ink.to_snapshot_v2(HOST_WORLD_ID).unwrap()).unwrap();
            for _ in RELEASE..END {
                step(&mut ink);
                restored.step().unwrap();
            }
            assert_eq!(ink.state_hash(), restored.state_hash());
            assert!(ink.audit().balanced);
        }
    }
}

#[test]
fn night_start_cannot_emit_and_a_kin_contact_keeps_the_charge() {
    for profile in PROFILES {
        let mut night = pair(profile, INK, EMBER, 4, Light::Night);
        let mut kin = pair(profile, INK, BOUGH, 4, Light::Day);
        for tick in 1..=RELEASE {
            step(&mut night);
            step(&mut kin);
            assert_eq!(night.cells().get(GUARD).unwrap().x_raw, 0);
            if tick >= CHARGE {
                assert_eq!(kin.cells().get(GUARD).unwrap().x_raw, q_raw(1));
            }
        }
        assert_eq!(night.counters().reinforces, 1);
        assert!(night.cells().get(GUARD).unwrap().position.y > Fx::from_int(24));
        assert_eq!(kin.counters().reinforces, 0);
        for _ in RELEASE..END {
            step(&mut night);
            if let Some(sail) = night.cells().get(GUARD) {
                assert_eq!(sail.x_raw, 0);
            }
        }
        for sim in [night, kin] {
            assert_eq!(sim.counters().toxin_excretions, 0);
            assert_eq!(sim.world().field_total_raw(FieldChannel::Toxins), 0);
            assert!(sim.audit().balanced);
        }
    }
}

struct Outcome {
    sim: Simulation,
    hunter_damage: i64,
    release: Option<u64>,
}

fn chase(profile: Ruleset, sail: &str, hunter: &str, gap: i32) -> Outcome {
    let mut sim = pair(profile, sail, hunter, gap, Light::Day);
    let gases = sim.gas_inventory().map(|g| g.closed_sums());
    let mut hunter_damage = 0;
    let mut release = None;
    for tick in 1..=END {
        step(&mut sim);
        for event in &sim.tick_capture().excretions {
            if event.cell_id == GUARD {
                assert!(release.replace(tick).is_none());
            }
        }
        for hit in &sim.tick_capture().toxin_damage {
            if hit.cell_id == VISITOR {
                hunter_damage += i64::from(hit.applied_raw);
            }
        }
    }
    assert!(sim.audit().balanced);
    assert_eq!(sim.gas_inventory().map(|g| g.closed_sums()), gases);
    Outcome {
        sim,
        hunter_damage,
        release,
    }
}

#[test]
fn separate_cloud_repair_cost_from_escape_survival() {
    let cloud_only = INK
        .replace("REINFORCE R0", IDLE)
        .replace("MOVE R2, R6", IDLE);
    for profile in PROFILES {
        // Choose approaches that cross the cloud. A hunter that misses it pays nothing.
        for (hunter, gap, release, repairs) in [(NEEDLE, 3, RELEASE, 5), (EMBER, 8, 52, 2)] {
            let ink = chase(profile, INK, hunter, gap);
            let dry = chase(profile, &without_x(), hunter, gap);
            assert_eq!(ink.release, Some(release));
            assert_eq!(dry.release, None);
            assert!(ink.sim.cells().get(GUARD).is_some());
            assert!(dry.sim.cells().get(GUARD).is_some());
            assert!(ink.hunter_damage > 0);
            assert_eq!(dry.hunter_damage, 0);
            let charged = ink.sim.career(VISITOR).unwrap();
            let plain = dry.sim.career(VISITOR).unwrap();
            assert_eq!(charged.counts.repairs, repairs);
            assert!(charged.counts.repair_raw > 0);
            assert_eq!(plain.counts.repairs, 0);
            assert_eq!(plain.counts.repair_raw, 0);
            assert_eq!(charged.counts.prey_energy_raw, 0);
            assert_eq!(ink.sim.world().field_total_raw(FieldChannel::Toxins), Q_RAW);
            for (src, emitted) in [(SAIL, false), (cloud_only.as_str(), true)] {
                let exposed = chase(profile, src, hunter, gap);
                assert_eq!(exposed.release.is_some(), emitted);
                assert!(exposed.sim.cells().get(GUARD).is_none());
                assert!(exposed.sim.career(VISITOR).unwrap().counts.prey_energy_raw > 0);
            }
        }
    }
}

#[test]
fn the_hunter_can_still_eat_a_sail_after_release() {
    // Put G20 first, six units east of the sail. Both use the same local rules.
    let (hunter, sail) = (CellId(1), CellId(2));
    for profile in PROFILES {
        let mut sim = pair(profile, EMBER, INK, -6, Light::Day);
        let mut released = false;
        let mut fed_after_release = false;
        for _ in 1..=END {
            step(&mut sim);
            fed_after_release |= released
                && sim.tick_capture().contacts.iter().any(|hit| {
                    hit.source == hunter && hit.target == sail && hit.energy_received_raw > 0
                });
            released |= sim
                .tick_capture()
                .excretions
                .iter()
                .any(|e| e.cell_id == sail);
        }
        assert!(fed_after_release);
        assert!(sim.cells().get(sail).is_none());
        assert!(sim.career(hunter).unwrap().counts.repair_raw > 0);
        assert!(sim.audit().balanced);
    }
}

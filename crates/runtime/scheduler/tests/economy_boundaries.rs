//! Boundary conditions for the simulation economy and its observations.

use vitagene_cell::units::{Q_RAW, q_raw, u_raw};
use vitagene_genevm::EpigenomeInheritanceMode;
use vitagene_scheduler::{SimConfig, SimConfigError, Simulation};
use vitagene_world::FieldChannel;

const G2: &str = include_str!("../../../../assets/genomes/reference/g2_detritivore.asm");
const REST: &str = "GENE Rest\n    HALT\nEND\n";

#[test]
fn g2_only_converts_detritus_when_a_full_quantum_fits() {
    for room in [0, q_raw(1) - 1, q_raw(1)] {
        let config = SimConfig {
            initial_cells: 1,
            nutrients_uniform_raw: i32::MAX - room,
            initial_detritus_raw_per_cell: Q_RAW,
            ..SimConfig::default()
        };
        let mut sim = Simulation::from_asm(config, G2).unwrap();
        let before = sim.world().field_total_raw(FieldChannel::Nutrients);
        sim.run_ticks(6).unwrap();
        let converted = room == q_raw(1);
        assert!(sim.audit().balanced, "room={room}");
        let after = sim.world().field_total_raw(FieldChannel::Nutrients);
        assert_eq!(after - before, if converted { Q_RAW } else { 0 });
        let cell = sim.cells().iter().next().unwrap();
        assert_eq!(cell.d_raw, if converted { 0 } else { q_raw(1) });
        assert_eq!(
            sim.careers().next().unwrap().counts.reactions,
            u64::from(converted)
        );
    }
}

#[test]
fn asymmetric_split_only_charges_parent_for_inherited_marks() {
    let mut config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = u_raw(1600);
    config.cell.initial_biomass_raw = q_raw(16);
    config.cell.initial_membrane_raw = q_raw(8);
    config.differentiation.epigenome_inheritance = EpigenomeInheritanceMode::Symmetric;
    config.differentiation.inheritance_cost_per_mark_raw = u_raw(600);
    let min = config.cell.min_daughter_energy_raw;
    let split = "GENE Split\n    REPLICATE\n    DIVIDE\nEND\n";
    // The child needs at least 256u. A half share leaves the parent
    // below 256u after paying 600u. A quarter share keeps both viable.
    for (share, births) in [(q_raw(1) / 8, 0), (q_raw(1) / 4, 1), (q_raw(1) / 2, 0)] {
        config.differentiation.division_energy_child_share_q16 = share;
        let mut sim = Simulation::from_asm(config.clone(), split).unwrap();
        sim.run_ticks(4).unwrap();
        assert_eq!(sim.counters().births, births, "share={share}");
        assert_eq!(
            sim.counters().epigenome_inheritance_energy_spent_raw,
            if births == 1 {
                i64::from(u_raw(600))
            } else {
                0
            }
        );
        assert!(sim.cells().iter().all(|cell| cell.energy_raw >= min));
        assert!(sim.audit().balanced);
    }
}

#[test]
fn career_includes_paid_pigments_once() {
    let config = SimConfig {
        initial_cells: 1,
        light_uniform_raw: 0,
        ..SimConfig::default()
    };
    let source = format!(
        "NONCODING PHN1 WARM 1 COOL 1 DARK 1 SAT 1 WALL 0 WAVINESS 0 SHAPE Round PARAM 0\n{REST}"
    );
    let mut sim = Simulation::from_asm(config, &source).unwrap();
    let before = sim.audit().cell_free_energy_raw;
    sim.run_ticks(60).unwrap();
    let cost = before - sim.audit().cell_free_energy_raw;
    let paid = sim.counters().pigment_maint_paid_raw;
    let career = sim.careers().next().unwrap();
    assert!(paid > 0);
    assert_eq!(career.counts.envelope_raw, paid as u64);
    assert_eq!(career.counts.spent_raw(), cost as u64);
    assert!(sim.audit().balanced);
}

#[test]
fn g0_career_accounts_for_wall_and_pigments_together() {
    let mut sim = vitagene_scheduler::default_genesis_simulation().unwrap();
    sim.run_ticks(60).unwrap();
    let counters = sim.counters();
    let old = counters.envelope_build_energy_spent_raw + counters.envelope_maint_paid_raw;
    let pigments = counters.pigment_maint_paid_raw;
    let career: u64 = sim.careers().map(|row| row.counts.envelope_raw).sum();
    assert!(old > 0 && pigments > 0);
    assert_eq!(career, (old + pigments) as u64);
    assert!(sim.audit().balanced);
    let mut legacy = vitagene_scheduler::default_genesis_simulation().unwrap();
    legacy.use_legacy_v11_career_accounting();
    legacy.run_ticks(60).unwrap();
    let historical: u64 = legacy.careers().map(|row| row.counts.envelope_raw).sum();
    assert_eq!(historical, old as u64);
    assert_eq!(legacy.state_hash(), sim.state_hash());
    assert_eq!(legacy.audit(), sim.audit());
    assert_eq!(legacy.counters(), sim.counters());
}

#[test]
fn negative_physical_prices_are_rejected_before_genesis() {
    for field in 0..3 {
        let mut config = SimConfig::default();
        match field {
            0 => config.cell.replication_copy_base_cost_raw = -1,
            1 => config.cell.replication_copy_cost_per_instruction_raw = -1,
            _ => config.cell.repair_cost_per_unit_raw = -1,
        }
        assert!(matches!(
            config.validate(),
            Err(SimConfigError::InvalidCellConfig)
        ));
        assert!(Simulation::from_asm(config, REST).is_err());
    }
}

#[test]
fn configurable_rates_do_not_have_to_divide_base_frequency() {
    let mut config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    config.cadence.metabolism_hz = 25;
    config.cadence.environment_hz = 29;
    let mut sim = Simulation::from_asm(config, REST).unwrap();
    sim.run_ticks(60).unwrap();
    let counters = sim.counters();
    assert_eq!(counters.metabolism_steps, 25);
    assert_eq!(counters.chemistry_steps, 29);
    assert!(sim.audit().balanced);
}

#[test]
fn living_world_metrics_preserve_totals_larger_than_a_field_cell() {
    let mut sim = vitagene_scheduler::desktop_living_simulation().unwrap();
    sim.run_ticks(60).unwrap();
    let metrics = sim.last_metrics().unwrap();
    assert!(sim.world().field_total_raw(FieldChannel::Nutrients) > i64::from(i32::MAX));
    for channel in FieldChannel::ALL {
        let id = channel.index() as u16;
        let raw = sim.world().field_total_raw(channel);
        assert_eq!(metrics.field_totals_raw[&id], raw);
        let narrow = metrics
            .field_totals
            .iter()
            .find(|total| total.field_id == id);
        assert_eq!(
            narrow.map(|total| total.total.raw()),
            i32::try_from(raw).ok()
        );
    }
    assert!(sim.audit().balanced);
}

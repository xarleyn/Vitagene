//! Deterministic tests for VIT-55 scheduler mechanics: MOVE/ROTATE/THRUST,
//! ATTACH/DETACH/TRANSFER with bonds and upkeep, EMIT/RECEIVE, REPAIR, and
//! EXCHANGE/INTEGRATE HGT with lineage provenance.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::{Cell, DeathCause};
use vitagene_core::{CellId, Fx, GenomeId, Tick, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{Genome, assemble};
use vitagene_lineage::{EdgeKind, LineageFate, MutationKind as LineageMutationKind};
use vitagene_metabolism::ResourceKind;
use vitagene_world::{FieldChannel, WorldConfig};

const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const CUT_ASM: &str = "GENE Cut\n    LOAD R0, #0\n    DETACH R0\n    SILENCE Cut\nEND\n";
const GIVE_ASM: &str =
    "GENE Give\n    LOAD R0, #1\n    LOAD R1, #0\n    TRANSFER R0, R1, 1\n    SILENCE Give\nEND\n";
const SHOUT_ASM: &str = "GENE Shout\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Shout\nEND\n";
const LISTEN_ASM: &str = "GENE Listen\n    RECEIVE 0 -> R1\n    SILENCE Listen\nEND\n";
const FIX_ASM: &str = "GENE Fix\n    LOAD R0, #1\n    REPAIR R0\n    SILENCE Fix\nEND\n";
const STEAL_ASM: &str =
    "GENE Steal\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Steal\nEND\n";
const REACH_ASM: &str = "GENE Reach\n    LOAD R0, #0\n    EXCHANGE R0\n    SILENCE Reach\nEND\n";
const DONOR_ASM: &str = "GENE Borrow\n    HALT\nEND\n";

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
}

fn spawn_one(config: SimConfig, asm: &str, pos: Vec2) -> (Simulation, CellId) {
    let mut sim = Simulation::from_asm(config, asm).expect("sim builds");
    let genome = sim.genomes().iter().next().expect("founder").0;
    let id = sim.spawn_cell_at(genome, pos).expect("spawn");
    (sim, id)
}

fn spawn_two_same(
    config: SimConfig,
    asm: &str,
    p1: Vec2,
    p2: Vec2,
) -> (Simulation, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, asm).expect("sim builds");
    let genome = sim.genomes().iter().next().expect("founder").0;
    let c1 = sim.spawn_cell_at(genome, p1).expect("spawn c1");
    let c2 = sim.spawn_cell_at(genome, p2).expect("spawn c2");
    (sim, c1, c2)
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome: Genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}

/// Test-only genome swap: installs a freshly interned genome and resets the
/// cell's VM scratch state so its epigenome starts un-silenced (a real HGT
/// integration keeps the cell's running VM state).
fn replace_genome(sim: &mut Simulation, id: CellId, asm: &str) -> GenomeId {
    let genome = intern_asm(sim, asm);
    sim.cells.get_mut(id).unwrap().genome = genome;
    sim.vm_states.insert(id, VmState::new(0));
    genome
}

fn set_cell_energy(sim: &mut Simulation, id: CellId, new_raw: i32) {
    let old = i64::from(sim.cells().get(id).unwrap().energy_raw);
    let delta = old - i64::from(new_raw);
    sim.cells.get_mut(id).unwrap().energy_raw = new_raw;
    // Keep the tick-0 conservation ledger aligned with the forced setup.
    sim.initial_energy_pool_raw -= delta;
}

fn cell_pool(cell: &Cell, resource: ResourceKind) -> i32 {
    match resource {
        ResourceKind::Nutrients => cell.n_raw,
        ResourceKind::Fuel => cell.f_raw,
        ResourceKind::Biomass => cell.b_raw,
        ResourceKind::Membrane => cell.m_raw,
        ResourceKind::Detritus => cell.d_raw,
        ResourceKind::Toxin => cell.x_raw,
    }
}

fn grant_cell_pool(sim: &mut Simulation, id: CellId, resource: ResourceKind, amount_raw: i32) {
    let cell = sim.cells.get_mut(id).expect("cell exists");
    match resource {
        ResourceKind::Nutrients => cell.n_raw += amount_raw,
        ResourceKind::Fuel => cell.f_raw += amount_raw,
        ResourceKind::Biomass => cell.b_raw += amount_raw,
        ResourceKind::Membrane => cell.m_raw += amount_raw,
        ResourceKind::Detritus => cell.d_raw += amount_raw,
        ResourceKind::Toxin => cell.x_raw += amount_raw,
    }
    // Mirror the injection in the tick-0 conservation ledger so the audit
    // remains exact for the rest of the test.
    let raw = i64::from(amount_raw);
    let potential_before = crate::sim::potential_from_weighted_matter(sim.weighted_matter_sum);
    sim.weighted_matter_sum += i128::from(raw) * i128::from(resource.potential_u_per_q());
    let potential_after = crate::sim::potential_from_weighted_matter(sim.weighted_matter_sum);
    sim.initial_matter_raw += raw;
    sim.initial_energy_pool_raw += potential_after - potential_before;
}

fn form_bond_pair(config: SimConfig) -> (Simulation, CellId, CellId) {
    let (mut sim, c1, c2) = spawn_two_same(
        config,
        JOIN_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.bonds().len(), 1, "mutual attach forms a bond");
    (sim, c1, c2)
}

#[test]
fn move_translates_clamps_distance_and_charges_declared_cost() {
    let asm = "GENE Move\n    LOAD R0, #1\n    MOVE R0, R0\n    SILENCE Move\nEND\n";
    let (mut sim, id) = spawn_one(
        base_config(),
        asm,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    let initial_energy = i64::from(sim.cells().get(id).unwrap().energy_raw);
    step_checked(&mut sim);
    step_checked(&mut sim);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.position.x, Fx::from_int(3));
    assert_eq!(cell.position.y, Fx::from_int(2));
    assert_eq!(sim.counters().moves, 1);
    assert_eq!(sim.counters().move_energy_spent_raw, 320);
    assert_eq!(sim.counters().action_rejected, 0);
    let after_energy = i64::from(cell.energy_raw);
    assert!(initial_energy - after_energy >= 512 + 320);

    // Distance above `move_max_distance` is clamped to 2.0 and charged as 2.0.
    let far_asm = "GENE Move\n    LOAD R0, #10\n    MOVE R0, R0\n    SILENCE Move\nEND\n";
    let (mut sim_far, id_far) = spawn_one(
        base_config(),
        far_asm,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim_far);
    step_checked(&mut sim_far);
    assert_eq!(
        sim_far.cells().get(id_far).unwrap().position.x,
        Fx::from_int(4)
    );
    assert_eq!(sim_far.counters().move_energy_spent_raw, 576);
    assert_eq!(sim_far.counters().moves, 1);
}

#[test]
fn rotate_updates_heading_and_thrust_adds_velocity_along_heading() {
    let asm = "GENE Act\n    LOAD R0, #1\n    LOAD R1, 0.25\n    ROTATE R1\n    THRUST R0\n    SILENCE Act\nEND\n";
    let (mut sim, id) = spawn_one(
        base_config(),
        asm,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    assert_eq!(sim.cell_heading_raw(id), Some(0));
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.cell_heading_raw(id), Some(16_384));
    assert_eq!(sim.counters().rotates, 1);
    assert_eq!(sim.counters().thrusts, 1);
    assert_eq!(sim.counters().rotate_energy_spent_raw, 64);
    assert_eq!(sim.counters().thrust_energy_spent_raw, 320);
    let cell = sim.cells().get(id).unwrap();
    assert!(
        cell.velocity.y > Fx::ZERO,
        "thrust along 90-degree heading must raise vy, got {:?}",
        cell.velocity
    );
    assert_eq!(cell.velocity.x, Fx::ZERO);

    // Two identical runs produce identical state hashes at the action tick.
    let asm2 = asm;
    let (mut a, _) = spawn_one(
        base_config(),
        asm2,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    let (mut b, _) = spawn_one(
        base_config(),
        asm2,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    a.run_ticks(4).unwrap();
    b.run_ticks(4).unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    assert!(a.audit().balanced && b.audit().balanced);
}

#[test]
fn mutual_attach_forms_bond_slots_components_and_charges_upkeep() {
    let (mut sim, c1, c2) = form_bond_pair(base_config());
    let bond_id = vitagene_core::BondId(1);
    let bond = sim.bonds().get(bond_id).copied().expect("bond exists");
    assert_eq!((bond.cell_a, bond.cell_b), (c1, c2));
    assert_eq!(sim.counters().attach_requests, 2);
    assert_eq!(sim.counters().attaches, 1);
    assert_eq!(sim.counters().attach_energy_spent_raw, 4_096);
    assert_eq!(sim.counters().action_rejected, 0);
    for (cell_id, slot) in [(c1, bond.slot_a), (c2, bond.slot_b)] {
        let cell = sim.cells().get(cell_id).unwrap();
        assert_eq!(cell.bond_count(), 1);
        assert_eq!(cell.bond_at(slot as usize), Some(bond_id));
    }
    assert_eq!(sim.components().component_count(), 1);
    assert_eq!(
        sim.components().component_of(c1),
        sim.components().component_of(c2)
    );
    assert_eq!(sim.components().edge_count(), 1);

    // Upkeep due at tick 6 charges 1u = 256 raw per side and records heat.
    for _ in 0..3 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.tick(), Tick(5));
    let e1_before = i64::from(sim.cells().get(c1).unwrap().energy_raw);
    let e2_before = i64::from(sim.cells().get(c2).unwrap().energy_raw);
    let heat_before = sim.heat_raw();
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(6));
    let e1_after = i64::from(sim.cells().get(c1).unwrap().energy_raw);
    let e2_after = i64::from(sim.cells().get(c2).unwrap().energy_raw);
    assert_eq!(e1_before - e1_after, 512, "maintenance 256 + upkeep 256");
    assert_eq!(e2_before - e2_after, 512);
    assert_eq!(sim.heat_raw() - heat_before, 1_024);
    assert_eq!(sim.counters().bond_upkeep_charged, 1);
    assert_eq!(sim.counters().bond_upkeep_energy_spent_raw, 512);
    assert_eq!(sim.bonds().len(), 1);

    // Replace cell 1 genome with a one-shot DETACH; bond removal clears both
    // sides' slots and splits the component deterministically.
    replace_genome(&mut sim, c1, CUT_ASM);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(8));
    assert_eq!(sim.counters().detaches, 1);
    assert!(sim.bonds().is_empty());
    for cell_id in [c1, c2] {
        let cell = sim.cells().get(cell_id).unwrap();
        assert_eq!(cell.bond_count(), 0);
        assert!(cell.bond_slots.iter().all(Option::is_none));
    }
    assert_eq!(sim.components().component_count(), 2);
    assert_ne!(
        sim.components().component_of(c1),
        sim.components().component_of(c2)
    );
    assert_eq!(sim.components().edge_count(), 0);
}

#[test]
fn bond_upkeep_ruptures_when_a_side_cannot_pay() {
    let mut config = base_config();
    config.cell.maintenance_cost_raw = 0;
    let (mut sim, c1, c2) = form_bond_pair(config);
    for _ in 0..3 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.tick(), Tick(5));
    for cell_id in [c1, c2] {
        set_cell_energy(&mut sim, cell_id, 100);
    }
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(6));
    assert!(sim.bonds().is_empty());
    assert_eq!(sim.counters().bond_upkeep_charged, 0);
    assert_eq!(sim.counters().bond_upkeep_ruptures, 1);
    assert_eq!(sim.counters().bond_upkeep_energy_spent_raw, 0);
    for cell_id in [c1, c2] {
        let cell = sim.cells().get(cell_id).unwrap();
        assert_eq!(cell.bond_count(), 0);
        assert!(cell.bond_slots.iter().all(Option::is_none));
        assert_eq!(cell.energy_raw, 100);
    }
    assert_eq!(sim.components().component_count(), 2);
}

#[test]
fn death_clears_bond_slots_components_and_pending_mechanics_state() {
    let (mut sim, c1, c2) = form_bond_pair(base_config());
    let outcome = sim
        .kill_cell(c1, DeathCause::Environmental)
        .unwrap()
        .expect("killed");
    assert!(outcome.is_conserved());
    assert!(sim.bonds().is_empty());
    let peer = sim.cells().get(c2).unwrap();
    assert_eq!(peer.bond_count(), 0);
    assert!(peer.bond_slots.iter().all(Option::is_none));
    assert_eq!(sim.components().component_count(), 1);
    assert!(sim.components().component_of(c2).is_some());
    assert_eq!(sim.cell_heading_raw(c1), None);
    assert_eq!(sim.headings.get(&c1), None);
    assert!(!sim.pending_attach.contains_key(&c1));
    assert!(!sim.pending_attach.values().any(|r| r.partner == c1));
    assert!(!sim.pending_hgt.contains_key(&c1));
    assert!(sim.audit().balanced);
}

#[test]
fn transfer_requires_bond_and_conserves_matter() {
    let (mut sim, c1, c2) = form_bond_pair(base_config());
    replace_genome(&mut sim, c1, GIVE_ASM);
    let two_q = 2 * 65_536;
    grant_cell_pool(&mut sim, c1, ResourceKind::Fuel, two_q);
    assert_eq!(
        cell_pool(sim.cells().get(c1).unwrap(), ResourceKind::Fuel),
        two_q
    );
    assert_eq!(
        cell_pool(sim.cells().get(c2).unwrap(), ResourceKind::Fuel),
        0
    );
    let audit_before = sim.audit();
    assert!(audit_before.balanced);

    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(4));
    assert_eq!(sim.counters().transfers, 1);
    assert_eq!(sim.counters().transfer_energy_spent_raw, 64);
    assert_eq!(sim.counters().action_rejected, 0);
    assert_eq!(
        cell_pool(sim.cells().get(c1).unwrap(), ResourceKind::Fuel),
        65_536
    );
    assert_eq!(
        cell_pool(sim.cells().get(c2).unwrap(), ResourceKind::Fuel),
        65_536
    );
    let audit_after = sim.audit();
    assert_eq!(audit_after.matter_total_raw, audit_before.matter_total_raw);

    // Transfer without a bond is rejected atomically with no energy charge.
    let (mut sim2, c1b, _c2b) = spawn_two_same(
        base_config(),
        GIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
    );
    grant_cell_pool(&mut sim2, c1b, ResourceKind::Fuel, 65_536);
    step_checked(&mut sim2);
    step_checked(&mut sim2);
    assert_eq!(sim2.counters().transfers, 0);
    assert_eq!(sim2.counters().transfer_energy_spent_raw, 0);
    assert!(sim2.counters().action_rejected >= 1);
    assert_eq!(
        cell_pool(sim2.cells().get(c1b).unwrap(), ResourceKind::Fuel),
        65_536
    );
}

#[test]
fn emit_writes_signal_field_and_receive_populates_vm_slots() {
    let (mut sim, id) = spawn_one(
        base_config(),
        SHOUT_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().emits, 1);
    assert_eq!(sim.counters().emit_energy_spent_raw, 384);
    let pos = sim.cells().get(id).unwrap().position;
    let (fx, fy, _) = field_cell_coords(sim.world(), pos);
    assert_eq!(
        sim.world().get_field(FieldChannel::Signal, fx, fy).raw(),
        65_536
    );
    let cell = sim.cells().get(id).unwrap().clone();
    let inputs = build_sense_inputs(sim.world(), &cell, sim.tick());
    assert_eq!(inputs.received_signals, [65_536; 16]);

    // A RECEIVE genome on the next VM tick reads the local Signal sample.
    replace_genome(&mut sim, id, LISTEN_ASM);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().receives, 1);
    let read_value = sim.vm_state(id).unwrap().registers[1];
    assert!(
        read_value > 0,
        "RECEIVE should observe the local Signal field, got {read_value}"
    );
    assert!(sim.audit().balanced);
}

#[test]
fn repair_removes_damage_and_charges_exact_heat() {
    let (mut sim, id) = spawn_one(
        base_config(),
        FIX_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    sim.cells.get_mut(id).unwrap().damage_raw = 32_768; // 0.5 damage
    let integrity_before = sim.cells().get(id).unwrap().membrane_integrity_raw;
    let heat_before = sim.heat_raw();
    step_checked(&mut sim);
    step_checked(&mut sim);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, integrity_before + 32_768);
    assert_eq!(sim.counters().repairs, 1);
    assert_eq!(sim.counters().repair_energy_spent_raw, 1_536);
    assert!(sim.heat_raw() - heat_before >= 1_536);
    assert!(sim.audit().balanced);

    // REPAIR on an undamaged cell is rejected without cost.
    let (mut clean, _clean_id) = spawn_one(
        base_config(),
        FIX_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut clean);
    step_checked(&mut clean);
    assert_eq!(clean.counters().repairs, 0);
    assert_eq!(clean.counters().repair_energy_spent_raw, 0);
    assert!(clean.counters().action_rejected >= 1);
    assert!(clean.audit().balanced);
}

#[test]
fn hgt_exchange_and_integrate_updates_genome_lineage_and_is_deterministic() {
    let build = || {
        let config = base_config();
        let mut sim = Simulation::from_asm(config, STEAL_ASM).expect("recipient sim");
        let recipient_genome = sim.genomes().iter().next().expect("founder").0;
        let donor_genome = intern_asm(&mut sim, DONOR_ASM);
        let c1 = sim
            .spawn_cell_at(
                recipient_genome,
                Vec2::new(Fx::from_int(2), Fx::from_int(2)),
            )
            .unwrap();
        let c2 = sim
            .spawn_cell_at(
                donor_genome,
                Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
            )
            .unwrap();
        (sim, recipient_genome, donor_genome, c1, c2)
    };
    let (mut sim, recipient_genome, donor_genome, c1, c2) = build();
    let initial_genomes = sim.genomes().len();
    assert_eq!(initial_genomes, 2);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(2));
    assert_eq!(sim.counters().hgt_exchanges, 1);
    assert_eq!(sim.counters().hgt_integrations, 1);
    assert_eq!(sim.counters().hgt_energy_spent_raw, 128 + 512);
    assert_eq!(sim.pending_hgt_genome(c1), None);
    let new_genome = sim.cells().get(c1).unwrap().genome;
    assert_ne!(new_genome, recipient_genome);
    assert_eq!(sim.cells().get(c2).unwrap().genome, donor_genome);
    assert_eq!(sim.genomes().len(), 3);
    let recombined = sim.genomes().get(new_genome).expect("new genome interned");
    assert_eq!(recombined.genes.len(), 2);
    assert!(recombined.genes.iter().any(|gene| gene.name == "Borrow"));
    assert!(recombined.validate().is_ok());

    let record = sim
        .lineage()
        .record(new_genome)
        .expect("HGT lineage record");
    assert_eq!(
        record.mutation_kind,
        LineageMutationKind::HorizontalTransfer
    );
    assert_eq!(record.vertical_parent_ids(), &[recipient_genome]);
    assert_eq!(record.birth_depth, 1);
    assert_eq!(record.tick, Tick(2));
    assert_eq!(record.cell_id, c1);
    assert!(record.edges.iter().any(|edge| {
        edge.kind == EdgeKind::HorizontalTransfer && edge.parent_genome_id == donor_genome
    }));
    assert!(record.edges.iter().any(|edge| {
        edge.kind == EdgeKind::VerticalMutation && edge.parent_genome_id == recipient_genome
    }));
    assert_eq!(
        sim.lineage()
            .record(recipient_genome)
            .expect("recipient lineage record")
            .fate,
        LineageFate::Extinct
    );
    assert!(sim.audit().balanced);

    // Deterministic rerun: identical steps + state hash.
    let (mut a, _, _, _, _) = build();
    let (mut b, _, _, _, _) = build();
    a.run_ticks(4).unwrap();
    b.run_ticks(4).unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.counters(), b.counters());
    assert!(a.audit().balanced && b.audit().balanced);

    // Contact range is enforced: 3.0 world units apart is within the search
    // radius (4.0) but beyond hgt_contact_factor * (r_a + r_b) (~2.4).
    let mut far = Simulation::from_asm(base_config(), REACH_ASM).expect("reach sim");
    let far_recipient = far.genomes().iter().next().expect("founder").0;
    let far_donor = intern_asm(&mut far, DONOR_ASM);
    let _r1 = far
        .spawn_cell_at(far_recipient, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    let _r2 = far
        .spawn_cell_at(far_donor, Vec2::new(Fx::from_int(5), Fx::from_int(2)))
        .unwrap();
    step_checked(&mut far);
    step_checked(&mut far);
    assert_eq!(far.counters().hgt_exchanges, 0);
    assert_eq!(far.counters().hgt_rejections, 1);
    assert_eq!(far.counters().hgt_energy_spent_raw, 0);
    assert!(far.counters().action_rejected >= 1);
}

#[test]
fn mechanics_config_validation_rejects_invalid_values() {
    let cfg = SimConfig::default();
    assert!(cfg.validate().is_ok());

    let mut cfg = base_config();
    cfg.mechanics.move_base_cost_raw = -1;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidMechanics(_))
    ));

    let mut cfg = base_config();
    cfg.mechanics.move_max_distance = Fx::ZERO;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidMechanics(_))
    ));

    let mut cfg = base_config();
    cfg.mechanics.hgt_contact_factor = Fx::ZERO;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::InvalidMechanics(_))
    ));

    let mut cfg = base_config();
    cfg.morphogenesis.version = 99;
    assert!(matches!(
        cfg.validate(),
        Err(SimConfigError::Morphogenesis(_))
    ));
}

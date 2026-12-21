use super::*;

pub(super) fn build_cells(
    snapshot: &WorldSnapshot,
    cfg: &WorldConfigV2,
    genome_id_by_key: &BTreeMap<Digest, u64>,
    depth_by_genome_digest: &BTreeMap<Digest, u32>,
    push: &mut impl FnMut(&str, String),
) -> (Vec<CellStateV2>, Vec<HeadingV2>, BTreeMap<u64, usize>) {
    let mut cell_states: Vec<CellStateV2> = Vec::new();
    let mut seen_cell_ids: BTreeSet<u64> = BTreeSet::new();
    let mut headings: Vec<HeadingV2> = Vec::new();
    let mut any_resources_nonzero = false;
    let mut any_phenotype_nonzero = false;
    for page in &snapshot.cell_pages {
        let count = page.ids.len();
        for i in 0..count {
            let id = page.ids[i];
            if !seen_cell_ids.insert(id) {
                push("cells", format!("duplicate cell id {id}"));
                continue;
            }
            let digest = page.genome_digests[i];
            let genome_id = match genome_id_by_key.get(&digest) {
                Some(gid) => *gid,
                None => {
                    push(
                        "cells.genome_digest",
                        format!("cell {id} references genome digest {digest} absent from genomes"),
                    );
                    1
                }
            };
            if page.resources_q16_16[i] != 0 {
                any_resources_nonzero = true;
            }
            if page.phenotype_q16_16[i] != 0 {
                any_phenotype_nonzero = true;
            }
            let age = u64::from(page.age_ticks[i]);
            let birth_tick = snapshot.scheduler.tick.saturating_sub(age);
            let birth_depth = depth_by_genome_digest.get(&digest).copied().unwrap_or(0);
            headings.push(HeadingV2 {
                cell_id: id,
                heading_raw: page.orientation_q16_16[i],
            });
            cell_states.push(CellStateV2 {
                id,
                genome: genome_id,
                position_x_raw: page.pos_x_q16_16[i],
                position_y_raw: page.pos_y_q16_16[i],
                velocity_x_raw: page.vel_x_q16_16[i],
                velocity_y_raw: page.vel_y_q16_16[i],
                radius_raw: cfg.cell.default_radius_raw,
                energy_raw: page.energy_q16_16[i],
                n_raw: 0,
                f_raw: 0,
                b_raw: 0,
                m_raw: 0,
                d_raw: 0,
                x_raw: 0,
                age_ticks: age,
                birth_tick,
                birth_depth,
                membrane_integrity_raw: page.integrity_q16_16[i],
                damage_raw: 0,
                light_accumulator_raw: 0,
                alive: true,
                lifecycle: CellLifecycleV2::Active,
                bond_slots: vec![None; V2_CELL_BOND_SLOTS],
            });
        }
    }
    if any_resources_nonzero {
        push(
            "CellPageV1.resources_q16_16",
            "non-zero resources have no lossless v2 cell representation".to_owned(),
        );
    }
    if any_phenotype_nonzero {
        push(
            "CellPageV1.phenotype_q16_16",
            "non-zero phenotype scalar has no lossless v2 cell representation".to_owned(),
        );
    }
    cell_states.sort_by_key(|c| c.id);
    headings.sort_by_key(|h| h.cell_id);
    let mut cell_index: BTreeMap<u64, usize> = BTreeMap::new();
    for (idx, cell) in cell_states.iter().enumerate() {
        cell_index.insert(cell.id, idx);
    }
    (cell_states, headings, cell_index)
}

pub(super) fn build_vm(
    snapshot: &WorldSnapshot,
    push: &mut impl FnMut(&str, String),
) -> Vec<VmStateV2> {
    let mut vm_states: Vec<VmStateV2> = Vec::new();
    let mut seen_vm_ids: BTreeSet<u64> = BTreeSet::new();
    let mut any_exec_state = false;
    let mut any_timers = false;
    for page in &snapshot.vm_pages {
        for i in 0..page.ids.len() {
            let cell_id = page.ids[i];
            if !seen_vm_ids.insert(cell_id) {
                push("vm", format!("duplicate VM state for cell {cell_id}"));
                continue;
            }
            if page.exec_state[i] != 0 {
                any_exec_state = true;
            }
            if page.timers[i] != 0 {
                any_timers = true;
            }
            let active_gene_raw = page.active_gene[i];
            let active_gene = match u16::try_from(active_gene_raw) {
                Ok(v) => v,
                Err(_) => {
                    push(
                        "vm.active_gene",
                        format!("cell {cell_id} active_gene {active_gene_raw} exceeds u16"),
                    );
                    0
                }
            };
            let mem_src = &page.memory[i];
            if mem_src.len() > V2_VM_MEMORY_BYTES {
                push(
                    "vm.memory",
                    format!(
                        "cell {cell_id} memory length {} exceeds v2 fixed {} bytes",
                        mem_src.len(),
                        V2_VM_MEMORY_BYTES
                    ),
                );
            }
            let mut memory = vec![0u8; V2_VM_MEMORY_BYTES];
            let copy_len = mem_src.len().min(V2_VM_MEMORY_BYTES);
            memory[..copy_len].copy_from_slice(&mem_src[..copy_len]);
            let mut epigenome = Vec::with_capacity(page.epigenome[i].len());
            for (byte_idx, byte) in page.epigenome[i].iter().copied().enumerate() {
                match byte {
                    0 => epigenome.push(false),
                    1 => epigenome.push(true),
                    other => push(
                        "vm.epigenome",
                        format!(
                            "cell {cell_id} epigenome byte {byte_idx} value {other} is not 0/1"
                        ),
                    ),
                }
            }
            vm_states.push(VmStateV2 {
                cell_id,
                registers: vec![0; V2_VM_REGISTER_COUNT],
                memory,
                ip: page.ip[i],
                active_gene,
                fuel: page.fuel_q16_16[i],
                flags: CmpFlagsV2 {
                    eq: false,
                    lt: false,
                    gt: false,
                },
                faults: 0,
                last_fault: None,
                halted: false,
                epigenome,
                tick: snapshot.scheduler.tick,
            });
        }
    }
    if any_exec_state {
        push(
            "VmPageV1.exec_state",
            "non-zero v1 exec_state has no lossless v2 VM field".to_owned(),
        );
    }
    if any_timers {
        push(
            "VmPageV1.timers",
            "non-zero v1 VM timers have no lossless v2 VM field".to_owned(),
        );
    }
    vm_states.sort_by_key(|s| s.cell_id);
    vm_states
}

pub(super) fn build_bonds(
    snapshot: &WorldSnapshot,
    cfg: &WorldConfigV2,
    cell_index: &BTreeMap<u64, usize>,
    cell_states: &mut [CellStateV2],
    push: &mut impl FnMut(&str, String),
) -> (Vec<BondStateV2>, u64, u64) {
    let mut bond_rows: Vec<(u64, u64, u64, i32, i32)> = Vec::new();
    let mut seen_bond_ids: BTreeSet<u64> = BTreeSet::new();
    let mut any_transport = false;
    let mut any_pending_signals = false;
    let mut any_bond_flags = false;
    for page in &snapshot.bond_pages {
        for i in 0..page.ids.len() {
            let bond_id = page.ids[i];
            if !seen_bond_ids.insert(bond_id) {
                push("bonds", format!("duplicate bond id {bond_id}"));
                continue;
            }
            if page.transport_state[i] != 0 {
                any_transport = true;
            }
            if page.pending_signals[i] != 0 {
                any_pending_signals = true;
            }
            if page.flags[i] != 0 {
                any_bond_flags = true;
            }
            if page.cell_a[i] >= page.cell_b[i] {
                push(
                    "bonds.endpoints",
                    format!("bond {bond_id} endpoints are not canonical cell_a < cell_b"),
                );
            }
            bond_rows.push((
                bond_id,
                page.cell_a[i],
                page.cell_b[i],
                page.rest_length_q16_16[i],
                page.stiffness_q16_16[i],
            ));
        }
    }
    if any_transport {
        push(
            "BondPageV1.transport_state",
            "non-zero transport_state has no lossless v2 bond field".to_owned(),
        );
    }
    if any_pending_signals {
        push(
            "BondPageV1.pending_signals",
            "non-zero pending_signals have no lossless v2 bond field".to_owned(),
        );
    }
    if any_bond_flags {
        push(
            "BondPageV1.flags",
            "non-zero v1 bond flags have no lossless v2 bond field".to_owned(),
        );
    }
    bond_rows.sort_by_key(|b| b.0);
    let mut bonds: Vec<BondStateV2> = Vec::with_capacity(bond_rows.len());
    for (bond_id, cell_a, cell_b, rest_length, stiffness) in &bond_rows {
        let idx_a = cell_index.get(cell_a).copied();
        let idx_b = cell_index.get(cell_b).copied();
        if idx_a.is_none() || idx_b.is_none() {
            push(
                "bonds.endpoints",
                format!("bond {bond_id} references missing cell ({cell_a}, {cell_b})"),
            );
        }
        let slot_a = idx_a.and_then(|idx| {
            cell_states[idx]
                .bond_slots
                .iter()
                .position(|slot| slot.is_none())
        });
        let slot_b = idx_b.and_then(|idx| {
            cell_states[idx]
                .bond_slots
                .iter()
                .position(|slot| slot.is_none())
        });
        match (slot_a, slot_b) {
            (Some(sa), Some(sb)) => {
                if let Some(idx) = idx_a {
                    cell_states[idx].bond_slots[sa] = Some(*bond_id);
                }
                if let Some(idx) = idx_b {
                    cell_states[idx].bond_slots[sb] = Some(*bond_id);
                }
                bonds.push(BondStateV2 {
                    bond_id: *bond_id,
                    cell_a: *cell_a,
                    cell_b: *cell_b,
                    slot_a: sa as u8,
                    slot_b: sb as u8,
                    rest_length_raw: *rest_length,
                    stiffness_raw: *stiffness,
                    damping_raw: cfg.physics.bond_damping_raw,
                    strain_ticks: 0,
                });
            }
            _ => {
                push(
                    "bonds.slots",
                    format!(
                        "bond {bond_id} cannot be assigned a free v2 bond slot (capacity {V2_CELL_BOND_SLOTS})"
                    ),
                );
            }
        }
    }
    let max_bond_id = bonds.last().map(|b| b.bond_id).unwrap_or(0);
    let next_bond_id = snapshot.scheduler.next_bond_id;
    if next_bond_id == 0 || next_bond_id <= max_bond_id {
        push(
            "scheduler.next_bond_id",
            format!(
                "next_bond_id {next_bond_id} must be non-zero and exceed max bond id {max_bond_id}"
            ),
        );
    }
    (bonds, max_bond_id, next_bond_id)
}

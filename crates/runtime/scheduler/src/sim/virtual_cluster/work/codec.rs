//! Little-endian bounded worker payloads. VM state pages and intents reuse
//! canonical v2 encodings. Each genome occurs once per request.

use super::*;
use crate::snapshot_v2::{
    action_intent_from_v2, action_intent_to_v2, vm_state_from_v2, vm_state_to_v2,
};
use vitagene_genome::{MAX_GENES, MAX_GENOME_BYTES, MAX_INSTRUCTIONS};
use vitagene_protocol::{
    Decoder, Encoder, V2_SCHEMA_VERSION,
    snapshot_v2::{ActionIntentV2, V2_MAX_ACTIONS_PER_CELL, V2_MAX_GENOMES, VmPageV2},
};

const REQUEST: &[u8] = b"VGW1";
const REPLY: &[u8] = b"VGR1";
// Limit CPU work independently of compressed or encoded request size.
const MAX_BATCH_INSTRUCTIONS: u64 = 32 * 1024 * 1024;
const MAX_LANES: usize = MAX_VM_PAYLOAD_BYTES / std::mem::size_of::<[[i32; 16]; 4]>();

fn check(valid: bool, message: &'static str) -> Result<(), SimError> {
    if valid {
        Ok(())
    } else {
        Err(SimError::Invariant(message))
    }
}

fn budget(config: &VmConfig, lanes: usize) -> Result<(), SimError> {
    check(
        lanes <= MAX_LANES
            && (1..=MAX_INSTRUCTIONS).contains(&(config.instructions_per_tick as usize))
            && config.max_actions_per_tick <= V2_MAX_ACTIONS_PER_CELL
            && config.instructions_per_tick as u64 * lanes as u64 <= MAX_BATCH_INSTRUCTIONS,
        "VM batch exceeds execution budget",
    )
}

fn size(len: usize) -> Result<(), SimError> {
    check(len <= MAX_VM_PAYLOAD_BYTES, "oversized VM payload")
}

pub(super) fn request(
    tick: Tick,
    worker: u8,
    group: &[VmChunkTask<'_>],
    genomes: &GenomeStore,
    config: &VmConfig,
    sense: impl Fn(&Cell, SensorReads) -> SenseInputs,
) -> Result<VmRequestV1, SimError> {
    budget(config, group.len())?;
    let mut enc = Encoder::new();
    enc.write_raw(REQUEST);
    enc.write_u64(tick.get());
    enc.write_u8(worker);
    enc.write_u32(config.instructions_per_tick);
    enc.write_count_u32(
        config.max_actions_per_tick,
        V2_MAX_ACTIONS_PER_CELL,
        "action limit",
    )?;
    enc.write_i32(config.gene_activation_base_cost);
    enc.write_i32(config.fault_cost);
    for cost in config.costs {
        enc.write_i32(cost);
    }
    let ids: BTreeSet<_> = group.iter().map(|t| t.cells[0].genome).collect();
    enc.write_count_u32(ids.len(), V2_MAX_GENOMES, "genome count")?;
    for id in ids {
        let genome = genomes.get(id).ok_or(SimError::MissingGenome(id))?;
        enc.write_u64(id.raw());
        enc.write_len_bytes_u32(&genome.encode()?, MAX_GENOME_BYTES, "genome")?;
        size(enc.len())?;
    }
    let mut states = Vec::with_capacity(group.len());
    for task in group {
        let cell = task.cells[0];
        let mut state = vm_state_to_v2(cell.id, &task.states[0]);
        state.fuel = cell.energy_raw.max(0);
        states.push(state);
    }
    enc.write_len_bytes_u32(
        &VmPageV2 { states }.encode_payload()?,
        MAX_VM_PAYLOAD_BYTES,
        "states",
    )?;
    for task in group {
        let cell = task.cells[0];
        let (_, reads) = genomes
            .get_with_reads(cell.genome)
            .ok_or(SimError::MissingGenome(cell.genome))?;
        let inputs = sense(cell, reads);
        enc.write_u64(cell.genome.raw());
        for channels in [
            inputs.channels,
            inputs.gradients,
            inputs.scan,
            inputs.received_signals,
        ] {
            for value in channels {
                enc.write_i32(value);
            }
        }
        size(enc.len())?;
    }
    Ok(VmRequestV1 {
        tick: tick.get(),
        worker,
        lanes: group.len() as u32,
        payload: enc.into_bytes(),
    })
}

fn states(dec: &mut Decoder<'_>, lanes: usize) -> Result<VmPageV2, SimError> {
    let bytes = dec.read_len_bytes_u32(MAX_VM_PAYLOAD_BYTES, "states")?;
    // The persistent page codec permits much larger worlds. Enforce the
    // narrower batch bound before it reserves a vector for the page.
    let mut header = Decoder::new(bytes);
    check(
        header.read_u16()? == V2_SCHEMA_VERSION && header.read_count_u32(lanes, "lanes")? == lanes,
        "invalid VM lane count",
    )?;
    Ok(VmPageV2::decode_payload(bytes)?)
}

pub(in crate::sim::virtual_cluster) fn execute(
    request: VmRequestV1,
) -> Result<VmReplyV1, SimError> {
    let VmRequestV1 {
        tick,
        worker,
        lanes,
        payload,
    } = request;
    size(payload.len())?;
    let mut dec = Decoder::new(&payload);
    check(
        tick > 0
            && worker < MAX_WORKERS
            && dec.read_bytes(REQUEST.len())? == REQUEST
            && dec.read_u64()? == tick
            && dec.read_u8()? == worker,
        "invalid VM request identity",
    )?;
    let mut config = VmConfig {
        instructions_per_tick: dec.read_u32()?,
        max_actions_per_tick: dec.read_count_u32(V2_MAX_ACTIONS_PER_CELL, "action limit")?,
        gene_activation_base_cost: dec.read_i32()?,
        fault_cost: dec.read_i32()?,
        trace_capacity: 0,
        ..VmConfig::default()
    };
    for cost in &mut config.costs {
        *cost = dec.read_i32()?;
    }
    budget(&config, lanes as usize)?;
    let count = dec.read_count_u32(V2_MAX_GENOMES.min(lanes as usize), "genome count")?;
    let mut genomes = BTreeMap::new();
    for _ in 0..count {
        let id = dec.read_u64()?;
        let genome = Genome::decode(dec.read_len_bytes_u32(MAX_GENOME_BYTES, "genome")?)?;
        check(genomes.insert(id, genome).is_none(), "duplicate VM genome")?;
    }
    let mut page = states(&mut dec, lanes as usize)?;
    let input_bytes = size_of::<u64>() + size_of::<[[i32; 16]; 4]>();
    check(
        dec.remaining() == page.states.len() * input_bytes,
        "invalid sensory input section",
    )?;
    let mut actions = CellActions::with_limit(config.max_actions_per_tick);
    let mut vm = GeneVm::with_fuel(config, 0);
    let mut enc = Encoder::new();
    enc.write_raw(REPLY);
    enc.write_raw(blake3::hash(&payload).as_bytes());
    for dto in &mut page.states {
        let genome = genomes
            .get(&dec.read_u64()?)
            .ok_or(SimError::Invariant("unknown VM genome"))?;
        let mut inputs = SenseInputs::new();
        for channels in [
            &mut inputs.channels,
            &mut inputs.gradients,
            &mut inputs.scan,
            &mut inputs.received_signals,
        ] {
            for value in channels {
                *value = dec.read_i32()?;
            }
        }
        check(
            dto.fuel >= 0 && dto.epigenome.len() <= MAX_GENES,
            "invalid VM input state",
        )?;
        let (cell_id, state) = vm_state_from_v2(dto)?;
        vm.state = state;
        let report = vm.run_tick_summary(genome, &inputs, &mut actions);
        *dto = vm_state_to_v2(cell_id, &vm.state);
        enc.write_u32(report.executed_instructions);
        enc.write_u32(report.faults);
        enc.write_count_u32(actions.as_slice().len(), V2_MAX_ACTIONS_PER_CELL, "actions")?;
        for intent in actions.as_slice() {
            action_intent_to_v2(intent).encode_into(&mut enc);
        }
        size(enc.len())?;
    }
    dec.finish()?;
    enc.write_len_bytes_u32(&page.encode_payload()?, MAX_VM_PAYLOAD_BYTES, "states")?;
    size(enc.len())?;
    Ok(VmReplyV1 {
        tick,
        worker,
        payload: enc.into_bytes(),
    })
}

pub(super) fn apply(
    reply: VmReplyV1,
    identity: &blake3::Hash,
    group: Vec<VmChunkTask<'_>>,
    config: &VmConfig,
    genomes: &GenomeStore,
    outputs: &mut Vec<VmChunkOutput>,
) -> Result<(), SimError> {
    size(reply.payload.len())?;
    let mut dec = Decoder::new(&reply.payload);
    check(
        dec.read_bytes(REPLY.len())? == REPLY
            && dec.read_bytes(blake3::OUT_LEN)? == identity.as_bytes(),
        "VM reply does not match request",
    )?;
    let start = outputs.len();
    for task in &group {
        let executed_instructions = dec.read_u32()?;
        let faults = dec.read_u32()?;
        let count = dec.read_count_u32(config.max_actions_per_tick, "actions")?;
        check(
            executed_instructions <= config.instructions_per_tick
                && faults <= executed_instructions
                && count <= executed_instructions as usize,
            "impossible VM instruction counts",
        )?;
        let mut actions = Vec::new();
        for _ in 0..count {
            actions.push(action_intent_from_v2(&ActionIntentV2::decode_from(
                &mut dec,
            )?));
        }
        outputs.push(VmChunkOutput {
            chunk_index: task.index,
            lanes: vec![VmLaneOut {
                executed_instructions,
                faults,
                fuel_after: 0,
                action_count: count as u32,
            }],
            actions,
        });
    }
    let page = states(&mut dec, group.len())?;
    dec.finish()?;
    for ((task, dto), output) in group
        .into_iter()
        .zip(page.states)
        .zip(&mut outputs[start..])
    {
        let cell = task.cells[0];
        let lane = &mut output.lanes[0];
        let genome = genomes
            .get(cell.genome)
            .ok_or(SimError::MissingGenome(cell.genome))?;
        check(
            dto.cell_id == cell.id.raw()
                && dto.tick == task.states[0].tick.wrapping_add(1)
                && dto.faults == task.states[0].faults.saturating_add(lane.faults)
                && dto.epigenome.len() == genome.genes.len()
                && (0..=cell.energy_raw.max(0)).contains(&dto.fuel),
            "invalid VM reply state",
        )?;
        lane.fuel_after = dto.fuel;
        task.states[0] = vm_state_from_v2(&dto)?.1;
    }
    Ok(())
}

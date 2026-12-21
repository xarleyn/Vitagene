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
const SENSE_BYTES: usize = size_of::<[[i32; 16]; 4]>();
const INPUT_BYTES: usize = size_of::<u64>() + SENSE_BYTES;
const MAX_LANES: usize = MAX_VM_PAYLOAD_BYTES / SENSE_BYTES;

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

fn read_config(dec: &mut Decoder<'_>) -> Result<VmConfig, SimError> {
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
    Ok(config)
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
    execute_payload(tick, worker, lanes, &payload)
}

pub(in crate::sim) fn execute_payload(
    tick: u64,
    worker: u8,
    lanes: u32,
    payload: &[u8],
) -> Result<VmReplyV1, SimError> {
    size(payload.len())?;
    let mut dec = Decoder::new(payload);
    check(
        tick > 0
            && worker < crate::regions::MAX_REGIONS
            && dec.read_bytes(REQUEST.len())? == REQUEST
            && dec.read_u64()? == tick
            && dec.read_u8()? == worker,
        "invalid VM request identity",
    )?;
    let config = read_config(&mut dec)?;
    budget(&config, lanes as usize)?;
    let count = dec.read_count_u32(V2_MAX_GENOMES.min(lanes as usize), "genome count")?;
    let mut genomes = BTreeMap::new();
    for _ in 0..count {
        let id = dec.read_u64()?;
        let genome = Genome::decode(dec.read_len_bytes_u32(MAX_GENOME_BYTES, "genome")?)?;
        check(genomes.insert(id, genome).is_none(), "duplicate VM genome")?;
    }
    let mut page = states(&mut dec, lanes as usize)?;
    check(
        dec.remaining() == page.states.len() * INPUT_BYTES,
        "invalid sensory input section",
    )?;
    let mut actions = CellActions::with_limit(config.max_actions_per_tick);
    let mut vm = GeneVm::with_fuel(config, 0);
    let mut enc = Encoder::new();
    enc.write_raw(REPLY);
    enc.write_raw(blake3::hash(payload).as_bytes());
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

fn summary(dec: &mut Decoder<'_>, config: &VmConfig) -> Result<(u32, u32, usize), SimError> {
    let executed = dec.read_u32()?;
    let faults = dec.read_u32()?;
    let count = dec.read_count_u32(config.max_actions_per_tick, "actions")?;
    check(
        executed <= config.instructions_per_tick
            && faults <= executed
            && count <= executed as usize,
        "impossible VM instruction counts",
    )?;
    Ok((executed, faults, count))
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
        let (executed_instructions, faults, count) = summary(&mut dec, config)?;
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

/// Reuse the canonical page verbatim. Its size may change on the first tick
/// of a genome or on a new VM fault, so retain the complete length prefix.
/// The clock, intern table and sensor inputs remain last-known values until
/// the coordinator sends corrections for the next scheduled activation.
pub(in crate::sim) fn resident_base(request: &[u8], reply: &[u8]) -> Option<Vec<u8>> {
    project(request, reply).ok()
}

fn project(request: &[u8], reply: &[u8]) -> Result<Vec<u8>, SimError> {
    size(request.len())?;
    size(reply.len())?;
    let mut input = Decoder::new(request);
    let mut output = Decoder::new(reply);
    check(
        input.read_bytes(REQUEST.len())? == REQUEST
            && input.read_u64()? != 0
            && input.read_u8()? < crate::regions::MAX_REGIONS
            && output.read_bytes(REPLY.len())? == REPLY
            && output.read_bytes(blake3::OUT_LEN)? == blake3::hash(request).as_bytes(),
        "invalid VM base identity",
    )?;
    let config = read_config(&mut input)?;
    let genome_count = input.read_count_u32(V2_MAX_GENOMES.min(MAX_LANES), "genome count")?;
    let mut genomes = Vec::new();
    for _ in 0..genome_count {
        let id = input.read_u64()?;
        check(
            genomes.last().is_none_or(|&(prev, _)| id > prev),
            "unordered VM genome table",
        )?;
        let bytes = input.read_len_bytes_u32(MAX_GENOME_BYTES, "genome")?;
        genomes.push((id, Genome::decode(bytes)?.genes.len()));
    }
    let prefix = input.position();
    let mut before = Decoder::new(input.read_len_bytes_u32(MAX_VM_PAYLOAD_BYTES, "states")?);
    check(
        before.read_u16()? == V2_SCHEMA_VERSION,
        "unsupported VM base page",
    )?;
    let lanes = before.read_count_u32(MAX_LANES, "lanes")?;
    budget(&config, lanes)?;
    check(
        lanes > 0 && genome_count <= lanes && input.remaining() == lanes * INPUT_BYTES,
        "invalid VM base input length",
    )?;
    let suffix = input.position();
    let mut faults = Vec::new();
    faults
        .try_reserve_exact(lanes)
        .map_err(|_| SimError::Invariant("VM lane allocation failed"))?;
    for _ in 0..lanes {
        let (_, new_faults, actions) = summary(&mut output, &config)?;
        faults.push(new_faults);
        for _ in 0..actions {
            ActionIntentV2::decode_from(&mut output)?;
        }
    }
    let start = output.position();
    let mut after = Decoder::new(output.read_len_bytes_u32(MAX_VM_PAYLOAD_BYTES, "states")?);
    output.finish()?;
    check(
        after.read_u16()? == V2_SCHEMA_VERSION && after.read_count_u32(lanes, "lanes")? == lanes,
        "invalid VM base output length",
    )?;
    let mut previous = None;
    for new_faults in faults {
        let (id, fuel, total, tick, _) = lane(&mut before)?;
        let (next_id, remaining, next_total, next_tick, genes) = lane(&mut after)?;
        let genome = input.read_u64()?;
        input.read_bytes(SENSE_BYTES)?;
        check(
            previous.is_none_or(|prev| prev < id)
                && id == next_id
                && (0..=fuel).contains(&remaining)
                && total.saturating_add(new_faults) == next_total
                && tick.wrapping_add(1) == next_tick
                && genomes
                    .binary_search_by_key(&genome, |g| g.0)
                    .is_ok_and(|idx| genomes[idx].1 == genes),
            "VM base lane does not match request",
        )?;
        previous = Some(id);
    }
    before.finish()?;
    after.finish()?;
    let len = prefix + (reply.len() - start) + (request.len() - suffix);
    size(len)?;
    let mut base = Vec::new();
    base.try_reserve_exact(len)
        .map_err(|_| SimError::Invariant("VM base allocation failed"))?;
    base.extend_from_slice(&request[..prefix]);
    base.extend_from_slice(&reply[start..]);
    base.extend_from_slice(&request[suffix..]);
    Ok(base)
}

// Walk the frozen VmStateV2 format without allocating register, memory or
// epigenome vectors per lane on both ends of a resident connection.
fn lane(dec: &mut Decoder<'_>) -> Result<(u64, i32, u32, u64, usize), SimError> {
    use vitagene_protocol::snapshot_v2::{V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT};
    let id = dec.read_u64()?;
    check(
        dec.read_u32()? as usize == V2_VM_REGISTER_COUNT,
        "invalid VM register count",
    )?;
    dec.read_bytes(V2_VM_REGISTER_COUNT * size_of::<i32>())?;
    check(
        dec.read_len_bytes_u32(V2_VM_MEMORY_BYTES, "memory")?.len() == V2_VM_MEMORY_BYTES,
        "invalid VM memory size",
    )?;
    dec.read_u32()?; // ip
    dec.read_u16()?; // active_gene
    let fuel = dec.read_i32()?;
    dec.read_bool()?; // eq
    dec.read_bool()?; // lt
    dec.read_bool()?; // gt
    let faults = dec.read_u32()?;
    if dec.read_option_tag()? {
        const LAST_FAULT_CODE: u8 = 4;
        check(dec.read_u8()? <= LAST_FAULT_CODE, "invalid VM fault")?;
    }
    dec.read_bool()?; // halted
    let marks = dec.read_len_bytes_u32(MAX_GENES, "epigenome")?;
    check(marks.iter().all(|&mark| mark <= 1), "invalid VM epigenome")?;
    Ok((id, fuel, faults, dec.read_u64()?, marks.len()))
}

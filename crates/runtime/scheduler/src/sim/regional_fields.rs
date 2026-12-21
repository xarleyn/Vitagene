//! Regional field tasks and barrier at the environment phase.
//!
//! Little-endian FLD1 carries full-height strips. FLD2 adds a row offset,
//! local height and two horizontal seams. Replies bind to the exact input.

use vitagene_chemistry::{
    Chemistry, MAX_EXTRA_SIGNAL_CHANNELS, StepReport,
    regions::{self, Flux, Layer, Output, Strip},
};
use vitagene_core::{Fx, Vec2};
use vitagene_signaling::SignalChannelRate;
use vitagene_world::{Boundary, FieldChannel, World};

use crate::{
    SimError,
    regions::{
        MAX_PAYLOAD_BYTES, MAX_STRIPS, RegionExecutor, RegionPhase, RegionTask, grid_owner, owner_x,
    },
};

const MAGIC: &[u8; 4] = b"FLD1";
const GRID_MAGIC: &[u8; 4] = b"FLD2";
const HEADER_BYTES: usize = MAGIC.len() + 8 + 8 * 4;
const GRID_HEADER_BYTES: usize = HEADER_BYTES + 2 * 4;
const MAX_CHANNELS: usize = FieldChannel::COUNT + MAX_EXTRA_SIGNAL_CHANNELS;
const RATE_BYTES: usize = 2 * 4;
const FLUX_BYTES: usize = 2 * 4;

/// Reserve both incoming and outgoing seams, one pair of rates per channel,
/// and (only with advection) one vector per owned cell. The reply replaces
/// rates with i64 sinks, drops flow/seams and has only a digest as its header.
fn max_width(
    height: usize,
    layers: usize,
    flow: bool,
    grid: bool,
    limit: usize,
) -> Result<usize, String> {
    if height == 0 || height > limit || !(1..=MAX_CHANNELS).contains(&layers) {
        return Err("недопустимые размеры полосы полей".into());
    }
    let per_layer = RATE_BYTES + 2 * FLUX_BYTES * height;
    let per_column = height * (layers * 4 + if flow { 8 } else { 0 })
        + if grid { 2 * FLUX_BYTES * layers } else { 0 };
    let max = limit
        .saturating_sub(if grid {
            GRID_HEADER_BYTES
        } else {
            HEADER_BYTES
        })
        .saturating_sub(layers.saturating_mul(per_layer))
        / per_column;
    if max == 0 {
        return Err("даже один столбец полей превышает лимит сообщения".into());
    }
    Ok(max)
}

struct Band {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    worker: usize,
    incoming: Vec<Vec<Flux>>,
}

fn bands(
    world: &World,
    layers: &[Layer<'_>],
    partitions: u8,
    side: u8,
    strength: Fx,
    limit: usize,
) -> Result<Vec<Band>, String> {
    let rows = u32::from(side.max(1));
    if side == 0 && !(1..=MAX_STRIPS).contains(&partitions)
        || side != 0
            && (!matches!(side, 3 | 5 | 7)
                || partitions != side * side
                || !world.width_cells().is_multiple_of(rows)
                || !world.height_cells().is_multiple_of(rows))
    {
        return Err("геометрия мира не соответствует сетке регионов".into());
    }
    if layers.is_empty() {
        return Ok(Vec::new());
    }
    let width = world.width_cells();
    let height = world.height_cells() / rows;
    let max = max_width(
        height as usize,
        layers.len(),
        strength.is_positive(),
        side != 0,
        limit,
    )? as u32;
    let mut bands = Vec::new();
    for row in 0..rows {
        let y = row * height;
        let owner = |x| {
            if side == 0 {
                usize::from(owner_x(i64::from(x), i64::from(width), partitions))
            } else {
                usize::from(grid_owner((x / (width / rows)) as u8, row as u8, side))
            }
        };
        let mut x = 0;
        while x < width {
            let worker = owner(x);
            let mut end = x + 1;
            while end < width && end - x < max && owner(end) == worker {
                end += 1;
            }
            let incoming = layers
                .iter()
                .map(|layer| layer.faces(x..end, y..y + height, world, strength))
                .collect();
            bands.push(Band {
                x,
                y,
                width: end - x,
                height,
                worker,
                incoming,
            });
            x = end;
        }
    }
    Ok(bands)
}

struct Expected {
    digest: blake3::Hash,
    /// Before plus net seam transfer for every active field in this strip.
    totals: Vec<i64>,
}

fn pack(
    world: &World,
    layers: &[Layer<'_>],
    strength: Fx,
    tick: u64,
    bands: &[Band],
    i: usize,
) -> (RegionTask, Option<Expected>) {
    let band = &bands[i];
    let config = world.config();
    // All tile rows split at identical X coordinates, including when a
    // region is subdivided to fit the transport budget.
    let cols = bands.len() / (config.height_cells / band.height) as usize;
    let right = &bands[i / cols * cols + (i + 1) % cols].incoming;
    let bottom = &bands[(i + cols) % bands.len()].incoming;
    let grid = band.height != config.height_cells;
    let cells = band.width as usize * band.height as usize;
    let channel_bytes = RATE_BYTES + 2 * FLUX_BYTES * band.incoming[0].len() + 4 * cells;
    let flow_bytes = if strength.is_positive() { 8 * cells } else { 0 };
    let header = if grid {
        GRID_HEADER_BYTES
    } else {
        HEADER_BYTES
    };
    let mut payload = Vec::with_capacity(header + layers.len() * channel_bytes + flow_bytes);
    let mut totals = Vec::with_capacity(layers.len());
    payload.extend_from_slice(if grid { GRID_MAGIC } else { MAGIC });
    payload.extend_from_slice(&tick.to_le_bytes());
    for word in [
        config.width_cells,
        config.height_cells,
        config.chunk_size,
        u32::from(config.boundary.is_toroidal()),
        band.x,
        band.width,
        strength.raw() as u32,
        layers.len() as u32,
    ] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    if grid {
        payload.extend_from_slice(&band.y.to_le_bytes());
        payload.extend_from_slice(&band.height.to_le_bytes());
    }
    let rows = || {
        (band.y..band.y + band.height).map(|row| {
            let start = row as usize * config.width_cells as usize + band.x as usize;
            start..start + band.width as usize
        })
    };
    if strength.is_positive() {
        for row in rows() {
            for v in &world.flow().data()[row] {
                payload.extend_from_slice(&v.x.raw().to_le_bytes());
                payload.extend_from_slice(&v.y.raw().to_le_bytes());
            }
        }
    }
    for (index, layer) in layers.iter().enumerate() {
        let net = |fluxes: &[Flux]| {
            fluxes
                .iter()
                .map(|f| i64::from(f.diffusion) + i64::from(f.advection))
                .sum::<i64>()
        };
        let incoming = &band.incoming[index];
        let right = &right[index][..band.height as usize];
        let bottom = &bottom[index][band.height as usize..];
        let mut total = net(incoming) - net(right) - net(bottom);
        payload.extend_from_slice(&layer.rates.diffusion_rate.raw().to_le_bytes());
        payload.extend_from_slice(&layer.rates.decay_rate.raw().to_le_bytes());
        for f in incoming.iter().chain(right).chain(bottom) {
            payload.extend_from_slice(&f.diffusion.to_le_bytes());
            payload.extend_from_slice(&f.advection.to_le_bytes());
        }
        for row in rows() {
            for v in &layer.current[row] {
                total += i64::from(v.raw());
                payload.extend_from_slice(&v.raw().to_le_bytes());
            }
        }
        totals.push(total);
    }
    let units = cells as u64;
    let digest = blake3::hash(&payload);
    (
        RegionTask { units, payload },
        Some(Expected { digest, totals }),
    )
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], String> {
    let (word, rest) = input.split_first_chunk().ok_or("оборван пакет полей")?;
    *input = rest;
    Ok(*word)
}

fn read_fx(input: &mut &[u8]) -> Result<Fx, String> {
    Ok(Fx::from_raw(i32::from_le_bytes(take(input)?)))
}

fn tag(request: blake3::Hash, reply: &[u8]) -> blake3::Hash {
    blake3::Hasher::new()
        .update(request.as_bytes())
        .update(reply)
        .finalize()
}

struct Layout {
    world_width: u32,
    world_height: u32,
    height: u32,
    chunk_size: u32,
    boundary: Boundary,
    x: u32,
    y: u32,
    width: u32,
    strength: Fx,
    count: usize,
    cells: usize,
    flow_count: usize,
}

impl Layout {
    fn header_bytes(&self) -> usize {
        if self.height == self.world_height {
            HEADER_BYTES
        } else {
            GRID_HEADER_BYTES
        }
    }

    fn face_count(&self) -> usize {
        self.height as usize
            + if self.height < self.world_height {
                self.width as usize
            } else {
                0
            }
    }

    fn layers_start(&self) -> usize {
        self.header_bytes() + 8 * self.flow_count
    }

    fn layer_bytes(&self) -> usize {
        RATE_BYTES + 2 * FLUX_BYTES * self.face_count() + 4 * self.cells
    }
}

/// Shared validation for execution and resident images. Do not allocate any
/// grid from the header until the exact encoded dimensions have been checked.
fn layout(payload: &[u8]) -> Result<Layout, String> {
    let mut input = payload;
    let grid = match &take::<4>(&mut input)? {
        MAGIC => false,
        GRID_MAGIC => true,
        _ => return Err("неизвестный формат полей".into()),
    };
    if payload.len() > MAX_PAYLOAD_BYTES || u64::from_le_bytes(take(&mut input)?) == 0 {
        return Err("неверный заголовок полей".into());
    }
    let mut word = || take(&mut input).map(u32::from_le_bytes);
    let world_width = word()?;
    let world_height = word()?;
    let chunk_size = word()?;
    let boundary = match word()? {
        0 => Boundary::Walled,
        1 => Boundary::Toroidal,
        _ => return Err("неизвестная граница мира".into()),
    };
    let x = word()?;
    let width = word()?;
    let strength = Fx::from_raw(word()? as i32);
    let count = word()? as usize;
    let (y, height) = if grid {
        (word()?, word()?)
    } else {
        (0, world_height)
    };
    if grid {
        let side = world_height
            .checked_div(height)
            .ok_or("нулевая высота региона")?;
        if !matches!(side, 3 | 5 | 7)
            || !world_height.is_multiple_of(height)
            || !world_width.is_multiple_of(side)
            || !y.is_multiple_of(height)
            || y >= world_height
            || world_width == 0
            || width > world_width / side - x % (world_width / side)
        {
            return Err("неверные границы прямоугольного региона".into());
        }
    }
    let rows = height as usize;
    if chunk_size == 0
        || width == 0
        || x.checked_add(width).is_none_or(|end| end > world_width)
        || !(Fx::ZERO..=Fx::ONE).contains(&strength)
        || width as usize > max_width(rows, count, strength.is_positive(), grid, MAX_PAYLOAD_BYTES)?
    {
        return Err("неверные границы полосы полей".into());
    }
    let cells = width as usize * rows;
    let flow_count = if strength.is_positive() { cells } else { 0 };
    let layout = Layout {
        world_width,
        world_height,
        height,
        chunk_size,
        boundary,
        x,
        y,
        width,
        strength,
        count,
        cells,
        flow_count,
    };
    if payload.len() != layout.layers_start() + count * layout.layer_bytes() {
        return Err("размер пакета полей не совпадает с геометрией".into());
    }
    for mut layer in payload[layout.layers_start()..].chunks_exact(layout.layer_bytes()) {
        for _ in 0..2 {
            if !(Fx::ZERO..=Fx::ONE).contains(&read_fx(&mut layer)?) {
                return Err("неверный коэффициент поля".into());
            }
        }
    }
    Ok(layout)
}

/// A split tile is keyed by its first cell. With full-height FLD1 strips
/// this reduces to the original X coordinate.
pub(crate) fn resident_band(request: &[u8]) -> Option<u32> {
    let shape = layout(request).ok()?;
    shape.y.checked_mul(shape.world_width)?.checked_add(shape.x)
}

fn verified_reply(reply: &[u8], digest: blake3::Hash, count: usize, cells: usize) -> Option<&[u8]> {
    let len = count * (8 + 4 * cells);
    if reply.len() != len + blake3::OUT_LEN {
        return None;
    }
    let (data, trailer) = reply.split_at(len);
    (tag(digest, data).as_bytes() == trailer).then_some(data)
}

/// Each block consists of signed Q16.16 words. Its length is bounded by the
/// transport limit, so even summing all extreme values fits in i64.
fn raw_total(bytes: &[u8]) -> i64 {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| i64::from(i32::from_le_bytes(*word)))
        .sum()
}

/// Advance only the owned field samples. Field jobs do not encode the cadence:
/// the next delta supplies the actual tick, new seams and all external edits.
pub(crate) fn resident_base(request: &[u8], reply: &[u8]) -> Option<Vec<u8>> {
    let shape = layout(request).ok()?;
    let data = verified_reply(reply, blake3::hash(request), shape.count, shape.cells)?;
    let start = shape.layers_start();
    let mut image = Vec::new();
    image.try_reserve_exact(request.len()).ok()?;
    image.extend_from_slice(&request[..start]);
    let seam_bytes = FLUX_BYTES * shape.face_count();
    let records = request[start..].chunks_exact(shape.layer_bytes());
    for (record, result) in records.zip(data.chunks_exact(8 + 4 * shape.cells)) {
        let (prefix, before) = record.split_at(RATE_BYTES + 2 * seam_bytes);
        let (incoming, outgoing) = prefix[RATE_BYTES..].split_at(seam_bytes);
        let (sink_bytes, after) = result.split_at(8);
        let sink = i64::from_le_bytes(sink_bytes.try_into().ok()?);
        if sink < 0
            || (sink != 0 && prefix[4..RATE_BYTES] == [0; 4])
            || raw_total(after).checked_add(sink)?
                != raw_total(before) + raw_total(incoming) - raw_total(outgoing)
        {
            return None;
        }
        image.extend_from_slice(prefix);
        image.extend_from_slice(after);
    }
    Some(image)
}

/// Execute only the owned cells. Check the exact encoded size before allocating.
pub(crate) fn execute(payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let shape = layout(payload)?;
    let mut input = &payload[shape.header_bytes()..];
    let faces = shape.face_count();
    let Layout {
        world_width,
        world_height,
        height,
        chunk_size,
        boundary,
        x,
        y,
        width,
        strength,
        count,
        cells,
        flow_count,
    } = shape;
    let mut flow = Vec::with_capacity(flow_count);
    for _ in 0..flow_count {
        flow.push(Vec2::new(read_fx(&mut input)?, read_fx(&mut input)?));
    }
    let strip = Strip {
        world_width,
        height,
        chunk_size,
        boundary,
        x,
        width,
        strength,
        flow: &flow,
    };
    let mut reply = Vec::with_capacity(blake3::OUT_LEN + count * (8 + 4 * cells));
    let mut seams = vec![Flux::default(); 2 * faces];
    let mut values = vec![Fx::ZERO; cells];
    for _ in 0..count {
        let rates = SignalChannelRate::new(read_fx(&mut input)?, read_fx(&mut input)?);
        for f in &mut seams {
            f.diffusion = i32::from_le_bytes(take(&mut input)?);
            f.advection = i32::from_le_bytes(take(&mut input)?);
        }
        for value in &mut values {
            *value = read_fx(&mut input)?;
        }
        let result = strip.solve_region(
            &values,
            rates,
            y,
            world_height,
            &seams[..faces],
            &seams[faces..],
        )?;
        reply.extend_from_slice(&result.sink.to_le_bytes());
        for v in result.values {
            reply.extend_from_slice(&v.raw().to_le_bytes());
        }
    }
    reply.extend_from_slice(tag(blake3::hash(payload), &reply).as_bytes());
    Ok(reply)
}

fn unpack(
    reply: &[u8],
    expected: &Expected,
    band: &Band,
    world: &World,
    outputs: &mut [Output],
) -> Result<(), String> {
    let count = band.width as usize * band.height as usize;
    let mut data = verified_reply(reply, expected.digest, outputs.len(), count)
        .ok_or("ответ полей повреждён или относится к другому заданию")?;
    for (output, total) in outputs.iter_mut().zip(&expected.totals) {
        let sink = i64::from_le_bytes(take(&mut data)?);
        if sink < 0 {
            return Err("отрицательный сток поля".into());
        }
        output.sink = output
            .sink
            .checked_add(sink)
            .ok_or("переполнение стока поля")?;
        let mut after = 0i64;
        for row in output
            .values
            .chunks_exact_mut(world.width_cells() as usize)
            .skip(band.y as usize)
            .take(band.height as usize)
        {
            for value in &mut row[band.x as usize..(band.x + band.width) as usize] {
                *value = read_fx(&mut data)?;
                after += i64::from(value.raw());
            }
        }
        if after.checked_add(sink) != Some(*total) {
            return Err("нарушен баланс поля в полосе".into());
        }
    }
    Ok(())
}

pub(super) fn step(
    chemistry: &mut Chemistry,
    world: &mut World,
    tick: u64,
    executor: &mut dyn RegionExecutor,
) -> Result<StepReport, SimError> {
    distributed(chemistry, world, tick, executor, MAX_PAYLOAD_BYTES)
}

fn distributed(
    chemistry: &mut Chemistry,
    world: &mut World,
    tick: u64,
    executor: &mut dyn RegionExecutor,
    limit: usize,
) -> Result<StepReport, SimError> {
    let partitions = executor.partitions();
    let strength = chemistry.config().advection_strength;
    let layers = regions::layers(chemistry, world)?;
    let bands = bands(
        world,
        &layers,
        partitions,
        executor.grid_side(),
        strength,
        limit,
    )
    .map_err(SimError::VmTransport)?;
    let mut assigned = vec![Vec::new(); partitions as usize];
    for (index, band) in bands.iter().enumerate() {
        assigned[band.worker].push(index);
    }
    let rounds = assigned
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or_default()
        .max(1);
    let mut outputs: Vec<_> = layers
        .iter()
        .map(|l| Output {
            values: vec![Fx::ZERO; l.current.len()],
            sink: 0,
        })
        .collect();
    for round in 0..rounds {
        let (tasks, expected): (Vec<_>, Vec<_>) = assigned
            .iter()
            .map(|indices| match indices.get(round) {
                Some(&i) => pack(world, &layers, strength, tick, &bands, i),
                None => (
                    RegionTask {
                        units: 0,
                        payload: Vec::new(),
                    },
                    None,
                ),
            })
            .unzip();
        let replies = executor
            .submit(tick, RegionPhase::Fields, tasks)
            .map_err(SimError::VmTransport)?;
        if replies.len() != assigned.len() {
            return Err(SimError::VmTransport(
                "неполный набор ответов по полям".into(),
            ));
        }
        for (worker, reply) in replies.iter().enumerate() {
            if let Some(&i) = assigned[worker].get(round) {
                let expected = expected[worker]
                    .as_ref()
                    .ok_or(SimError::Invariant("missing field assignment"))?;
                unpack(reply, expected, &bands[i], world, &mut outputs)
                    .map_err(SimError::VmTransport)?;
            } else if !reply.is_empty() {
                return Err(SimError::VmTransport("лишний ответ по полям".into()));
            }
        }
    }
    Ok(regions::commit(chemistry, world, &outputs)?)
}

#[cfg(test)]
#[path = "../../tests/unit/regional_fields.rs"]
mod tests;

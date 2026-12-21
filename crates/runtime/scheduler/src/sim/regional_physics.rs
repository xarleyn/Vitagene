//! Regional collision and integration batches. No worker gets mutable world
//! state. The coordinator stages every reply before applying a complete step.

use super::*;
use crate::regions::{
    MAX_PAYLOAD_BYTES, MAX_REGIONS, RegionExecutor, RegionPhase, RegionTask, grid_owner, owner_xy,
};
use vitagene_physics::{
    Bond, BondBreakCause, BondRuptureEvent, PhysicsRemainders, PhysicsStepReport,
    regional::{BondResult, ForceRegion, PairResults, displaced, motion},
};
use vitagene_protocol::{Decoder, Encoder};
use vitagene_world::Boundary;

#[cfg(test)]
#[path = "../../tests/unit/regional_physics.rs"]
mod tests;

const PAIRS: u32 = u32::from_le_bytes(*b"VGP1");
const MOTION: u32 = u32::from_le_bytes(*b"VGM1");
const SAMPLE_BYTES: usize = 8 + 1 + 8 + 8 + 4;
const BOND_BYTES: usize = 3 * 8 + 4 * 4;
const CONTACT_BYTES: usize = 2 * 8 + 8;
const MOTION_BYTES: usize = 8 + 8 + 4 + 16 + 8 + 8;
const NO_BREAK: u8 = 0;
const RUPTURE: u8 = 1;
const OVERSTRAIN: u8 = 2;

fn check(condition: bool, message: &'static str) -> Result<(), SimError> {
    if condition {
        Ok(())
    } else {
        Err(SimError::Invariant(message))
    }
}

fn vec2(enc: &mut Encoder, value: Vec2) {
    enc.write_i32(value.x.raw());
    enc.write_i32(value.y.raw());
}

fn read_vec(dec: &mut Decoder<'_>) -> Result<Vec2, SimError> {
    Ok(Vec2::new(
        Fx::from_raw(dec.read_i32()?),
        Fx::from_raw(dec.read_i32()?),
    ))
}

fn carries(enc: &mut Encoder, r: PhysicsRemainders) {
    for v in [r.pos_x, r.pos_y, r.vel_x, r.vel_y] {
        enc.write_u32(v);
    }
}

fn read_carries(dec: &mut Decoder<'_>, hz: u32) -> Result<PhysicsRemainders, SimError> {
    let r = PhysicsRemainders {
        pos_x: dec.read_u32()?,
        pos_y: dec.read_u32()?,
        vel_x: dec.read_u32()?,
        vel_y: dec.read_u32()?,
    };
    check(
        r.pos_x.max(r.pos_y).max(r.vel_x).max(r.vel_y) < hz,
        "invalid physics carry",
    )?;
    Ok(r)
}

fn count(dec: &mut Decoder<'_>, width: usize) -> Result<usize, SimError> {
    let n = dec.read_count_u32(MAX_PAYLOAD_BYTES / width, "physics records")?;
    dec.ensure_remaining(n * width)?;
    Ok(n)
}

fn header(kind: u32, tick: Tick, worker: usize, config: &PhysicsConfig) -> Encoder {
    let mut enc = Encoder::new();
    enc.write_u32(kind);
    enc.write_u64(tick.get());
    enc.write_u8(worker as u8);
    enc.write_u16(config.solver_version);
    enc.write_u32(config.tick_hz);
    for v in [
        config.min_radius,
        config.max_radius,
        config.contact_stiffness,
        config.contact_damping,
        config.drag,
        config.max_speed,
        config.max_acceleration,
        config.neighbor_search_radius,
        config.bond_overstrain_ratio,
        config.bond_rupture_ratio,
    ] {
        enc.write_i32(v.raw());
    }
    enc.write_u32(config.bond_overstrain_ticks);
    enc
}

fn read_config(dec: &mut Decoder<'_>) -> Result<PhysicsConfig, SimError> {
    let config = PhysicsConfig {
        solver_version: dec.read_u16()?,
        tick_hz: dec.read_u32()?,
        min_radius: Fx::from_raw(dec.read_i32()?),
        max_radius: Fx::from_raw(dec.read_i32()?),
        contact_stiffness: Fx::from_raw(dec.read_i32()?),
        contact_damping: Fx::from_raw(dec.read_i32()?),
        drag: Fx::from_raw(dec.read_i32()?),
        max_speed: Fx::from_raw(dec.read_i32()?),
        max_acceleration: Fx::from_raw(dec.read_i32()?),
        neighbor_search_radius: Fx::from_raw(dec.read_i32()?),
        bond_overstrain_ratio: Fx::from_raw(dec.read_i32()?),
        bond_rupture_ratio: Fx::from_raw(dec.read_i32()?),
        bond_overstrain_ticks: dec.read_u32()?,
        ..PhysicsConfig::default()
    };
    config
        .validate()
        .map_err(vitagene_physics::PhysicsError::from)?;
    Ok(config)
}

pub(crate) fn execute(payload: &[u8]) -> Result<Vec<u8>, String> {
    run(payload).map_err(|e| e.to_string())
}

/// Project the worker's result onto the input layout. Clock and topology
/// are corrected by the next authoritative request. An unchanged projection
/// lets the caller retain the old buffer directly.
pub(super) fn resident_base(request: &[u8], reply: &[u8]) -> Option<Vec<u8>> {
    if request.len() > MAX_PAYLOAD_BYTES
        || reply.len() > MAX_PAYLOAD_BYTES
        || !reply.starts_with(blake3::hash(request).as_bytes())
    {
        return None;
    }
    let mut dec = Decoder::new(request);
    let mut answer = Decoder::new(&reply[blake3::OUT_LEN..]);
    let kind = dec.read_u32().ok()?;
    if dec.read_u64().ok()? == 0 || dec.read_u8().ok()? >= MAX_REGIONS {
        return None;
    }
    let config = read_config(&mut dec).ok()?;
    let base = match kind {
        MOTION => resident_motion(request, &mut dec, &mut answer, &config),
        PAIRS => resident_bonds(request, &mut dec, &mut answer),
        _ => return None,
    }
    .ok()??;
    dec.finish().ok()?;
    answer.finish().ok()?;
    Some(base)
}

fn resident_prefix(request: &[u8], length: usize) -> Result<Vec<u8>, SimError> {
    let mut image = Vec::new();
    image
        .try_reserve_exact(request.len())
        .map_err(|_| SimError::Invariant("resident physics allocation failed"))?;
    image.extend_from_slice(&request[..length]);
    Ok(image)
}

fn resident_motion(
    request: &[u8],
    dec: &mut Decoder<'_>,
    answer: &mut Decoder<'_>,
    config: &PhysicsConfig,
) -> Result<Option<Vec<u8>>, SimError> {
    let mut base = None;
    for _ in 0..count(dec, MOTION_BYTES)? {
        let id = CellId(dec.read_u64()?);
        let velocity_at = dec.position();
        let old_velocity = read_vec(dec)?;
        let velocity_end = dec.position();
        let mass = dec.read_i32()?;
        check(mass > 0, "invalid resident body mass")?;
        let carries_at = dec.position();
        let old = read_carries(dec, config.tick_hz)?;
        let carries_end = dec.position();
        let mut updated = answer.clone();
        let (velocity, remainders, _, _) = read_motion(answer, id, old, config.tick_hz)?;
        dec.read_bytes(2 * size_of::<[i32; 2]>())?; // Flow and force.
        if velocity != old_velocity || remainders != old {
            if base.is_none() {
                base = Some(resident_prefix(request, request.len())?);
            }
            if let Some(bytes) = &mut base {
                updated.read_u64()?; // Already checked by read_motion.
                for span in [velocity_at..velocity_end, carries_at..carries_end] {
                    let value = updated.read_bytes(span.len())?;
                    bytes[span].copy_from_slice(value);
                }
            }
        }
    }
    read_heat(answer)?;
    Ok(base)
}

fn resident_bonds(
    request: &[u8],
    dec: &mut Decoder<'_>,
    answer: &mut Decoder<'_>,
) -> Result<Option<Vec<u8>>, SimError> {
    let extent = read_vec(dec)?;
    check(
        extent.x > Fx::ZERO && extent.y > Fx::ZERO,
        "invalid resident extent",
    )?;
    dec.read_bool()?;
    let maximum = dec.read_i32()?;
    let samples = count(dec, SAMPLE_BYTES)?;
    check(samples == 0 || maximum > 0, "invalid resident radius")?;
    dec.read_bytes(samples * SAMPLE_BYTES)?;
    let count_at = dec.position();
    let bonds = count(dec, BOND_BYTES)?;
    if bonds == 0 {
        return Ok(None);
    }
    read_heat(answer)?;
    read_heat(answer)?;
    check(
        answer.read_u32()? as usize == bonds,
        "invalid resident bond count",
    )?;
    let mut base = None;
    let mut kept = 0u32;
    for _ in 0..bonds {
        let start = dec.position();
        let id = BondId(dec.read_u64()?);
        dec.read_bytes(BOND_BYTES - size_of::<u64>() - size_of::<u32>())?;
        let strain_at = dec.position();
        let previous = dec.read_u32()?;
        let result = read_bond(answer, id)?;
        if base.is_none() && (result.strain_ticks != previous || result.cause.is_some()) {
            base = Some(resident_prefix(request, start)?);
        }
        if result.cause.is_some() {
            continue;
        }
        kept += 1;
        if let Some(bytes) = &mut base {
            bytes.extend_from_slice(&request[start..strain_at]);
            bytes.extend_from_slice(&result.strain_ticks.to_le_bytes());
        }
    }
    let contacts = count(answer, CONTACT_BYTES)?;
    answer.read_bytes(contacts * CONTACT_BYTES)?;
    Ok(base.map(|mut bytes| {
        bytes[count_at..count_at + size_of::<u32>()].copy_from_slice(&kept.to_le_bytes());
        bytes
    }))
}

fn run(payload: &[u8]) -> Result<Vec<u8>, SimError> {
    check(
        payload.len() <= MAX_PAYLOAD_BYTES,
        "oversized physics request",
    )?;
    let mut dec = Decoder::new(payload);
    let kind = dec.read_u32()?;
    check(
        dec.read_u64()? > 0 && dec.read_u8()? < MAX_REGIONS,
        "invalid physics assignment",
    )?;
    let config = read_config(&mut dec)?;
    let mut enc = Encoder::new();
    enc.write_raw(blake3::hash(payload).as_bytes());
    match kind {
        PAIRS => solve_pairs(&mut dec, &mut enc, &config)?,
        MOTION => integrate_region(&mut dec, &mut enc, &config)?,
        _ => return Err(SimError::Invariant("unknown physics phase")),
    }
    dec.finish()?;
    check(enc.len() <= MAX_PAYLOAD_BYTES, "oversized physics reply")?;
    Ok(enc.into_bytes())
}

fn solve_pairs(
    dec: &mut Decoder<'_>,
    enc: &mut Encoder,
    config: &PhysicsConfig,
) -> Result<(), SimError> {
    let extent = read_vec(dec)?;
    let boundary = if dec.read_bool()? {
        Boundary::Toroidal
    } else {
        Boundary::Walled
    };
    let max_radius = Fx::from_raw(dec.read_i32()?);
    let samples = count(dec, SAMPLE_BYTES)?;
    let mut region = ForceRegion {
        extent,
        boundary,
        max_radius,
        bodies: Vec::with_capacity(samples),
        owned: Vec::with_capacity(samples),
        bonds: Vec::new(),
    };
    for _ in 0..samples {
        let id = CellId(dec.read_u64()?);
        region.owned.push(dec.read_bool()?);
        let pos = read_vec(dec)?;
        let relative = read_vec(dec)?;
        let radius = Fx::from_raw(dec.read_i32()?);
        region
            .bodies
            .push(PhysicsBody::new(id, pos, radius, Fx::ONE).with_velocity(relative));
    }
    let n = count(dec, BOND_BYTES)?;
    for _ in 0..n {
        region.bonds.push(Bond {
            bond_id: BondId(dec.read_u64()?),
            cell_a: CellId(dec.read_u64()?),
            cell_b: CellId(dec.read_u64()?),
            slot_a: 0,
            slot_b: 0,
            rest_length: Fx::from_raw(dec.read_i32()?),
            stiffness: Fx::from_raw(dec.read_i32()?),
            damping: Fx::from_raw(dec.read_i32()?),
            strain_ticks: dec.read_u32()?,
        });
    }
    check(dec.is_empty(), "trailing physics pair data")?;
    let result = region
        .solve(config, MAX_PAYLOAD_BYTES / CONTACT_BYTES)
        .map_err(SimError::Invariant)?;
    enc.write_i32(result.bond_heat.raw());
    enc.write_i32(result.contact_heat.raw());
    enc.write_u32(result.bonds.len() as u32);
    for bond in result.bonds {
        enc.write_u64(bond.id.raw());
        enc.write_u32(bond.strain_ticks);
        enc.write_u8(match bond.cause {
            None => NO_BREAK,
            Some(BondBreakCause::Rupture) => RUPTURE,
            Some(BondBreakCause::Overstrain) => OVERSTRAIN,
            _ => return Err(SimError::Invariant("invalid regional rupture cause")),
        });
        vec2(enc, bond.force_a);
    }
    enc.write_u32(result.contacts.len() as u32);
    for (a, b, force) in result.contacts {
        enc.write_u64(a.raw());
        enc.write_u64(b.raw());
        vec2(enc, force);
    }
    Ok(())
}

fn integrate_region(
    dec: &mut Decoder<'_>,
    enc: &mut Encoder,
    config: &PhysicsConfig,
) -> Result<(), SimError> {
    let n = count(dec, MOTION_BYTES)?;
    let mut heat = Fx::ZERO;
    for _ in 0..n {
        let id = CellId(dec.read_u64()?);
        let vel = read_vec(dec)?;
        let mass = Fx::from_raw(dec.read_i32()?);
        let mut body = PhysicsBody::new(id, Vec2::ZERO, Fx::ONE, mass).with_velocity(vel);
        body.remainders = read_carries(dec, config.tick_hz)?;
        let flow = read_vec(dec)?;
        let force = read_vec(dec)?;
        let (dx, dy, drag) = motion(&mut body, flow, force, config).map_err(SimError::Invariant)?;
        heat = heat.saturating_add(drag);
        enc.write_u64(id.raw());
        vec2(enc, body.vel);
        carries(enc, body.remainders);
        enc.write_i64(dx);
        enc.write_i64(dy);
    }
    enc.write_i32(heat.raw());
    Ok(())
}

#[derive(Default)]
struct Region {
    owned: Vec<usize>,
    samples: BTreeMap<CellId, usize>,
    bonds: Vec<Bond>,
}

struct Plan<'a> {
    world: &'a World,
    config: &'a PhysicsConfig,
    tick: Tick,
    groups: Vec<Region>,
    live: BTreeMap<CellId, usize>,
    owners: Vec<usize>,
    flows: Vec<Vec2>,
    max_radius: Fx,
}

impl<'a> Plan<'a> {
    fn new(
        world: &'a World,
        bodies: &[PhysicsBody],
        config: &'a PhysicsConfig,
        tick: Tick,
        partitions: u8,
        side: u8,
    ) -> Result<Self, SimError> {
        config
            .validate()
            .map_err(vitagene_physics::PhysicsError::from)?;
        check(
            (1..=MAX_REGIONS).contains(&partitions),
            "invalid regional partition count",
        )?;
        let mut groups = (0..partitions)
            .map(|_| Region::default())
            .collect::<Vec<_>>();
        let mut live = BTreeMap::new();
        let mut owners = vec![0; bodies.len()];
        let mut flows = vec![Vec2::ZERO; bodies.len()];
        let mut max_radius = Fx::ZERO;
        let width = i64::from(world.world_width().raw());
        let height = i64::from(world.world_height().raw());
        let has_flow = world.flow().data().iter().any(|v| *v != Vec2::ZERO);
        for (i, body) in bodies.iter().enumerate() {
            if !body.alive {
                continue;
            }
            check(
                body.radius > Fx::ZERO && body.mass > Fx::ZERO,
                "invalid regional body",
            )?;
            check(live.insert(body.id, i).is_none(), "duplicate regional body")?;
            max_radius = max_radius.max(body.radius);
            if has_flow {
                flows[i] = world.sample_flow(body.pos);
            }
            let x = i64::from(body.pos.x.raw());
            let y = i64::from(body.pos.y.raw());
            owners[i] = usize::from(owner_xy(x, y, width, height, partitions, side));
            groups[owners[i]].owned.push(i);
        }
        // Test the halo independently on both axes, including diagonal
        // neighbours and both images of each periodic seam.
        let cols = if side == 0 { partitions } else { side };
        let rows = side.max(1);
        let overlaps = |p: i32, reach: i64, size: i64, part: u8, count: u8| {
            let scale = i64::from(count);
            let edge = i64::from(part) * size;
            let point = i64::from(p) * scale;
            let span = reach * scale;
            let hit = |v: i64| v + span >= edge && v - span <= edge + size;
            hit(point)
                || (world.boundary() == Boundary::Toroidal
                    && (hit(point - size * scale) || hit(point + size * scale)))
        };
        for (&id, &index) in &live {
            let body = &bodies[index];
            let reach = i64::from(body.radius.raw()) + i64::from(max_radius.raw());
            for row in 0..rows {
                if rows > 1 && !overlaps(body.pos.y.raw(), reach, height, row, rows) {
                    continue;
                }
                for col in 0..cols {
                    if overlaps(body.pos.x.raw(), reach, width, col, cols) {
                        let slot = if side == 0 {
                            col
                        } else {
                            grid_owner(col, row, side)
                        };
                        let group = &mut groups[usize::from(slot)];
                        if !group.owned.is_empty() {
                            group.samples.insert(id, index);
                        }
                    }
                }
            }
        }
        Ok(Self {
            world,
            config,
            tick,
            groups,
            live,
            owners,
            flows,
            max_radius,
        })
    }

    fn pair_task(&self, worker: usize, bodies: &[PhysicsBody]) -> Result<RegionTask, SimError> {
        let group = &self.groups[worker];
        let mut enc = header(PAIRS, self.tick, worker, self.config);
        vec2(&mut enc, self.world.world_size());
        enc.write_bool(self.world.boundary() == Boundary::Toroidal);
        enc.write_i32(self.max_radius.raw());
        enc.write_count_u32(
            group.samples.len(),
            MAX_PAYLOAD_BYTES / SAMPLE_BYTES,
            "physics samples",
        )?;
        for &idx in group.samples.values() {
            let body = &bodies[idx];
            enc.write_u64(body.id.raw());
            enc.write_bool(self.owners[idx] == worker);
            vec2(&mut enc, body.pos);
            vec2(&mut enc, body.vel.saturating_sub(self.flows[idx]));
            enc.write_i32(body.radius.raw());
        }
        enc.write_count_u32(
            group.bonds.len(),
            MAX_PAYLOAD_BYTES / BOND_BYTES,
            "physics bonds",
        )?;
        for b in &group.bonds {
            enc.write_u64(b.bond_id.raw());
            enc.write_u64(b.cell_a.raw());
            enc.write_u64(b.cell_b.raw());
            enc.write_i32(b.rest_length.raw());
            enc.write_i32(b.stiffness.raw());
            enc.write_i32(b.damping.raw());
            enc.write_u32(b.strain_ticks);
        }
        Ok(RegionTask {
            units: group.owned.len() as u64,
            payload: enc.into_bytes(),
        })
    }

    fn motion_task(
        &self,
        worker: usize,
        bodies: &[PhysicsBody],
        forces: &[Vec2],
    ) -> Result<RegionTask, SimError> {
        let owned = &self.groups[worker].owned;
        let mut enc = header(MOTION, self.tick, worker, self.config);
        enc.write_count_u32(
            owned.len(),
            MAX_PAYLOAD_BYTES / MOTION_BYTES,
            "physics bodies",
        )?;
        for &idx in owned {
            let body = &bodies[idx];
            enc.write_u64(body.id.raw());
            vec2(&mut enc, body.vel);
            enc.write_i32(body.mass.raw());
            carries(&mut enc, body.remainders);
            vec2(&mut enc, self.flows[idx]);
            vec2(&mut enc, forces[idx]);
        }
        Ok(RegionTask {
            units: owned.len() as u64,
            payload: enc.into_bytes(),
        })
    }

    fn exchange(
        &self,
        executor: &mut dyn RegionExecutor,
        task: impl Fn(usize) -> Result<RegionTask, SimError>,
    ) -> Result<Vec<Vec<u8>>, SimError> {
        let tasks = (0..self.groups.len())
            .map(task)
            .collect::<Result<Vec<_>, _>>()?;
        check(
            tasks.iter().all(|t| t.payload.len() <= MAX_PAYLOAD_BYTES),
            "oversized regional physics task",
        )?;
        let ids: Vec<_> = tasks.iter().map(|t| blake3::hash(&t.payload)).collect();
        let replies = executor
            .submit(self.tick.get(), RegionPhase::Physics, tasks)
            .map_err(SimError::VmTransport)?;
        check(replies.len() == ids.len(), "missing regional physics reply")?;
        for (reply, id) in replies.iter().zip(ids) {
            check(
                reply.len() <= MAX_PAYLOAD_BYTES && reply.starts_with(id.as_bytes()),
                "mismatched regional physics reply",
            )?;
        }
        Ok(replies)
    }

    fn pairs(
        &self,
        worker: usize,
        reply: &[u8],
        results: &mut PairResults,
    ) -> Result<(), SimError> {
        let group = &self.groups[worker];
        let mut dec = Decoder::new(&reply[blake3::OUT_LEN..]);
        results.bond_heat = results.bond_heat.saturating_add(read_heat(&mut dec)?);
        results.contact_heat = results.contact_heat.saturating_add(read_heat(&mut dec)?);
        check(
            dec.read_u32()? as usize == group.bonds.len(),
            "missing regional bond",
        )?;
        for b in &group.bonds {
            results.bonds.push(read_bond(&mut dec, b.bond_id)?);
        }
        let mut previous = None;
        for _ in 0..count(&mut dec, CONTACT_BYTES)? {
            let (a, b) = (CellId(dec.read_u64()?), CellId(dec.read_u64()?));
            check(
                a < b
                    && previous.is_none_or(|key| key < (a, b))
                    && self.live.get(&a).is_some_and(|&i| self.owners[i] == worker)
                    && group.samples.contains_key(&b),
                "invalid regional contact owner or order",
            )?;
            previous = Some((a, b));
            results.contacts.push((a, b, read_vec(&mut dec)?));
        }
        Ok(dec.finish()?)
    }
}

fn read_bond(dec: &mut Decoder<'_>, id: BondId) -> Result<BondResult, SimError> {
    check(dec.read_u64()? == id.raw(), "unexpected regional bond id")?;
    let strain_ticks = dec.read_u32()?;
    let cause = match dec.read_u8()? {
        NO_BREAK => None,
        RUPTURE => Some(BondBreakCause::Rupture),
        OVERSTRAIN => Some(BondBreakCause::Overstrain),
        _ => return Err(SimError::Invariant("invalid regional bond cause")),
    };
    let force_a = read_vec(dec)?;
    check(
        cause.is_none() || force_a == Vec2::ZERO,
        "broken bond retained a force",
    )?;
    Ok(BondResult {
        id,
        strain_ticks,
        cause,
        force_a,
    })
}

fn read_motion(
    dec: &mut Decoder<'_>,
    id: CellId,
    old: PhysicsRemainders,
    hz: u32,
) -> Result<(Vec2, PhysicsRemainders, i64, i64), SimError> {
    check(id.raw() == dec.read_u64()?, "invalid regional body id")?;
    let velocity = read_vec(dec)?;
    let remainders = read_carries(dec, hz)?;
    let (dx, dy) = (dec.read_i64()?, dec.read_i64()?);
    let valid = |d: i64, old: u32, new: u32, speed: Fx| {
        i128::from(d) * i128::from(hz) + i128::from(new)
            == i128::from(old) + i128::from(speed.raw())
    };
    check(
        valid(dx, old.pos_x, remainders.pos_x, velocity.x)
            && valid(dy, old.pos_y, remainders.pos_y, velocity.y),
        "inconsistent regional displacement",
    )?;
    Ok((velocity, remainders, dx, dy))
}

fn read_heat(dec: &mut Decoder<'_>) -> Result<Fx, SimError> {
    let value = Fx::from_raw(dec.read_i32()?);
    check(value >= Fx::ZERO, "negative regional heat")?;
    Ok(value)
}

fn rupture(tick: Tick, bond: &Bond, cause: BondBreakCause, strain_ticks: u32) -> BondRuptureEvent {
    BondRuptureEvent {
        tick,
        bond_id: bond.bond_id,
        cell_a: bond.cell_a,
        cell_b: bond.cell_b,
        cause,
        strain_ticks,
    }
}

pub(super) fn step(
    world: &World,
    bodies: &mut [PhysicsBody],
    bonds: &mut BondStore,
    config: &PhysicsConfig,
    tick: Tick,
    executor: &mut dyn RegionExecutor,
) -> Result<PhysicsStepReport, SimError> {
    let mut plan = Plan::new(
        world,
        bodies,
        config,
        tick,
        executor.partitions(),
        executor.grid_side(),
    )?;
    let mut report = PhysicsStepReport {
        tick,
        body_count: bodies.len() as u32,
        alive_count: plan.live.len() as u32,
        flow_applied: true,
        ..PhysicsStepReport::default()
    };
    for (_, bond) in bonds.iter() {
        let (Some(&a), Some(&b)) = (plan.live.get(&bond.cell_a), plan.live.get(&bond.cell_b))
        else {
            report.ruptured_bonds.push(rupture(
                tick,
                bond,
                BondBreakCause::Death,
                bond.strain_ticks,
            ));
            continue;
        };
        let group = &mut plan.groups[plan.owners[a]];
        group.samples.insert(bond.cell_b, b);
        group.bonds.push(*bond);
    }
    let mut results = PairResults::default();
    let replies = plan.exchange(executor, |worker| plan.pair_task(worker, bodies))?;
    for (worker, reply) in replies.into_iter().enumerate() {
        plan.pairs(worker, &reply, &mut results)?;
    }
    let mut forces = vec![Vec2::ZERO; bodies.len()];
    let mut active = BTreeSet::new();
    // Saturation is not associative. Restore the exact local order before
    // adding anything, including forces from pairs crossing region boundaries.
    results.bonds.sort_unstable_by_key(|r| r.id);
    for r in &results.bonds {
        let b = bonds
            .get(r.id)
            .ok_or(SimError::Invariant("missing regional bond"))?;
        if let Some(cause) = r.cause {
            report
                .ruptured_bonds
                .push(rupture(tick, b, cause, r.strain_ticks));
            continue;
        }
        let (a, b) = (plan.live[&b.cell_a], plan.live[&b.cell_b]);
        active.insert((a, b));
        forces[a] = forces[a].saturating_add(r.force_a);
        forces[b] = forces[b].saturating_sub(r.force_a);
    }
    report.active_bonds = active.len() as u32;
    report.bond_heat = results.bond_heat;
    report.contact_heat = results.contact_heat;
    report.contact_pairs = results.contacts.len() as u32;
    results.contacts.sort_unstable_by_key(|&(a, b, _)| (a, b));
    for (a, b, force) in results.contacts {
        let (i, j) = (plan.live[&a], plan.live[&b]);
        check(
            !active.contains(&(i, j)),
            "regional contact duplicates a bond",
        )?;
        forces[i] = forces[i].saturating_sub(force);
        forces[j] = forces[j].saturating_add(force);
    }
    let replies = plan.exchange(executor, |worker| plan.motion_task(worker, bodies, &forces))?;
    let mut staged = Vec::with_capacity(plan.live.len());
    for (group, reply) in plan.groups.iter().zip(replies) {
        let mut dec = Decoder::new(&reply[blake3::OUT_LEN..]);
        for &i in &group.owned {
            let mut body = bodies[i];
            let (velocity, remainders, dx, dy) =
                read_motion(&mut dec, body.id, body.remainders, config.tick_hz)?;
            body.vel = velocity;
            body.remainders = remainders;
            body.pos = displaced(world, body.pos, dx, dy, config);
            staged.push((i, body));
        }
        report.drag_heat = report.drag_heat.saturating_add(read_heat(&mut dec)?);
        dec.finish()?;
    }
    report.total_heat = report
        .drag_heat
        .saturating_add(report.contact_heat)
        .saturating_add(report.bond_heat);
    report
        .ruptured_bonds
        .sort_unstable_by_key(|event| event.bond_id);
    for (i, body) in staged {
        bodies[i] = body;
    }
    for outcome in results.bonds {
        if let Some(bond) = bonds.get_mut(outcome.id) {
            bond.strain_ticks = outcome.strain_ticks;
        }
    }
    for event in &report.ruptured_bonds {
        bonds.remove(event.bond_id);
    }
    Ok(report)
}

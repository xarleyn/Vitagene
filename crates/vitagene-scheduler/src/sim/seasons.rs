//! ADR-0040. Derive a seasonal light map and a detritus plume from the
//! existing world clock. No RNG stream or mutable weather state is needed.

use super::{FieldChannel, Fx, LIGHT_FULL_RAW, SimConfig, Simulation, Tick};
use vitagene_core::mix64;
use vitagene_world::WorldConfig;

const FALLBACK_DAY_TICKS: u64 = 300;
const DAYS_PER_SEASON: u64 = 4;
const SHIFTS_PER_DAY: u64 = 4;
const SHIFTS_PER_SEASON: u64 = SHIFTS_PER_DAY * DAYS_PER_SEASON;
const SHIFTS_PER_YEAR: u64 = SHIFTS_PER_SEASON * SEASONS.len() as u64;
const LIGHT_VERTICAL_LAPS: u64 = 3;
const PLUME_VERTICAL_LAPS: u64 = 2;
const PLUME_RADIUS_DIVISOR: u32 = 5;
const PLUME_YIELD_DIVISOR: i64 = 4;
const PLUME_SITE_LIMIT_RAW: i64 = Fx::ONE_RAW as i64 / 8;

struct SeasonConfig {
    light_floor_raw: i32,
    light_radius_divisor: u32,
    plume: bool,
}

const SEASONS: [SeasonConfig; 4] = [
    SeasonConfig {
        light_floor_raw: LIGHT_FULL_RAW * 5 / 8,
        light_radius_divisor: 4,
        plume: false,
    },
    SeasonConfig {
        light_floor_raw: LIGHT_FULL_RAW * 6 / 8,
        light_radius_divisor: 3,
        plume: false,
    },
    SeasonConfig {
        light_floor_raw: LIGHT_FULL_RAW * 5 / 8,
        light_radius_divisor: 4,
        plume: true,
    },
    SeasonConfig {
        light_floor_raw: LIGHT_FULL_RAW * 3 / 8,
        light_radius_divisor: 5,
        plume: false,
    },
];

/// Calendar and source geometry in field cells. Values describe the current
/// forcing, before local diffusion, and are not sensors available to GeneVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonalPhase {
    /// Growth, abundance, turbid water and lull, numbered from zero.
    pub index: u8,
    pub tick_in_season: u64,
    /// Saturates at u64::MAX for periods longer than the simulation clock.
    pub season_ticks: u64,
    pub light_center: (u32, u32),
    pub second_light_center: (u32, u32),
    pub light_radius: u32,
    /// Fraction of the configured local light outside both circles, Q16.16.
    pub light_floor_raw: i32,
    pub toxin_center: Option<(u32, u32)>,
    pub toxin_radius: u32,
}

fn shift(tick: Tick, day_ticks: u64) -> u64 {
    let day = tick.get() / day_ticks;
    let elapsed = tick.get() % day_ticks;
    let part = u128::from(elapsed) * u128::from(SHIFTS_PER_DAY) / u128::from(day_ticks);
    (day % (DAYS_PER_SEASON * SEASONS.len() as u64)) * SHIFTS_PER_DAY + part as u64
}

fn in_circle(world: &WorldConfig, center: (u32, u32), radius: u32, x: u32, y: u32) -> bool {
    let distance = |a: u32, b: u32, extent: u32| {
        let delta = a.abs_diff(b);
        u64::from(if world.boundary.is_toroidal() {
            delta.min(extent - delta)
        } else {
            delta
        })
    };
    let dx = distance(x, center.0, world.width_cells);
    let dy = distance(y, center.1, world.height_cells);
    dx * dx + dy * dy <= u64::from(radius).pow(2)
}

impl SeasonalPhase {
    pub(super) fn in_plume(&self, world: &WorldConfig, x: u32, y: u32) -> bool {
        self.toxin_center
            .is_some_and(|center| in_circle(world, center, self.toxin_radius, x, y))
    }

    fn light_at(&self, config: &SimConfig, level: Option<i32>, x: u32, y: u32) -> Fx {
        let world = &config.world;
        let raw = if let Some(level) = level {
            level
        } else if let Some(gradient) = &config.light_gradient {
            crate::light_gradient_raw_at(gradient, world.width_cells, world.height_cells, x, y)
        } else {
            let raw = i64::from(config.light_uniform_raw)
                + i64::from(config.light_gradient_raw_per_cell) * i64::from(x);
            raw.clamp(0, i64::from(LIGHT_FULL_RAW)) as i32
        };
        if in_circle(world, self.light_center, self.light_radius, x, y)
            || in_circle(world, self.second_light_center, self.light_radius, x, y)
        {
            Fx::from_raw(raw)
        } else {
            Fx::from_raw(
                (i64::from(raw) * i64::from(self.light_floor_raw) / i64::from(LIGHT_FULL_RAW))
                    as i32,
            )
        }
    }
}

/// Only call after ordinary decomposition has passed all capacity checks.
pub(super) fn plume_yield_raw(decomposed: i64, toxin_stock: i32) -> i64 {
    (decomposed / PLUME_YIELD_DIVISOR)
        .min(PLUME_SITE_LIMIT_RAW)
        .min(i64::from(i32::MAX) - i64::from(toxin_stock))
}

impl SimConfig {
    fn seasonal_day_ticks(&self) -> u64 {
        self.light_cycle
            .map_or(FALLBACK_DAY_TICKS, |cycle| cycle.period_ticks.max(1))
    }

    /// Forecast the source geometry for a tick without advancing a world.
    pub fn seasonal_phase_at(&self, tick: Tick) -> Option<SeasonalPhase> {
        if !self.ruleset.uses_seasonal_ecology() {
            return None;
        }
        let width = self.world.width_cells;
        let height = self.world.height_cells;
        let side = width.min(height);
        if side == 0 {
            return None;
        }
        let day_ticks = self.seasonal_day_ticks();
        let step = shift(tick, day_ticks);
        let index = (step / SHIFTS_PER_SEASON) as u8;
        let season = &SEASONS[usize::from(index)];
        let origin = mix64(self.seed);
        let center = |step: u64, period: u64, laps: u64| {
            let axis = |offset: u32, extent: u32, travel: u64| {
                let size = u64::from(extent);
                ((u64::from(offset) + travel * size / period) % size) as u32
            };
            (
                axis(origin as u32, width, step),
                axis((origin >> 32) as u32, height, step * laps),
            )
        };
        let (x, y) = center(step, SHIFTS_PER_YEAR, LIGHT_VERTICAL_LAPS);
        let opposite = |position: u32, length: u32| {
            ((u64::from(position) + u64::from(length / 2)) % u64::from(length)) as u32
        };
        let day_in_season = (tick.get() / day_ticks) % DAYS_PER_SEASON;
        Some(SeasonalPhase {
            index,
            tick_in_season: day_in_season * day_ticks + tick.get() % day_ticks,
            season_ticks: day_ticks.saturating_mul(DAYS_PER_SEASON),
            light_center: (x, y),
            second_light_center: (opposite(x, width), opposite(y, height)),
            light_radius: (side / season.light_radius_divisor).max(1),
            light_floor_raw: season.light_floor_raw,
            toxin_center: season.plume.then(|| {
                center(
                    step % SHIFTS_PER_SEASON,
                    SHIFTS_PER_SEASON,
                    PLUME_VERTICAL_LAPS,
                )
            }),
            toxin_radius: (side / PLUME_RADIUS_DIVISOR).max(1),
        })
    }
}

impl Simulation {
    /// Current source geometry for ruleset 6, absent for earlier rules.
    pub fn seasonal_phase(&self) -> Option<SeasonalPhase> {
        self.config.seasonal_phase_at(self.tick)
    }

    /// Only repaint on a moving-source boundary or a change in daylight.
    /// Between them the usual field chemistry applies, including diffusion.
    pub(super) fn apply_seasonal_light(&mut self, tick: Tick) {
        let cycle = self.config.light_cycle;
        let level = cycle.map(|c| c.level_raw_at(tick));
        if tick != Tick::ZERO {
            let previous = Tick::new(tick.get() - 1);
            let day = self.config.seasonal_day_ticks();
            if level == cycle.map(|c| c.level_raw_at(previous))
                && (level == Some(0) || shift(tick, day) == shift(previous, day))
            {
                return;
            }
        }
        if level == Some(0) {
            self.world.fill_field(FieldChannel::Light, Fx::ZERO);
            return;
        }
        let phase = self
            .config
            .seasonal_phase_at(tick)
            .expect("validated seasonal world");
        let width = self.world.width_cells() as usize;
        let fields = self.world.fields_mut();
        let light = fields.current_mut(FieldChannel::Light);
        for (y, row) in light.chunks_exact_mut(width).enumerate() {
            for (x, site) in row.iter_mut().enumerate() {
                *site = phase.light_at(&self.config, level, x as u32, y as u32);
            }
        }
        fields.copy_current_to_next_channel(FieldChannel::Light);
    }
}

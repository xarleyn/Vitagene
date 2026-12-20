//! ADR-0044. Advect only dissolved N across open faces after ordinary
//! chemistry. The slow parts of the current collect nutrients from upstream.

use super::{FieldChannel, Fx, SimConfig, Simulation, Tick, straits_reef};
use vitagene_core::mix64;

// Field coordinates use positive Y upwards.
const DRIFT: [(i8, i8); 4] = [(1, 0), (0, -1), (-1, 0), (0, 1)];
const NUTRIENT_OFFSET: u64 = u64::from_le_bytes(*b"N-drift7");
const SLOW_BANDS: u64 = 2;
const SEASON_TRAVEL_DIVISOR: u128 = 4;
const MIN_RATE: i64 = Fx::ONE_RAW as i64 / 32;
const MAX_RATE: i64 = 3 * MIN_RATE;

/// Direction of the nutrient layer for a zero-based season. Positive Y
/// points up. This is independent of the velocity that carries bodies.
pub fn straits_nutrient_direction(season: u8) -> Option<(i8, i8)> {
    DRIFT.get(usize::from(season)).copied()
}

struct Current {
    vector: (i8, i8),
    span: u32,
    origin: u32,
}

impl Current {
    fn at(config: &SimConfig, tick: Tick) -> Option<Self> {
        if !config.ruleset.uses_straits() {
            return None;
        }
        let season = config.seasonal_phase_at(tick)?;
        let vector = straits_nutrient_direction(season.index)?;
        let offsets = mix64(config.seed ^ NUTRIENT_OFFSET);
        let (span, offset) = if vector.0 != 0 {
            (config.world.width_cells, offsets as u32)
        } else {
            (config.world.height_cells, (offsets >> 32) as u32)
        };
        // The slow bands move by one quarter of this axis over the season,
        // retracing their path when the axis becomes active in reverse.
        let elapsed = if vector.0 < 0 || vector.1 < 0 {
            season.season_ticks - season.tick_in_season
        } else {
            season.tick_in_season
        };
        let travel = u128::from(elapsed) * u128::from(span)
            / (SEASON_TRAVEL_DIVISOR * u128::from(season.season_ticks));
        let origin = ((u128::from(offset) + travel) % u128::from(span)) as u32;
        Some(Self {
            vector,
            span,
            origin,
        })
    }

    /// Two triangular speed profiles, periodic even for an odd-sized grid.
    fn rate(&self, coordinate: u32) -> i64 {
        let span = u64::from(self.span);
        let position = (u64::from(coordinate) + span - u64::from(self.origin)) * SLOW_BANDS % span;
        let distance = position.min(span - position) as i64;
        MIN_RATE + (MAX_RATE - MIN_RATE) * 2 * distance / i64::from(self.span)
    }
}

impl SimConfig {
    /// Seasonal travel direction in field coordinates, even when local
    /// supply, a reef or a full receiver prevents actual transfer.
    pub fn nutrient_drift_at(&self, tick: Tick) -> Option<(i8, i8)> {
        Current::at(self, tick).map(|current| current.vector)
    }
}

impl Simulation {
    /// Each site has at most one incoming and one outgoing edge. Both use
    /// the pre-transfer stocks so neither ordering nor a full receiver can
    /// cause a double spend, an overflow, or a second hop this step.
    pub(super) fn migrate_nutrients(&mut self) {
        let Some(current) = Current::at(&self.config, self.tick) else {
            return;
        };
        if current.span < 2 {
            return;
        }
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        let wraps = self.config.world.boundary.is_toroidal();
        let horizontal = current.vector.0 != 0;
        let reverse = current.vector.0 < 0 || current.vector.1 < 0;
        let fields = self.world.fields_mut();
        let (stock, next) = fields.current_and_next_mut(FieldChannel::Nutrients);
        next.copy_from_slice(stock);
        let lines = if horizontal { height } else { width };
        for line in 0..lines {
            let site = |step: u32| {
                let i = if reverse {
                    current.span - 1 - step
                } else {
                    step
                };
                let (x, y) = if horizontal { (i, line) } else { (line, i) };
                if straits_reef(width, height, x, y) {
                    return None;
                }
                let index = y as usize * width as usize + x as usize;
                Some((index, current.rate(i)))
            };
            // A reef breaks the chain at both faces, including the seam.
            let mut upstream = if wraps { site(current.span - 1) } else { None };
            for step in 0..current.span {
                let target = site(step);
                if let (Some((from, rate)), Some((to, _))) = (upstream, target) {
                    let request = i64::from(stock[from].raw()) * rate / i64::from(Fx::ONE_RAW);
                    let room = i64::from(i32::MAX) - i64::from(stock[to].raw());
                    let transfer = request.min(room).max(0) as i32;
                    next[from] = Fx::from_raw(next[from].raw() - transfer);
                    next[to] = Fx::from_raw(next[to].raw() + transfer);
                }
                upstream = target;
            }
        }
        fields.swap_channel(FieldChannel::Nutrients);
    }
}

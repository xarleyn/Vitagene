//! Functional cell envelope (wall) mechanics and configuration (ADR-0013, VIT-87).
//!
//! The `PHN1` `wall_thickness` locus is a *target* thickness; a cell has
//! authoritative `envelope_q16` (built thickness) and `envelope_integrity_q16`
//! (wall integrity) state in Q16.16 (`1.0 = 65_536`).
//!
//! All formulas are integer/fixed-point per ADR-0013 §2:
//! * `mul_q16(a, b) = floor(a * b / Q)` for non-negative values;
//! * `ceil_div(n, d) = floor((n + d - 1) / d)` for `n >= 0, d > 0`;
//! * costs are rounded up, matter transfers down;
//! * wall mass `M_env(e) = floor(e * envelope_full_mass_q_raw / Q)`.
//!
//! Defaults are the tuning candidates from ADR-0013 §2. They are configuration
//! parameters, not biological constants. With the default configuration,
//! genomes without a valid `PHN1` cassette keep zero wall target (`e = 0`), zero
//! maintenance cost, identity diffusion (`m = 1.0`) and zero protection, so
//! legacy behaviour and hashes are preserved exactly.

use crate::units::{Q_RAW, q_to_raw, u_to_raw};

/// Q16.16 representation of `1.0`.
pub const Q16_ONE_RAW: i32 = Q_RAW as i32;

/// Version of the phenotype mechanics configuration schema (ADR-0013 §2).
pub const PHENOTYPE_MECHANICS_CONFIG_VERSION: u16 = 1;

/// Default full-thickness wall mass (`4q` raw membrane matter at `e = 1.0`).
pub const DEFAULT_ENVELOPE_FULL_MASS_Q_RAW: i64 = q_to_raw(4);
/// Default maximum wall thickness growth per metabolic tick (`1/16`).
pub const DEFAULT_ENVELOPE_BUILD_RATE_Q16: i32 = Q16_ONE_RAW / 16;
/// Default energy cost to build a full unit of wall (`64u` raw energy).
pub const DEFAULT_ENVELOPE_BUILD_ENERGY_PER_FULL_RAW: i64 = u_to_raw(64);
/// Default linear maintenance coefficient at `e = 1.0` (`2u` raw per tick).
pub const DEFAULT_ENVELOPE_MAINT_LINEAR_RAW: i64 = u_to_raw(2);
/// Default quadratic maintenance coefficient at `e = 1.0` (`6u` raw per tick).
pub const DEFAULT_ENVELOPE_MAINT_QUADRATIC_RAW: i64 = u_to_raw(6);
/// Default starvation decay step for wall thickness/integrity (`1/64`).
pub const DEFAULT_ENVELOPE_DECAY_RATE_Q16: i32 = Q16_ONE_RAW / 64;
/// Default saturating protection constant `K` (`~0.35` Q16.16).
pub const DEFAULT_ENVELOPE_PROTECT_K_Q16: i32 = 22_938;
/// Default diffusion penalty slope `k_diff` (`~0.40` Q16.16).
pub const DEFAULT_ENVELOPE_DIFFUSION_PENALTY_K_Q16: i32 = 26_214;
/// Default warm-pigment maintenance cost at `warm = 1.0` (`1u`).
pub const DEFAULT_PIGMENT_WARM_MAINT_RAW: i64 = u_to_raw(1);
/// Default cool-pigment maintenance cost at `cool = 1.0` (`1u`).
pub const DEFAULT_PIGMENT_COOL_MAINT_RAW: i64 = u_to_raw(1);
/// Default dark-pigment maintenance cost at `dark = 1.0` (`1u`).
pub const DEFAULT_PIGMENT_DARK_MAINT_RAW: i64 = u_to_raw(1);
/// Default maximum relative antenna capture bonus at `warm = 1.0` (`0.50`).
pub const DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16: i32 = Q16_ONE_RAW / 2;
/// Default maximum relative shading at `dark = 1.0` (`~0.15`).
pub const DEFAULT_PIGMENT_DARK_SHADE_Q16: i32 = 9_830;
/// Default saturating protection constant `K` for `dark` (`0.25`).
pub const DEFAULT_PIGMENT_DARK_PROTECT_K_Q16: i32 = 16_384;
/// Default saturating protection constant `K` for `cool` (`0.25`).
pub const DEFAULT_PIGMENT_COOL_PROTECT_K_Q16: i32 = 16_384;
/// Default local light threshold above which photodamage occurs (`1.0`).
pub const DEFAULT_PHOTO_SAFE_THRESHOLD_Q16: i32 = Q16_ONE_RAW;
/// Default photodamage per metabolic tick at excess light `1.0` (`Q/4` raw).
pub const DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW: i64 = Q16_ONE_RAW as i64 / 4;

/// Validated wall/envelope mechanics configuration (`PhenotypeMechanicsConfig`
/// in ADR-0013 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhenotypeMechanicsConfig {
    /// Configuration schema version (`1`).
    pub version: u16,
    /// Matter mass of a full-thickness (`e = 1.0`) wall in raw Q16.16 `q`.
    pub envelope_full_mass_q_raw: i64,
    /// Maximum thickness built per metabolic tick in Q16.16 (`<= Q`).
    pub envelope_build_rate_q16: i32,
    /// Energy cost to build a full-thickness wall in raw Q16.16 energy.
    pub envelope_build_energy_per_full_raw: i64,
    /// Linear maintenance cost at `e = 1.0` in raw energy per metabolic tick.
    pub envelope_maint_linear_raw: i64,
    /// Quadratic maintenance cost at `e = 1.0` in raw energy per metabolic tick.
    pub envelope_maint_quadratic_raw: i64,
    /// Starvation decay step for thickness/integrity per unpaid tick (Q16.16).
    pub envelope_decay_rate_q16: i32,
    /// Saturating protection constant `K` (`> 0`, Q16.16).
    pub envelope_protect_k_q16: i32,
    /// Diffusion penalty slope `k_diff` (`0 <= k < Q`, Q16.16).
    pub envelope_diffusion_penalty_k_q16: i32,
    /// Warm-pigment maintenance cost at full locus (`raw` energy/tick).
    pub pigment_warm_maint_raw: i64,
    /// Cool-pigment maintenance cost at full locus (`raw` energy/tick).
    pub pigment_cool_maint_raw: i64,
    /// Dark-pigment maintenance cost at full locus (`raw` energy/tick).
    pub pigment_dark_maint_raw: i64,
    /// Maximum relative antenna capture bonus at `warm = 1.0`.
    pub pigment_warm_antenna_gain_q16: i32,
    /// Maximum relative shading at `dark = 1.0`.
    pub pigment_dark_shade_q16: i32,
    /// Saturating protection constant `K` for `dark` (`> 0`, Q16.16).
    pub pigment_dark_protect_k_q16: i32,
    /// Saturating protection constant `K` for `cool` (`> 0`, Q16.16).
    pub pigment_cool_protect_k_q16: i32,
    /// Local light threshold above which photodamage occurs (`<= Q`).
    pub photo_safe_threshold_q16: i32,
    /// Raw photodamage per metabolic tick at excess light `1.0`.
    pub photo_damage_per_excess_raw: i64,
}

impl Default for PhenotypeMechanicsConfig {
    fn default() -> Self {
        Self {
            version: PHENOTYPE_MECHANICS_CONFIG_VERSION,
            envelope_full_mass_q_raw: DEFAULT_ENVELOPE_FULL_MASS_Q_RAW,
            envelope_build_rate_q16: DEFAULT_ENVELOPE_BUILD_RATE_Q16,
            envelope_build_energy_per_full_raw: DEFAULT_ENVELOPE_BUILD_ENERGY_PER_FULL_RAW,
            envelope_maint_linear_raw: DEFAULT_ENVELOPE_MAINT_LINEAR_RAW,
            envelope_maint_quadratic_raw: DEFAULT_ENVELOPE_MAINT_QUADRATIC_RAW,
            envelope_decay_rate_q16: DEFAULT_ENVELOPE_DECAY_RATE_Q16,
            envelope_protect_k_q16: DEFAULT_ENVELOPE_PROTECT_K_Q16,
            envelope_diffusion_penalty_k_q16: DEFAULT_ENVELOPE_DIFFUSION_PENALTY_K_Q16,
            pigment_warm_maint_raw: DEFAULT_PIGMENT_WARM_MAINT_RAW,
            pigment_cool_maint_raw: DEFAULT_PIGMENT_COOL_MAINT_RAW,
            pigment_dark_maint_raw: DEFAULT_PIGMENT_DARK_MAINT_RAW,
            pigment_warm_antenna_gain_q16: DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16,
            pigment_dark_shade_q16: DEFAULT_PIGMENT_DARK_SHADE_Q16,
            pigment_dark_protect_k_q16: DEFAULT_PIGMENT_DARK_PROTECT_K_Q16,
            pigment_cool_protect_k_q16: DEFAULT_PIGMENT_COOL_PROTECT_K_Q16,
            photo_safe_threshold_q16: DEFAULT_PHOTO_SAFE_THRESHOLD_Q16,
            photo_damage_per_excess_raw: DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW,
        }
    }
}

impl PhenotypeMechanicsConfig {
    /// Returns `true` when every field equals the ADR-0013 default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Returns `true` when all pigment/photodamage fields equal their
    /// ADR-0013 defaults (the pre-VIT-89 envelope-only configuration).
    pub fn pigment_controls_are_default(&self) -> bool {
        let default = Self::default();
        self.pigment_warm_maint_raw == default.pigment_warm_maint_raw
            && self.pigment_cool_maint_raw == default.pigment_cool_maint_raw
            && self.pigment_dark_maint_raw == default.pigment_dark_maint_raw
            && self.pigment_warm_antenna_gain_q16 == default.pigment_warm_antenna_gain_q16
            && self.pigment_dark_shade_q16 == default.pigment_dark_shade_q16
            && self.pigment_dark_protect_k_q16 == default.pigment_dark_protect_k_q16
            && self.pigment_cool_protect_k_q16 == default.pigment_cool_protect_k_q16
            && self.photo_safe_threshold_q16 == default.photo_safe_threshold_q16
            && self.photo_damage_per_excess_raw == default.photo_damage_per_excess_raw
    }

    /// Validates all bounds from ADR-0013 §2.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != PHENOTYPE_MECHANICS_CONFIG_VERSION {
            return Err("phenotype config version must be 1");
        }
        if self.envelope_full_mass_q_raw < 0 {
            return Err("envelope_full_mass_q_raw must be non-negative");
        }
        if self.envelope_build_rate_q16 < 0 || self.envelope_build_rate_q16 > Q16_ONE_RAW {
            return Err("envelope_build_rate_q16 must be within Q16.16 [0, 1]");
        }
        if self.envelope_build_energy_per_full_raw < 0 {
            return Err("envelope_build_energy_per_full_raw must be non-negative");
        }
        if self.envelope_maint_linear_raw < 0 {
            return Err("envelope_maint_linear_raw must be non-negative");
        }
        if self.envelope_maint_quadratic_raw < 0 {
            return Err("envelope_maint_quadratic_raw must be non-negative");
        }
        if self.envelope_decay_rate_q16 < 0 || self.envelope_decay_rate_q16 > Q16_ONE_RAW {
            return Err("envelope_decay_rate_q16 must be within Q16.16 [0, 1]");
        }
        if self.envelope_protect_k_q16 <= 0 {
            return Err("envelope_protect_k_q16 must be positive");
        }
        if self.envelope_diffusion_penalty_k_q16 < 0
            || self.envelope_diffusion_penalty_k_q16 >= Q16_ONE_RAW
        {
            return Err("envelope_diffusion_penalty_k_q16 must be within Q16.16 [0, 1)");
        }
        if self.pigment_warm_maint_raw < 0
            || self.pigment_cool_maint_raw < 0
            || self.pigment_dark_maint_raw < 0
        {
            return Err("pigment maintenance costs must be non-negative");
        }
        if self.pigment_warm_antenna_gain_q16 < 0 || self.pigment_dark_shade_q16 < 0 {
            return Err("pigment antenna gain and shading must be non-negative");
        }
        if self.pigment_dark_protect_k_q16 <= 0 {
            return Err("pigment_dark_protect_k_q16 must be positive");
        }
        if self.pigment_cool_protect_k_q16 <= 0 {
            return Err("pigment_cool_protect_k_q16 must be positive");
        }
        if self.photo_safe_threshold_q16 < 0 || self.photo_safe_threshold_q16 > Q16_ONE_RAW {
            return Err("photo_safe_threshold_q16 must be within Q16.16 [0, 1]");
        }
        if self.photo_damage_per_excess_raw < 0 {
            return Err("photo_damage_per_excess_raw must be non-negative");
        }
        Ok(())
    }

    /// Per-tick pigment maintenance cost `c_pig(w, c, d)` in raw energy
    /// (ADR-0013 §4.1). Rounded up; zero when all active pigments are zero.
    pub fn pigment_maintenance_cost_raw(
        &self,
        warm_q16: i32,
        cool_q16: i32,
        dark_q16: i32,
    ) -> i128 {
        let q = i128::from(Q16_ONE_RAW);
        let w = i128::from(warm_q16.clamp(0, Q16_ONE_RAW));
        let c = i128::from(cool_q16.clamp(0, Q16_ONE_RAW));
        let d = i128::from(dark_q16.clamp(0, Q16_ONE_RAW));
        let numerator = i128::from(self.pigment_warm_maint_raw.max(0)) * w
            + i128::from(self.pigment_cool_maint_raw.max(0)) * c
            + i128::from(self.pigment_dark_maint_raw.max(0)) * d;
        ceil_div_nonneg_i128(numerator, q)
    }

    /// Saturating pigment protection residual
    /// `ceil(damage * K / (p + K))` (ADR-0013 §4.3). For `p = 0` this is the
    /// identity; positive damage with finite `p`/`K > 0` remains at least `1`.
    pub fn pigment_residual_raw(
        &self,
        damage_raw: i64,
        pigment_q16: i32,
        protect_k_q16: i32,
    ) -> i64 {
        if damage_raw <= 0 {
            return 0;
        }
        let p = i128::from(pigment_q16.clamp(0, Q16_ONE_RAW));
        let k = i128::from(protect_k_q16.max(1));
        let residual = ceil_div_nonneg_i128(i128::from(damage_raw) * k, p + k);
        residual.clamp(0, i128::from(damage_raw)) as i64
    }

    /// Residual after `dark` protection (ADR-0013 §4.3).
    pub fn dark_protection_residual_raw(&self, damage_raw: i64, dark_q16: i32) -> i64 {
        self.pigment_residual_raw(damage_raw, dark_q16, self.pigment_dark_protect_k_q16)
    }

    /// Residual after `cool` protection (ADR-0013 §4.3).
    pub fn cool_protection_residual_raw(&self, damage_raw: i64, cool_q16: i32) -> i64 {
        self.pigment_residual_raw(damage_raw, cool_q16, self.pigment_cool_protect_k_q16)
    }

    /// Unprotected photodamage per metabolic tick at local `light_raw`
    /// (ADR-0013 §4.3) before `dark`/`cool` protection.
    pub fn photo_base_damage_raw(&self, light_raw: i32) -> i64 {
        let light = light_raw.clamp(0, Q16_ONE_RAW);
        let threshold = self.photo_safe_threshold_q16.clamp(0, Q16_ONE_RAW);
        let excess = i128::from((light - threshold).max(0));
        let d0 = ceil_div_nonneg_i128(
            excess * i128::from(self.photo_damage_per_excess_raw.max(0)),
            i128::from(Q16_ONE_RAW),
        );
        d0.clamp(0, i128::from(i64::MAX)) as i64
    }

    /// Photodamage per metabolic tick at local `light_raw` (ADR-0013 §4.3):
    /// excess above the safe threshold, then `dark` and `cool` protection.
    pub fn photodamage_raw(&self, light_raw: i32, dark_q16: i32, cool_q16: i32) -> i64 {
        let d0 = self.photo_base_damage_raw(light_raw);
        let d1 = self.dark_protection_residual_raw(d0, dark_q16);
        self.cool_protection_residual_raw(d1, cool_q16)
    }

    /// Effective light captured after `dark` shading and `warm` antenna gain
    /// (ADR-0013 §4.2). Returns `light_q16` unchanged for zero pigments.
    pub fn adjusted_light_q16(&self, light_q16: i32, warm_q16: i32, dark_q16: i32) -> i32 {
        let q = i128::from(Q16_ONE_RAW);
        let light = i128::from(light_q16.clamp(0, Q16_ONE_RAW));
        let warm = i128::from(warm_q16.clamp(0, Q16_ONE_RAW));
        let dark = i128::from(dark_q16.clamp(0, Q16_ONE_RAW));
        let shade_k = i128::from(self.pigment_dark_shade_q16.clamp(0, Q16_ONE_RAW));
        let gain_k = i128::from(self.pigment_warm_antenna_gain_q16.clamp(0, Q16_ONE_RAW));
        let shade = mul_q16_floor_i128(dark, shade_k);
        let attenuation = mul_q16_floor_i128(shade, q - light).clamp(0, q);
        let shaded = light - mul_q16_floor_i128(light, attenuation);
        let bonus = mul_q16_floor_i128(warm, gain_k);
        let boosted = shaded + mul_q16_floor_i128(shaded, bonus);
        boosted.clamp(0, q) as i32
    }

    /// Wall mass `M_env(e) = floor(e * full_mass / Q)` in raw `q`.
    ///
    /// Thickness is clamped to `[0, Q]`; the result is non-negative.
    pub fn envelope_mass_raw(&self, envelope_q16: i32) -> i64 {
        let e = i128::from(envelope_q16.clamp(0, Q16_ONE_RAW));
        let full = i128::from(self.envelope_full_mass_q_raw.max(0));
        let mass = e * full / i128::from(Q16_ONE_RAW);
        mass.clamp(0, i128::from(i64::MAX)) as i64
    }

    /// Per-tick wall maintenance cost `c_env(e)` in raw energy (ADR-0013 §3.3).
    ///
    /// ```text
    /// c_env(e) = ceil((c1 * e * Q + c2 * e * e) / (Q * Q))
    /// ```
    ///
    /// Returned as `i128` so callers can reject unpayable costs that do not fit
    /// in `i32` instead of overflowing. `c_env(0) == 0`.
    pub fn envelope_maintenance_cost_raw(&self, envelope_q16: i32) -> i128 {
        let e = i128::from(envelope_q16.clamp(0, Q16_ONE_RAW));
        let q = i128::from(Q16_ONE_RAW);
        let linear = i128::from(self.envelope_maint_linear_raw.max(0));
        let quadratic = i128::from(self.envelope_maint_quadratic_raw.max(0));
        let numerator = linear * e * q + quadratic * e * e;
        ceil_div_nonneg_i128(numerator, q * q)
    }

    /// Energy cost to build `dx_q16` thickness (`ceil(dx * rate / Q)` raw).
    pub fn envelope_build_cost_raw(&self, dx_q16: i32) -> i128 {
        let dx = i128::from(dx_q16.clamp(0, Q16_ONE_RAW));
        let rate = i128::from(self.envelope_build_energy_per_full_raw.max(0));
        ceil_div_nonneg_i128(dx * rate, i128::from(Q16_ONE_RAW))
    }

    /// Maximum `dx in [0, dx_cap]` whose wall mass delta fits in `free_m_raw`.
    ///
    /// Deterministic binary search over the monotone floor mass function. Caps
    /// `dx_cap` so `envelope + dx` never exceeds `Q`.
    pub fn build_max_dx_for_mass(&self, envelope_q16: i32, dx_cap: i32, free_m_raw: i64) -> i32 {
        let e = envelope_q16.clamp(0, Q16_ONE_RAW);
        let max_dx = dx_cap.clamp(0, Q16_ONE_RAW - e);
        if max_dx <= 0 || free_m_raw < 0 {
            return 0;
        }
        let base_mass = self.envelope_mass_raw(e);
        let mut low = 0i32;
        let mut high = max_dx;
        while low < high {
            let mid = low + (high - low + 1) / 2;
            let delta = self.envelope_mass_raw(e + mid).saturating_sub(base_mass);
            if delta <= free_m_raw {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }

    /// Maximum `dx in [0, dx_cap]` whose build energy cost fits in
    /// `energy_raw`.
    pub fn build_max_dx_for_energy(&self, dx_cap: i32, energy_raw: i64) -> i32 {
        let max_dx = dx_cap.clamp(0, Q16_ONE_RAW);
        if max_dx <= 0 || energy_raw < 0 {
            return 0;
        }
        let mut low = 0i32;
        let mut high = max_dx;
        while low < high {
            let mid = low + (high - low + 1) / 2;
            let cost = self.envelope_build_cost_raw(mid);
            if cost <= i128::from(energy_raw) {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }

    /// Diffusion multiplier `m_diff(x_eff) = Q - floor(k_diff * x_eff / Q)`
    /// in Q16.16, clamped to `[0, Q]` (always `> 0` for valid configs).
    pub fn diffusion_multiplier_q16(&self, effective_thickness_q16: i32) -> i32 {
        let x = i64::from(effective_thickness_q16.clamp(0, Q16_ONE_RAW));
        let k = i64::from(self.envelope_diffusion_penalty_k_q16.clamp(0, Q16_ONE_RAW));
        let penalty = x * k / i64::from(Q16_ONE_RAW);
        (i64::from(Q16_ONE_RAW) - penalty).clamp(0, i64::from(Q16_ONE_RAW)) as i32
    }

    /// Scales an `ABSORB` request by the wall diffusion multiplier:
    /// `floor(requested * m_diff / Q)`. Non-material/signal/light channels are
    /// handled by the caller and are not scaled here.
    pub fn scale_absorb_amount_raw(&self, requested_raw: i32, effective_thickness_q16: i32) -> i32 {
        if requested_raw <= 0 {
            return 0;
        }
        let multiplier = i64::from(self.diffusion_multiplier_q16(effective_thickness_q16));
        let scaled = i128::from(requested_raw) * i128::from(multiplier) / i128::from(Q16_ONE_RAW);
        scaled.clamp(0, i128::from(i32::MAX)) as i32
    }

    /// Residual incoming damage after saturating wall protection:
    ///
    /// ```text
    /// P_wall(x_eff) = x_eff / (x_eff + K)
    /// D_after = ceil(D_in * K / (x_eff + K))
    /// ```
    ///
    /// For `x_eff = 0` the result equals `damage_raw` (no protection); for
    /// finite `x_eff` and `K > 0` positive damage stays at least `1 raw`.
    pub fn protection_residual_raw(&self, damage_raw: i64, effective_thickness_q16: i32) -> i64 {
        if damage_raw <= 0 {
            return 0;
        }
        let x = i128::from(effective_thickness_q16.clamp(0, Q16_ONE_RAW));
        let k = i128::from(self.envelope_protect_k_q16.max(1));
        let residual = ceil_div_nonneg_i128(i128::from(damage_raw) * k, x + k);
        residual.clamp(0, i128::from(damage_raw)) as i64
    }
}

/// Deterministic floor Q16.16 multiplication `floor(a * b / Q)`.
pub const fn mul_q16_floor_i128(a: i128, b: i128) -> i128 {
    a * b / (Q16_ONE_RAW as i128)
}

/// Effective wall thickness `x_eff = floor(e * q_env / Q)` for protection and
/// diffusion. Both inputs are clamped to `[0, Q]`.
pub fn effective_thickness_q16(envelope_q16: i32, envelope_integrity_q16: i32) -> i32 {
    let e = i128::from(envelope_q16.clamp(0, Q16_ONE_RAW));
    let integrity = i128::from(envelope_integrity_q16.clamp(0, Q16_ONE_RAW));
    let value = e * integrity / i128::from(Q16_ONE_RAW);
    value.clamp(0, i128::from(Q16_ONE_RAW)) as i32
}

fn ceil_div_nonneg_i128(numerator: i128, denominator: i128) -> i128 {
    debug_assert!(numerator >= 0 && denominator > 0);
    if numerator <= 0 {
        0
    } else {
        (numerator + denominator - 1) / denominator
    }
}

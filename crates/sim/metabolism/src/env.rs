//! Environment exchange boundary and an in-memory test environment.

use vitagene_cell::units::q_to_raw;

use crate::resource::ResourceKind;

/// Abstraction over local environment pools used by metabolism.
///
/// Implementations must treat matter withdrawals atomically: [`withdraw_local`]
/// either removes exactly `amount_raw` or removes nothing and returns `false`.
/// Deposits must accept the full amount within the declared capacity.
/// `Light` is a non-material
/// external energy source reported separately as Q16.16 `[0, 1]`.
pub trait EnvironmentExchange {
    /// Local light intensity `I` in Q16.16 (1.0 = `65_536`).
    fn local_light_raw(&self) -> i32;

    /// Matter of `resource` locally available in the environment (raw Q16.16 q).
    fn local_available(&self, resource: ResourceKind) -> i64;

    /// Maximum amount storable at this site. Backends with narrow field
    /// values or unavailable pools must override the default i64 limit.
    fn local_capacity_raw(&self, _resource: ResourceKind) -> i64 {
        i64::MAX
    }

    /// Atomically withdraws `amount_raw` of `resource`; returns `true` on
    /// success and `false` (no change) if unavailable.
    fn withdraw_local(&mut self, resource: ResourceKind, amount_raw: i64) -> bool;

    /// Deposits `amount_raw` of `resource` into the local environment.
    fn deposit_local(&mut self, resource: ResourceKind, amount_raw: i64);
}

/// Deterministic in-memory environment used by tests and simple scenarios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestEnvironment {
    /// Local light intensity in Q16.16.
    pub light_raw: i32,
    /// Local matter pools indexed by [`ResourceKind::index`] (raw Q16.16 q).
    pub local_raw: [i64; ResourceKind::COUNT],
}

impl Default for TestEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl TestEnvironment {
    /// Creates a dark, empty environment.
    pub const fn new() -> Self {
        Self {
            light_raw: 0,
            local_raw: [0; ResourceKind::COUNT],
        }
    }

    /// Sets light intensity in raw Q16.16 and returns `self`.
    pub const fn with_light_raw(mut self, light_raw: i32) -> Self {
        self.light_raw = light_raw;
        self
    }

    /// Sets a local resource pool in raw Q16.16 and returns `self`.
    pub fn with_local_raw(mut self, resource: ResourceKind, raw: i64) -> Self {
        self.local_raw[resource.index()] = raw;
        self
    }

    /// Sets a local resource pool in whole `q` units and returns `self`.
    pub fn with_local_q(mut self, resource: ResourceKind, q: i64) -> Self {
        self.local_raw[resource.index()] = q_to_raw(q);
        self
    }

    /// Sets local light in raw Q16.16.
    pub fn set_light_raw(&mut self, raw: i32) {
        self.light_raw = raw;
    }

    /// Sets a local resource pool to `raw` Q16.16.
    pub fn set_local_raw(&mut self, resource: ResourceKind, raw: i64) {
        self.local_raw[resource.index()] = raw;
    }

    /// Sets a local resource pool to `q` whole quanta.
    pub fn set_local_q(&mut self, resource: ResourceKind, q: i64) {
        self.local_raw[resource.index()] = q_to_raw(q);
    }

    /// Adds `raw` (may be negative) to a local pool.
    pub fn add_local_raw(&mut self, resource: ResourceKind, raw: i64) {
        let slot = &mut self.local_raw[resource.index()];
        *slot = slot.saturating_add(raw);
    }

    /// Current local amount of `resource` in raw Q16.16.
    pub fn local_raw(&self, resource: ResourceKind) -> i64 {
        self.local_raw[resource.index()]
    }
}

impl EnvironmentExchange for TestEnvironment {
    fn local_light_raw(&self) -> i32 {
        self.light_raw
    }

    fn local_available(&self, resource: ResourceKind) -> i64 {
        self.local_raw(resource)
    }

    fn withdraw_local(&mut self, resource: ResourceKind, amount_raw: i64) -> bool {
        if amount_raw < 0 {
            return false;
        }
        let slot = &mut self.local_raw[resource.index()];
        if *slot < amount_raw {
            return false;
        }
        *slot -= amount_raw;
        true
    }

    fn deposit_local(&mut self, resource: ResourceKind, amount_raw: i64) {
        if amount_raw <= 0 {
            return;
        }
        let slot = &mut self.local_raw[resource.index()];
        *slot = slot.saturating_add(amount_raw);
    }
}

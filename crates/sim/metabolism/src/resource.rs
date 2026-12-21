//! Resource kinds, action channel ids, and chemical potentials.
//!
//! # Mapping to big_research / ADR-0009
//!
//! | `ResourceKind` | Code | Potential | ActionIntent channel |
//! | --- | --- | ---: | ---: |
//! | `Nutrients` | `N` | `0u/q` | 0 |
//! | `Fuel` | `F` | `64u/q` | 1 |
//! | `Biomass` | `B` | `48u/q` | 2 |
//! | `Membrane` | `M` | `48u/q` | 3 |
//! | `Detritus` | `D` | `48u/q` | 4 |
//! | `Toxin` | `X` | `32u/q` | 5 |
//!
//! Metabolism channel ids are a v1 namespace in `0..=5`; other channel ids in
//! [`ActionIntent`](vitagene_genevm::ActionIntent) are rejected with
//! `UnsupportedChannel`. Scheduler/world adapters translate world field
//! channels to these ids. `F` is energy-rich organic matter, not a living
//! species role.

use vitagene_cell::Cell;
use vitagene_cell::units::{
    POTENTIAL_B_U_PER_Q, POTENTIAL_D_U_PER_Q, POTENTIAL_F_U_PER_Q, POTENTIAL_M_U_PER_Q,
    POTENTIAL_N_U_PER_Q, POTENTIAL_X_U_PER_Q, U_RAW, potential_raw,
};

/// Action channel id for `N` (nutrients).
pub const CHANNEL_NUTRIENTS: u8 = 0;
/// Action channel id for `F` (energy-rich organic fuel).
pub const CHANNEL_FUEL: u8 = 1;
/// Action channel id for `B` (structural biomass).
pub const CHANNEL_BIOMASS: u8 = 2;
/// Action channel id for `M` (membrane material).
pub const CHANNEL_MEMBRANE: u8 = 3;
/// Action channel id for `D` (detritus).
pub const CHANNEL_DETRITUS: u8 = 4;
/// Action channel id for `X` (toxin).
pub const CHANNEL_TOXIN: u8 = 5;

/// The six abstract v1 matter resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResourceKind {
    /// `N`: simple nutrients / mineral matter (potential 0).
    Nutrients,
    /// `F`: energy-rich organic fuel (potential 64u/q).
    Fuel,
    /// `B`: structural biomass (potential 48u/q).
    Biomass,
    /// `M`: membrane material (potential 48u/q).
    Membrane,
    /// `D`: detritus (potential 48u/q).
    Detritus,
    /// `X`: virtual toxin (potential 32u/q).
    Toxin,
}

impl ResourceKind {
    /// All resources in stable index / channel order.
    pub const ALL: [ResourceKind; 6] = [
        ResourceKind::Nutrients,
        ResourceKind::Fuel,
        ResourceKind::Biomass,
        ResourceKind::Membrane,
        ResourceKind::Detritus,
        ResourceKind::Toxin,
    ];

    /// Number of resources.
    pub const COUNT: usize = 6;

    /// Stable index in `[0, COUNT)`.
    pub const fn index(self) -> usize {
        match self {
            ResourceKind::Nutrients => 0,
            ResourceKind::Fuel => 1,
            ResourceKind::Biomass => 2,
            ResourceKind::Membrane => 3,
            ResourceKind::Detritus => 4,
            ResourceKind::Toxin => 5,
        }
    }

    /// Reconstructs a resource from its stable index.
    pub const fn from_index(index: usize) -> Option<ResourceKind> {
        match index {
            0 => Some(ResourceKind::Nutrients),
            1 => Some(ResourceKind::Fuel),
            2 => Some(ResourceKind::Biomass),
            3 => Some(ResourceKind::Membrane),
            4 => Some(ResourceKind::Detritus),
            5 => Some(ResourceKind::Toxin),
            _ => None,
        }
    }

    /// ActionIntent channel id (`0..=5`).
    pub const fn channel(self) -> u8 {
        self.index() as u8
    }

    /// Reconstructs a resource from an ActionIntent channel id.
    pub const fn from_channel(channel: u8) -> Option<ResourceKind> {
        match channel {
            0 => Some(ResourceKind::Nutrients),
            1 => Some(ResourceKind::Fuel),
            2 => Some(ResourceKind::Biomass),
            3 => Some(ResourceKind::Membrane),
            4 => Some(ResourceKind::Detritus),
            5 => Some(ResourceKind::Toxin),
            _ => None,
        }
    }

    /// Stable single-letter code (`N`, `F`, `B`, `M`, `D`, `X`).
    pub const fn code(self) -> &'static str {
        match self {
            ResourceKind::Nutrients => "N",
            ResourceKind::Fuel => "F",
            ResourceKind::Biomass => "B",
            ResourceKind::Membrane => "M",
            ResourceKind::Detritus => "D",
            ResourceKind::Toxin => "X",
        }
    }

    /// Lowercase identifier for logs and snapshots.
    pub const fn name(self) -> &'static str {
        match self {
            ResourceKind::Nutrients => "nutrients",
            ResourceKind::Fuel => "fuel",
            ResourceKind::Biomass => "biomass",
            ResourceKind::Membrane => "membrane",
            ResourceKind::Detritus => "detritus",
            ResourceKind::Toxin => "toxin",
        }
    }

    /// Chemical potential in `u` per `q`.
    pub const fn potential_u_per_q(self) -> i64 {
        match self {
            ResourceKind::Nutrients => POTENTIAL_N_U_PER_Q,
            ResourceKind::Fuel => POTENTIAL_F_U_PER_Q,
            ResourceKind::Biomass => POTENTIAL_B_U_PER_Q,
            ResourceKind::Membrane => POTENTIAL_M_U_PER_Q,
            ResourceKind::Detritus => POTENTIAL_D_U_PER_Q,
            ResourceKind::Toxin => POTENTIAL_X_U_PER_Q,
        }
    }

    /// Chemical potential in raw Q16.16 energy per full `q`.
    pub const fn potential_raw_per_q(self) -> i64 {
        self.potential_u_per_q() * U_RAW
    }

    /// Chemical potential in raw Q16.16 energy for `matter_raw` raw Q16.16
    /// matter units (truncating integer division; exact for whole quanta).
    pub const fn potential_raw(self, matter_raw: i64) -> i64 {
        potential_raw(matter_raw, self.potential_u_per_q())
    }

    /// Reads this resource from a cell's pool (raw Q16.16).
    pub const fn cell_raw(self, cell: &Cell) -> i32 {
        match self {
            ResourceKind::Nutrients => cell.n_raw,
            ResourceKind::Fuel => cell.f_raw,
            ResourceKind::Biomass => cell.b_raw,
            ResourceKind::Membrane => cell.m_raw,
            ResourceKind::Detritus => cell.d_raw,
            ResourceKind::Toxin => cell.x_raw,
        }
    }

    /// Writes this resource in a cell's pool (raw Q16.16).
    pub fn set_cell_raw(self, cell: &mut Cell, raw: i32) {
        match self {
            ResourceKind::Nutrients => cell.n_raw = raw,
            ResourceKind::Fuel => cell.f_raw = raw,
            ResourceKind::Biomass => cell.b_raw = raw,
            ResourceKind::Membrane => cell.m_raw = raw,
            ResourceKind::Detritus => cell.d_raw = raw,
            ResourceKind::Toxin => cell.x_raw = raw,
        }
    }

    /// Free (unreserved) amount in the cell. For `B` and `M` this excludes the
    /// replication reserve so metabolic reactions never consume reserved
    /// daughter material.
    pub fn free_cell_raw(self, cell: &Cell) -> i64 {
        match self {
            ResourceKind::Biomass => i64::from(cell.free_biomass_raw()),
            ResourceKind::Membrane => i64::from(cell.free_membrane_raw()),
            other => i64::from(other.cell_raw(cell).max(0)),
        }
    }
}

impl std::fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

use super::*;

// ---------------------------------------------------------------------------
// Energy ledger query and result (protocol v2.3, additive)
// ---------------------------------------------------------------------------

/// Number of v1 matter resources carried by [`EnergyLedgerViewV1`].
pub const SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT: usize = 6;

/// Maximum canonical byte length of an energy ledger cost category list.
pub const SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES: usize = 32;

/// Stable cost category of an energy ledger entry.
///
/// Tags mirror the scheduler's `SimCounters` raw-energy fields; IDs are
/// permanent and never reused. `PhysicsHeat` is diagnostic only and is not
/// part of the chemical energy audit balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SimV2EnergyCostCategory {
    VmFuel = 1,
    Replication = 2,
    Division = 3,
    Maintenance = 4,
    Move = 5,
    Rotate = 6,
    Thrust = 7,
    Attach = 8,
    Transfer = 9,
    Emit = 10,
    Repair = 11,
    Hgt = 12,
    BondUpkeep = 13,
    Transmission = 14,
    TransmissionMaintenance = 15,
    Plasticity = 16,
    Puncture = 17,
    Digest = 18,
    Reinforce = 19,
    ToxinExcretion = 20,
    Fidelity = 21,
    Conjugation = 22,
    EpigenomeInheritance = 23,
    EnvelopeBuild = 24,
    EnvelopeMaint = 25,
    EnvelopeRepair = 26,
    PigmentMaint = 27,
    PhysicsHeat = 28,
}

impl SimV2EnergyCostCategory {
    /// All defined categories in numeric order.
    pub const ALL: [Self; 28] = [
        Self::VmFuel,
        Self::Replication,
        Self::Division,
        Self::Maintenance,
        Self::Move,
        Self::Rotate,
        Self::Thrust,
        Self::Attach,
        Self::Transfer,
        Self::Emit,
        Self::Repair,
        Self::Hgt,
        Self::BondUpkeep,
        Self::Transmission,
        Self::TransmissionMaintenance,
        Self::Plasticity,
        Self::Puncture,
        Self::Digest,
        Self::Reinforce,
        Self::ToxinExcretion,
        Self::Fidelity,
        Self::Conjugation,
        Self::EpigenomeInheritance,
        Self::EnvelopeBuild,
        Self::EnvelopeMaint,
        Self::EnvelopeRepair,
        Self::PigmentMaint,
        Self::PhysicsHeat,
    ];

    /// Numeric wire/registry ID.
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Stable name for diagnostics/spec tables.
    pub const fn name(self) -> &'static str {
        match self {
            Self::VmFuel => "VmFuel",
            Self::Replication => "Replication",
            Self::Division => "Division",
            Self::Maintenance => "Maintenance",
            Self::Move => "Move",
            Self::Rotate => "Rotate",
            Self::Thrust => "Thrust",
            Self::Attach => "Attach",
            Self::Transfer => "Transfer",
            Self::Emit => "Emit",
            Self::Repair => "Repair",
            Self::Hgt => "Hgt",
            Self::BondUpkeep => "BondUpkeep",
            Self::Transmission => "Transmission",
            Self::TransmissionMaintenance => "TransmissionMaintenance",
            Self::Plasticity => "Plasticity",
            Self::Puncture => "Puncture",
            Self::Digest => "Digest",
            Self::Reinforce => "Reinforce",
            Self::ToxinExcretion => "ToxinExcretion",
            Self::Fidelity => "Fidelity",
            Self::Conjugation => "Conjugation",
            Self::EpigenomeInheritance => "EpigenomeInheritance",
            Self::EnvelopeBuild => "EnvelopeBuild",
            Self::EnvelopeMaint => "EnvelopeMaint",
            Self::EnvelopeRepair => "EnvelopeRepair",
            Self::PigmentMaint => "PigmentMaint",
            Self::PhysicsHeat => "PhysicsHeat",
        }
    }

    /// Resolve a numeric ID; unknown IDs are a typed decode error.
    pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::VmFuel),
            2 => Ok(Self::Replication),
            3 => Ok(Self::Division),
            4 => Ok(Self::Maintenance),
            5 => Ok(Self::Move),
            6 => Ok(Self::Rotate),
            7 => Ok(Self::Thrust),
            8 => Ok(Self::Attach),
            9 => Ok(Self::Transfer),
            10 => Ok(Self::Emit),
            11 => Ok(Self::Repair),
            12 => Ok(Self::Hgt),
            13 => Ok(Self::BondUpkeep),
            14 => Ok(Self::Transmission),
            15 => Ok(Self::TransmissionMaintenance),
            16 => Ok(Self::Plasticity),
            17 => Ok(Self::Puncture),
            18 => Ok(Self::Digest),
            19 => Ok(Self::Reinforce),
            20 => Ok(Self::ToxinExcretion),
            21 => Ok(Self::Fidelity),
            22 => Ok(Self::Conjugation),
            23 => Ok(Self::EpigenomeInheritance),
            24 => Ok(Self::EnvelopeBuild),
            25 => Ok(Self::EnvelopeMaint),
            26 => Ok(Self::EnvelopeRepair),
            27 => Ok(Self::PigmentMaint),
            28 => Ok(Self::PhysicsHeat),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "SimV2EnergyCostCategory",
                value: u64::from(other),
            }),
        }
    }
}

impl TryFrom<u16> for SimV2EnergyCostCategory {
    type Error = ProtocolError;

    fn try_from(value: u16) -> Result<Self, ProtocolError> {
        Self::from_u16(value)
    }
}

impl From<SimV2EnergyCostCategory> for u16 {
    fn from(value: SimV2EnergyCostCategory) -> Self {
        value.as_u16()
    }
}

impl fmt::Display for SimV2EnergyCostCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One matter resource stock in the energy ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnergyLedgerResourceV1 {
    /// Stable v1 matter resource ID (`0..=5`: N, F, B, M, D, X).
    pub resource_id: u8,
    /// Aggregate raw matter in `q` units.
    pub raw_q: i64,
}

impl EnergyLedgerResourceV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u8(self.resource_id);
        enc.write_i64(self.raw_q);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            resource_id: dec.read_u8()?,
            raw_q: dec.read_i64()?,
        })
    }
}

/// One non-zero raw-energy spend category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnergyLedgerCostEntryV1 {
    pub category: SimV2EnergyCostCategory,
    /// Cumulative raw Q16.16 energy spent in this category (>= 0).
    pub spent_raw: i64,
}

impl EnergyLedgerCostEntryV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        if self.spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "energy ledger cost entry must be non-negative".to_owned(),
            ));
        }
        enc.write_u16(self.category.as_u16());
        enc.write_i64(self.spent_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let category = SimV2EnergyCostCategory::from_u16(dec.read_u16()?)?;
        let spent_raw = dec.read_i64()?;
        if spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "energy ledger cost entry must be non-negative".to_owned(),
            ));
        }
        Ok(Self {
            category,
            spent_raw,
        })
    }
}

/// Request for [`SimV2QueryId::GetEnergyLedger`] (protocol minor `3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetEnergyLedgerQueryV1 {
    pub snapshot: SnapshotRefV1,
}

impl GetEnergyLedgerQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Read-only conservation energy ledger at a committed snapshot.
///
/// The DTO mirrors the scheduler's authoritative `BalanceAudit` plus the
/// cumulative raw-energy spend counters. It is a derived observational view:
/// it is never persisted, not part of `state_hash`/`ObjectKind`/`ManifestV1`
/// and does not consume RNG or mutate the world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnergyLedgerViewV1 {
    pub snapshot: SnapshotRefV1,
    pub live_cells: u32,
    pub matter_by_resource: Vec<EnergyLedgerResourceV1>,
    pub matter_cells_raw: i64,
    pub matter_fields_raw: i64,
    pub matter_organic_raw: i64,
    pub matter_detritus_pool_raw: i64,
    pub matter_total_raw: i64,
    pub matter_initial_raw: i64,
    pub external_matter_input_raw: i64,
    pub matter_decay_sink_raw: i64,
    pub matter_residual_raw: i64,
    pub cell_free_energy_raw: i64,
    pub potential_raw: i64,
    pub energy_pool_raw: i64,
    pub initial_energy_pool_raw: i64,
    pub external_energy_input_raw: i64,
    pub heat_raw: i64,
    pub energy_residual_raw: i64,
    pub balanced: bool,
    pub spend_by_category: Vec<EnergyLedgerCostEntryV1>,
}

impl EnergyLedgerViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.matter_by_resource.len() != SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT {
            return Err(ProtocolError::InvalidPayload(format!(
                "energy ledger requires {} resources, got {}",
                SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT,
                self.matter_by_resource.len()
            )));
        }
        for (index, resource) in self.matter_by_resource.iter().enumerate() {
            if usize::from(resource.resource_id) != index {
                return Err(ProtocolError::InvalidPayload(
                    "energy ledger resources must be ordered 0..=5".to_owned(),
                ));
            }
        }
        if self.balanced != (self.matter_residual_raw == 0 && self.energy_residual_raw == 0) {
            return Err(ProtocolError::InvalidPayload(
                "energy ledger balanced flag must match zero residuals".to_owned(),
            ));
        }
        if self.spend_by_category.len() > SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "energy_ledger.spend_by_category",
                actual: self.spend_by_category.len() as u64,
                limit: SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.spend_by_category,
            |entry| entry.category.as_u16(),
            "energy_ledger.spend_by_category",
        )?;
        for entry in &self.spend_by_category {
            if entry.spent_raw < 0 {
                return Err(ProtocolError::InvalidPayload(
                    "energy ledger cost entry must be non-negative".to_owned(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u32(self.live_cells);
        enc.write_count_u32(
            self.matter_by_resource.len(),
            SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT,
            "energy_ledger.matter_by_resource",
        )?;
        for resource in &self.matter_by_resource {
            resource.encode_into(enc);
        }
        enc.write_i64(self.matter_cells_raw);
        enc.write_i64(self.matter_fields_raw);
        enc.write_i64(self.matter_organic_raw);
        enc.write_i64(self.matter_detritus_pool_raw);
        enc.write_i64(self.matter_total_raw);
        enc.write_i64(self.matter_initial_raw);
        enc.write_i64(self.external_matter_input_raw);
        enc.write_i64(self.matter_decay_sink_raw);
        enc.write_i64(self.matter_residual_raw);
        enc.write_i64(self.cell_free_energy_raw);
        enc.write_i64(self.potential_raw);
        enc.write_i64(self.energy_pool_raw);
        enc.write_i64(self.initial_energy_pool_raw);
        enc.write_i64(self.external_energy_input_raw);
        enc.write_i64(self.heat_raw);
        enc.write_i64(self.energy_residual_raw);
        enc.write_bool(self.balanced);
        enc.write_count_u32(
            self.spend_by_category.len(),
            SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES,
            "energy_ledger.spend_by_category",
        )?;
        for entry in &self.spend_by_category {
            entry.encode_into(enc)?;
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let live_cells = dec.read_u32()?;
        let resource_count = dec.read_count_u32(
            SIM_V2_ENERGY_LEDGER_RESOURCE_COUNT,
            "energy_ledger.matter_by_resource",
        )?;
        checked_ensure_remaining(dec, resource_count, 9)?;
        let mut matter_by_resource = Vec::with_capacity(resource_count);
        for _ in 0..resource_count {
            matter_by_resource.push(EnergyLedgerResourceV1::decode_from(dec)?);
        }
        let matter_cells_raw = dec.read_i64()?;
        let matter_fields_raw = dec.read_i64()?;
        let matter_organic_raw = dec.read_i64()?;
        let matter_detritus_pool_raw = dec.read_i64()?;
        let matter_total_raw = dec.read_i64()?;
        let matter_initial_raw = dec.read_i64()?;
        let external_matter_input_raw = dec.read_i64()?;
        let matter_decay_sink_raw = dec.read_i64()?;
        let matter_residual_raw = dec.read_i64()?;
        let cell_free_energy_raw = dec.read_i64()?;
        let potential_raw = dec.read_i64()?;
        let energy_pool_raw = dec.read_i64()?;
        let initial_energy_pool_raw = dec.read_i64()?;
        let external_energy_input_raw = dec.read_i64()?;
        let heat_raw = dec.read_i64()?;
        let energy_residual_raw = dec.read_i64()?;
        let balanced = dec.read_bool()?;
        let cost_count = dec.read_count_u32(
            SIM_V2_ENERGY_LEDGER_MAX_COST_CATEGORIES,
            "energy_ledger.spend_by_category",
        )?;
        checked_ensure_remaining(dec, cost_count, 10)?;
        let mut spend_by_category = Vec::with_capacity(cost_count);
        for _ in 0..cost_count {
            spend_by_category.push(EnergyLedgerCostEntryV1::decode_from(dec)?);
        }
        let value = Self {
            snapshot,
            live_cells,
            matter_by_resource,
            matter_cells_raw,
            matter_fields_raw,
            matter_organic_raw,
            matter_detritus_pool_raw,
            matter_total_raw,
            matter_initial_raw,
            external_matter_input_raw,
            matter_decay_sink_raw,
            matter_residual_raw,
            cell_free_energy_raw,
            potential_raw,
            energy_pool_raw,
            initial_energy_pool_raw,
            external_energy_input_raw,
            heat_raw,
            energy_residual_raw,
            balanced,
            spend_by_category,
        };
        value.validate()?;
        Ok(value)
    }
}

//! Snapshot-bound v2.2 read-only requests and typed pages.
use super::*;
use crate::career::{CareerCounters, CellCareerSummary};
use serde::{Deserialize, Serialize};

pub const LEADERBOARD_MINOR: u16 = 2;
pub const MAX_LEADERBOARD_PAGE: usize = 256;
pub const MAX_LEADERBOARD_SCAN: usize = 131_072;
pub const FITNESS_VERSION: u16 = 1;

fn invalid() -> ProtocolError {
    ProtocolError::InvalidPayload("invalid leaderboard payload".into())
}
macro_rules! tags{
    ($name:ident,$($variant:ident=$value:literal),+) => {
        #[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[repr(u8)]
        pub enum $name{$($variant=$value),+}
        impl $name{
            pub const ALL:&[Self]=&[$(Self::$variant),+];
            fn read(d:&mut Decoder<'_>)->Result<Self,ProtocolError>{
                match d.read_u8()?{$($value=>Ok(Self::$variant),)+ _=>Err(invalid())}
            }
        }
    }
}
tags!(RankingGroup, Cells = 0, Genomes = 1, Lineages = 2);
tags!(LifeFilter, All = 0, Alive = 1, Dead = 2);
tags!(
    RankingMetric,
    Longevity = 0,
    Efficiency = 1,
    Reproduction = 2,
    Foraging = 3,
    Defense = 4,
    Innovation = 5,
    EnergyRate = 6,
    MatterRate = 7,
    Offspring = 8,
    Actions = 9,
    Mutations = 10,
    MatterEfficiency = 11,
    Age = 12
);

impl RankingGroup {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cells => "cells",
            Self::Genomes => "genomes",
            Self::Lineages => "lineages",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "cells" => Self::Cells,
            "genomes" => Self::Genomes,
            "lineages" => Self::Lineages,
            _ => return None,
        })
    }
}

impl LifeFilter {
    pub const fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Alive => "alive",
            Self::Dead => "dead",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "all" => Self::All,
            "alive" => Self::Alive,
            "dead" => Self::Dead,
            _ => return None,
        })
    }
}

impl RankingMetric {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Longevity => "longevity",
            Self::Efficiency => "efficiency",
            Self::Reproduction => "reproduction",
            Self::Foraging => "foraging",
            Self::Defense => "defense",
            Self::Innovation => "innovation",
            Self::EnergyRate => "energy_rate",
            Self::MatterRate => "matter_rate",
            Self::Offspring => "offspring",
            Self::Actions => "actions",
            Self::Mutations => "mutations",
            Self::MatterEfficiency => "matter_efficiency",
            Self::Age => "age",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "longevity" => Self::Longevity,
            "efficiency" => Self::Efficiency,
            "reproduction" => Self::Reproduction,
            "foraging" => Self::Foraging,
            "defense" => Self::Defense,
            "innovation" => Self::Innovation,
            "energy_rate" => Self::EnergyRate,
            "matter_rate" => Self::MatterRate,
            "offspring" => Self::Offspring,
            "actions" => Self::Actions,
            "mutations" => Self::Mutations,
            "matter_efficiency" => Self::MatterEfficiency,
            "age" => Self::Age,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub group: RankingGroup,
    pub life: LifeFilter,
    pub cell_id: Option<u64>,
    pub genome: Option<GenomeRefV1>,
    pub lineage: Option<u64>,
    pub from_tick: u64,
    pub to_tick: Option<u64>,
    pub min_age: u64,
    pub min_observations: u32,
    pub sort: RankingMetric,
    pub descending: bool,
    /// First Pareto axis (defaults to `Efficiency`); compared only when available.
    pub pareto_x: RankingMetric,
    /// Second Pareto axis (defaults to `Reproduction`); compared only when available.
    pub pareto_y: RankingMetric,
    pub page: PageRequestV1,
}
impl LeaderboardQueryV1 {
    pub fn new(snapshot: SnapshotRefV1) -> Self {
        Self {
            snapshot,
            group: RankingGroup::Cells,
            life: LifeFilter::All,
            cell_id: None,
            genome: None,
            lineage: None,
            from_tick: 0,
            to_tick: None,
            min_age: 0,
            min_observations: 1,
            sort: RankingMetric::Age,
            descending: true,
            pareto_x: RankingMetric::Efficiency,
            pareto_y: RankingMetric::Reproduction,
            page: PageRequestV1::default(),
        }
    }
    pub fn validate(&self, id: SimV2QueryId) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()?;
        let end = self.to_tick.unwrap_or(self.snapshot.tick);
        if self.from_tick > end || end > self.snapshot.tick || self.min_observations == 0 {
            return Err(invalid());
        }
        if self.page.limit as usize > MAX_LEADERBOARD_PAGE {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "leaderboard.page",
                actual: self.page.limit as u64,
                limit: MAX_LEADERBOARD_PAGE as u64,
            });
        }
        let specific = match id {
            SimV2QueryId::GetCellScorecard => {
                self.cell_id.is_some() && self.group == RankingGroup::Cells
            }
            SimV2QueryId::GetGenomeScorecard => match self.group {
                RankingGroup::Cells => false,
                RankingGroup::Genomes => self.genome.is_some(),
                RankingGroup::Lineages => self.lineage.is_some(),
            },
            SimV2QueryId::GetGenomeLeaderboard => true,
            _ => false,
        };
        if !specific {
            return Err(invalid());
        }
        if id == SimV2QueryId::GetGenomeLeaderboard {
            if self.page.cursor.is_some() {
                self.offset()?;
            }
        } else if self.page.cursor.is_some() {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn cursor(&self, offset: u32) -> Result<Vec<u8>, ProtocolError> {
        let mut q = self.clone();
        q.page.cursor = None;
        let mut e = Encoder::new();
        q.encode_into(&mut e)?;
        e.write_u32(offset);
        let mut out = offset.to_le_bytes().to_vec();
        out.extend_from_slice(blake3::hash(e.as_bytes()).as_bytes());
        Ok(out)
    }
    pub fn offset(&self) -> Result<usize, ProtocolError> {
        let Some(token) = &self.page.cursor else {
            return Ok(0);
        };
        if token.len() != 36 {
            return Err(invalid());
        }
        let offset = u32::from_le_bytes(token[..4].try_into().map_err(|_| invalid())?);
        if offset == 0 || offset as usize > MAX_LEADERBOARD_SCAN || self.cursor(offset)? != *token {
            return Err(invalid());
        }
        Ok(offset as usize)
    }
    pub(super) fn encode_into(&self, e: &mut Encoder) -> Result<(), ProtocolError> {
        self.snapshot.encode_into(e)?;
        e.write_u8(self.group as u8);
        e.write_u8(self.life as u8);
        write_option_u64(e, self.cell_id);
        e.write_bool(self.genome.is_some());
        if let Some(g) = &self.genome {
            g.encode_into(e)
        }
        write_option_u64(e, self.lineage);
        e.write_u64(self.from_tick);
        write_option_u64(e, self.to_tick);
        e.write_u64(self.min_age);
        e.write_u32(self.min_observations);
        e.write_u8(self.sort as u8);
        e.write_bool(self.descending);
        e.write_u8(self.pareto_x as u8);
        e.write_u8(self.pareto_y as u8);
        self.page.encode_into(e)
    }
    pub(super) fn decode_from(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            snapshot: SnapshotRefV1::decode_from(d)?,
            group: RankingGroup::read(d)?,
            life: LifeFilter::read(d)?,
            cell_id: read_option_u64(d)?,
            genome: if d.read_bool()? {
                Some(GenomeRefV1::decode_from(d)?)
            } else {
                None
            },
            lineage: read_option_u64(d)?,
            from_tick: d.read_u64()?,
            to_tick: read_option_u64(d)?,
            min_age: d.read_u64()?,
            min_observations: d.read_u32()?,
            sort: RankingMetric::read(d)?,
            descending: d.read_bool()?,
            pareto_x: RankingMetric::read(d)?,
            pareto_y: RankingMetric::read(d)?,
            page: PageRequestV1::decode_from(d)?,
        })
    }
}
macro_rules! measurements{
    ($($name:ident),+) => {
        #[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct FitnessMetricsV1{$(pub $name:Option<u64>,)+}
        impl FitnessMetricsV1{
            pub fn fields(&self)->impl Iterator<Item=(&'static str,Option<u64>)>{
                [$( (stringify!($name),self.$name), )+].into_iter()
            }
            fn encode_into(&self,e:&mut Encoder){$(write_option_u64(e,self.$name);)+}
            fn read(d:&mut Decoder<'_>)->Result<Self,ProtocolError>{
                Ok(Self{$($name:read_option_u64(d)?,)+})
            }
        }
    };
}
measurements!(
    lifespan_ticks,
    seconds_q16,
    efficiency_q16,
    matter_efficiency_q16,
    energy_per_child_raw,
    matter_per_child_raw,
    energy_rate_q16,
    matter_rate_q16,
    reproduction_q16,
    foraging_q16,
    defense_q16,
    innovation_q16,
    absorption_success_q16,
    attack_success_q16,
    repair_success_q16,
    transfer_success_q16
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScorecardV1 {
    /// Canonical representative, actual cell for a one-cell row.
    pub sample: CellCareerSummary,
    pub living: u32,
    pub dead: u32,
    pub partial: u32,
    pub total_ticks: u64,
    pub max_age: u64,
    pub median_age: u64,
    pub max_depth: u32,
    pub totals: CareerCounters,
    pub metrics: FitnessMetricsV1,
    pub rank: u32,
    pub pareto: Option<bool>,
    pub preview: Option<u16>,
}
impl ScorecardV1 {
    pub fn key(&self, k: RankingMetric) -> Option<u64> {
        use RankingMetric::*;
        let m = &self.metrics;
        match k {
            Longevity => m.lifespan_ticks,
            Efficiency => m.efficiency_q16,
            Reproduction => m.reproduction_q16,
            Foraging => m.foraging_q16,
            Defense => m.defense_q16,
            Innovation => m.innovation_q16,
            EnergyRate => m.energy_rate_q16,
            MatterRate => m.matter_rate_q16,
            MatterEfficiency => m.matter_efficiency_q16,
            Age => Some(self.max_age),
            _ if self.partial > 0 => None,
            Offspring => Some(self.totals.offspring),
            Actions => Some(self.totals.actions),
            Mutations => Some(self.totals.mutations),
        }
    }
    fn encode_into(&self, e: &mut Encoder) {
        self.sample.encode_into(e);
        for n in [self.living, self.dead, self.partial] {
            e.write_u32(n)
        }
        for n in [self.total_ticks, self.max_age, self.median_age] {
            e.write_u64(n)
        }
        e.write_u32(self.max_depth);
        self.totals.encode_into(e);
        self.metrics.encode_into(e);
        e.write_u32(self.rank);
        e.write_bool(self.pareto.is_some());
        if let Some(v) = self.pareto {
            e.write_bool(v)
        }
        e.write_bool(self.preview.is_some());
        if let Some(v) = self.preview {
            e.write_u16(v)
        }
    }
    fn read(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            sample: CellCareerSummary::decode_from(d)?,
            living: d.read_u32()?,
            dead: d.read_u32()?,
            partial: d.read_u32()?,
            total_ticks: d.read_u64()?,
            max_age: d.read_u64()?,
            median_age: d.read_u64()?,
            max_depth: d.read_u32()?,
            totals: CareerCounters::decode_from(d)?,
            metrics: FitnessMetricsV1::read(d)?,
            rank: d.read_u32()?,
            pareto: if d.read_bool()? {
                Some(d.read_bool()?)
            } else {
                None
            },
            preview: if d.read_bool()? {
                Some(d.read_u16()?)
            } else {
                None
            },
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaderboardPageV1 {
    pub snapshot: SnapshotRefV1,
    pub base_hz: u32,
    pub total: u32,
    pub evicted: u64,
    pub next_cursor: Option<Vec<u8>>,
    pub rows: Vec<ScorecardV1>,
    pub previews: Vec<(GenomeRefV1, VisualPhenotypeV1)>,
}
impl LeaderboardPageV1 {
    pub fn truncated(&self) -> bool {
        self.next_cursor.is_some()
    }
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.base_hz == 0
            || self.rows.len() > MAX_LEADERBOARD_PAGE
            || self.previews.len() > self.rows.len()
            || self.total as usize > MAX_LEADERBOARD_SCAN
            || self.rows.len() > self.total as usize
            || self.next_cursor.as_ref().is_some_and(|c| c.len() != 36)
            || self.previews.windows(2).any(|p| p[0].0 >= p[1].0)
            || self
                .rows
                .windows(2)
                .any(|p| p[0].rank.checked_add(1) != Some(p[1].rank))
        {
            return Err(invalid());
        }
        for (_, v) in &self.previews {
            v.validate()?
        }
        for r in &self.rows {
            r.sample.validate(self.snapshot.tick)?;
            let n = r.living.checked_add(r.dead).ok_or_else(invalid)?;
            if n == 0
                || n as usize > MAX_LEADERBOARD_SCAN
                || r.partial > n
                || r.rank == 0
                || r.rank > self.total
                || r.median_age > r.max_age
                || r.max_age > r.total_ticks
                || (r.dead == 0 && r.metrics.lifespan_ticks.is_some())
                || r.preview.is_some_and(|i| {
                    self.previews
                        .get(i as usize)
                        .is_none_or(|p| p.0 != r.sample.genome)
                })
            {
                return Err(invalid());
            }
        }
        if self
            .rows
            .last()
            .is_none_or(|r| (r.rank < self.total) != self.truncated())
            && (self.total != 0 || self.truncated())
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub(super) fn encode_into(&self, e: &mut Encoder) -> Result<(), ProtocolError> {
        self.snapshot.encode_into(e)?;
        e.write_u16(FITNESS_VERSION);
        e.write_u32(self.base_hz);
        e.write_u32(self.total);
        e.write_u64(self.evicted);
        write_option_bytes(
            e,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )?;
        e.write_count_u32(self.rows.len(), MAX_LEADERBOARD_PAGE, "rows")?;
        for r in &self.rows {
            r.encode_into(e)
        }
        e.write_count_u32(self.previews.len(), MAX_LEADERBOARD_PAGE, "previews")?;
        for (g, v) in &self.previews {
            g.encode_into(e);
            v.encode_into(e)?
        }
        Ok(())
    }
    pub(super) fn decode_from(d: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(d)?;
        if d.read_u16()? != FITNESS_VERSION {
            return Err(invalid());
        }
        let base_hz = d.read_u32()?;
        let total = d.read_u32()?;
        let evicted = d.read_u64()?;
        let next_cursor = read_option_bytes(d, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let mut rows = Vec::new();
        for _ in 0..d.read_count_u32(MAX_LEADERBOARD_PAGE, "rows")? {
            rows.push(ScorecardV1::read(d)?)
        }
        let mut previews = Vec::new();
        for _ in 0..d.read_count_u32(MAX_LEADERBOARD_PAGE, "previews")? {
            previews.push((
                GenomeRefV1::decode_from(d)?,
                VisualPhenotypeV1::decode_from(d)?,
            ))
        }
        let page = Self {
            snapshot,
            base_hz,
            total,
            evicted,
            next_cursor,
            rows,
            previews,
        };
        page.validate()?;
        Ok(page)
    }
}

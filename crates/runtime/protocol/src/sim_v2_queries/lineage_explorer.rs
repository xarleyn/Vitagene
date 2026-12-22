use super::*;

// ---------------------------------------------------------------------------
// Cell lineage explorer (protocol v2.4, additive read-only queries)
// ---------------------------------------------------------------------------

/// Protocol minor version carrying the lineage explorer read-only queries.
pub const LINEAGE_EXPLORER_MINOR: u16 = 4;
/// Maximum cells in one lineage map page.
pub const SIM_V2_LINEAGE_MAX_NODES: usize = 512;
/// Maximum typed relations in one lineage map page.
pub const SIM_V2_LINEAGE_MAX_RELATIONS: usize = 1024;
/// Maximum journal/focus events in one response page.
pub const SIM_V2_LINEAGE_MAX_EVENTS: usize = 1024;
/// Maximum energy-history samples returned for the focused cell.
pub const SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES: usize = 256;
/// Maximum division markers returned in an energy series.
pub const SIM_V2_LINEAGE_MAX_DIVISIONS: usize = 256;
/// Maximum branches in one lineage response.
pub const SIM_V2_LINEAGE_MAX_BRANCHES: usize = 256;
/// Maximum instruction/change rows in one genome-comparison page.
pub const SIM_V2_LINEAGE_MAX_COMPARE_ROWS: usize = 2048;
/// Maximum promoter conditions serialized for one gene.
pub const SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS: usize = 32;
/// Maximum promoter targets in one evaluation request.
pub const SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS: usize = 2;
/// Maximum UTF-8 byte length of a lineage text/line excerpt.
pub const SIM_V2_LINEAGE_MAX_TEXT_BYTES: usize = 512;
/// Maximum UTF-8 byte length of a gene or symbol name.
pub const SIM_V2_LINEAGE_MAX_NAME_BYTES: usize = 64;
/// Maximum relations/events attached to one focus cell.
pub const SIM_V2_LINEAGE_MAX_FOCUS_EVENTS: usize = 256;

macro_rules! lineage_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($variant:ident = $value:expr),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($variant),+
        }
        impl $name {
            pub const fn as_u16(self) -> u16 {
                match self {
                    $(Self::$variant => $value),+
                }
            }
            pub fn from_u16(raw: u16) -> Result<Self, ProtocolError> {
                match raw {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }
        impl LWire for $name {
            fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
                enc.write_u16(self.as_u16());
                Ok(())
            }
            fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
                Self::from_u16(dec.read_u16()?)
            }
        }
    };
}

trait LWire: Sized {
    fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError>;
    fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError>;
}

macro_rules! lwire_primitive {
    ($($ty:ty => $write:ident / $read:ident),+ $(,)?) => {
        $(impl LWire for $ty {
            fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
                enc.$write(*self);
                Ok(())
            }
            fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
                dec.$read()
            }
        })+
    };
}

lwire_primitive!(u8 => write_u8 / read_u8, u16 => write_u16 / read_u16, i16 => write_i16 / read_i16, u32 => write_u32 / read_u32, i32 => write_i32 / read_i32, u64 => write_u64 / read_u64, i64 => write_i64 / read_i64, bool => write_bool / read_bool);

impl<T: LWire> LWire for Option<T> {
    fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Some(value) => {
                enc.write_option_tag(true);
                value.lwrite(enc)
            }
            None => {
                enc.write_option_tag(false);
                Ok(())
            }
        }
    }

    fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        if dec.read_option_tag()? {
            Ok(Some(T::lread(dec)?))
        } else {
            Ok(None)
        }
    }
}

impl LWire for GenomeRefV1 {
    fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.encode_into(enc);
        Ok(())
    }

    fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Self::decode_from(dec)
    }
}

fn write_opt_text(
    enc: &mut Encoder,
    value: &Option<String>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    validate_optional_text(value, max_len, field)?;
    write_option_string(enc, value.as_deref(), max_len, field)
}

fn read_opt_text(
    dec: &mut Decoder<'_>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<String>, ProtocolError> {
    let value = read_option_string(dec, max_len, field)?;
    validate_optional_text(&value, max_len, field)?;
    Ok(value)
}

fn write_list<T: LWire>(
    enc: &mut Encoder,
    items: &[T],
    max: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    enc.write_count_u32(items.len(), max, field)?;
    for item in items {
        item.lwrite(enc)?;
    }
    Ok(())
}

fn read_list<T: LWire>(
    dec: &mut Decoder<'_>,
    max: usize,
    field: &'static str,
) -> Result<Vec<T>, ProtocolError> {
    let count = dec.read_count_u32(max, field)?;
    let mut items = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        items.push(T::lread(dec)?);
    }
    Ok(items)
}

fn check_list_len<T>(items: &[T], max: usize, field: &'static str) -> Result<(), ProtocolError> {
    if items.len() > max {
        return Err(ProtocolError::LengthLimitExceeded {
            field,
            actual: items.len() as u64,
            limit: max as u64,
        });
    }
    Ok(())
}

macro_rules! lwire_dto {
    ($($ty:ty),+ $(,)?) => {
        $(impl LWire for $ty {
            fn lwrite(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
                self.encode_into(enc)
            }
            fn lread(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
                Self::decode_from(dec)
            }
        })+
    };
}

lineage_enum! {
    /// Life status of one cell record at the snapshot.
    pub enum LineageLifeStatusV1 {
        Alive = 1,
        Dead = 2,
        Unknown = 3,
    }
}

lineage_enum! {
    /// How a cell came into existence. `Unknown` is never an invented founder.
    pub enum LineageOriginKindV1 {
        Founder = 1,
        Injection = 2,
        Division = 3,
        Unknown = 4,
    }
}

lineage_enum! {
    /// Typed relation between two lineage nodes. Horizontal transfer and the
    /// second crossover source never add a vertical generation.
    pub enum LineageRelationKindV1 {
        Birth = 1,
        CrossoverSource = 2,
        HorizontalTransfer = 3,
    }
}

lineage_enum! {
    /// Stable event taxonomy used by the map labels and the journal.
    pub enum LineageEventKindV1 {
        Founder = 1,
        Injection = 2,
        Birth = 3,
        BirthUnchanged = 4,
        Mutation = 5,
        HorizontalTransfer = 6,
        Crossover = 7,
        Death = 8,
        ProgramReplacement = 9,
    }
}

lineage_enum! {
    /// Why a piece of lineage history is incomplete. Never invented ancestry.
    pub enum LineageUnavailableReasonV1 {
        ArchiveEvicted = 1,
        ObservationStartedLater = 2,
        MissingParentRecord = 3,
        MissingGenome = 4,
        UnsupportedGenome = 5,
        MissingEventHistory = 6,
        MissingEnergyHistory = 7,
        EnergyHistoryEvicted = 8,
        WorkLimitReached = 9,
        MissingChannelInput = 10,
        MissingGeneActivity = 11,
        GeneNotFound = 12,
        NoHistory = 13,
        NeedMoreData = 14,
        WorldChanged = 15,
        CellNotFound = 16,
        InvalidCursor = 17,
        GenomeUndecodable = 18,
        ConfirmationsIncomplete = 19,
        MultipleCandidates = 20,
        DonorCellUnknown = 21,
        MissingGenomeAtBirth = 22,
        MissingParentGenome = 23,
        NoEnergySeries = 24,
    }
}

lineage_enum! {
    /// Precision of an aggregate count.
    pub enum LineageCountKindV1 {
        Exact = 1,
        LowerBound = 2,
        Unknown = 3,
    }
}

lineage_enum! {
    /// Observable fate of a branch. `Extinct` requires complete observation.
    pub enum LineageBranchFateV1 {
        Alive = 1,
        Extinct = 2,
        Unknown = 3,
    }
}

lineage_enum! {
    /// Permanent death cause code mirrored from the career ledger (1..=7).
    pub enum LineageDeathCauseV1 {
        MaintenanceUnpaid = 1,
        MembraneRuptured = 2,
        DamageLimitExceeded = 3,
        BiomassCollapsed = 4,
        Environmental = 5,
        ToxinDamage = 6,
        UserCommand = 7,
        Unknown = 8,
    }
}

lineage_enum! {
    /// Dominant structural kind of one observed program change.
    pub enum LineageProgramChangeKindV1 {
        Identical = 1,
        GeneAdded = 2,
        GeneRemoved = 3,
        GeneModified = 4,
        PromoterChanged = 5,
        PriorityChanged = 6,
        ExpressionCostChanged = 7,
        InstructionChanged = 8,
        ConstantChanged = 9,
        NoncodingChanged = 10,
        MutatorChanged = 11,
        Multiple = 12,
        Unavailable = 13,
    }
}

lineage_enum! {
    /// Per-slot gene alignment kind (positional for VGEN v1, assumed).
    pub enum LineageGeneDiffKindV1 {
        Identical = 1,
        Added = 2,
        Removed = 3,
        Modified = 4,
    }
}

lineage_enum! {
    /// Instruction-word difference kind under positional alignment.
    pub enum LineageWordDiffKindV1 {
        Replaced = 1,
        Inserted = 2,
        Removed = 3,
    }
}

lineage_enum! {
    /// Constant-pool difference kind.
    pub enum LineageConstantDiffKindV1 {
        Changed = 1,
        Inserted = 2,
        Removed = 3,
    }
}

lineage_enum! {
    /// Whether gene alignment is proven or assumed.
    pub enum LineageAlignmentBasisV1 {
        AssumedByPosition = 1,
        ConfirmedByProvenance = 2,
    }
}

lineage_enum! {
    /// Promoter boolean combining rule.
    pub enum LineagePromoterLogicV1 {
        All = 1,
        Any = 2,
    }
}

lineage_enum! {
    /// Promoter condition input source.
    pub enum LineageConditionSourceKindV1 {
        Channel = 1,
        GeneActive = 2,
    }
}

lineage_enum! {
    /// Promoter comparison operator (matches `CompareOp`).
    pub enum LineageCompareOpV1 {
        Lt = 1,
        Le = 2,
        Gt = 3,
        Ge = 4,
        Eq = 5,
        Ne = 6,
    }
}

lineage_enum! {
    /// Result of evaluating one promoter with the supplied/known inputs.
    pub enum LineagePromoterOutcomeV1 {
        Satisfied = 1,
        Unsatisfied = 2,
        Unavailable = 3,
    }
}

lineage_enum! {
    /// Truth value of one condition or sub-expression.
    pub enum LineageTruthV1 {
        True = 1,
        False = 2,
        Unknown = 3,
    }
}

lineage_enum! {
    /// Where a promoter input value came from.
    pub enum LineageInputOriginV1 {
        PlayerOverride = 1,
        Snapshot = 2,
        Missing = 3,
    }
}

lineage_enum! {
    /// Which side of a genome comparison is unavailable.
    pub enum LineageGenomeSideV1 {
        Left = 1,
        Right = 2,
    }
}

/// Precision-qualified non-negative aggregate count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageCountV1 {
    pub kind: LineageCountKindV1,
    pub value: u64,
}

impl LineageCountV1 {
    pub const fn exact(value: u64) -> Self {
        Self {
            kind: LineageCountKindV1::Exact,
            value,
        }
    }
    pub const fn lower_bound(value: u64) -> Self {
        Self {
            kind: LineageCountKindV1::LowerBound,
            value,
        }
    }
    pub const fn unknown() -> Self {
        Self {
            kind: LineageCountKindV1::Unknown,
            value: 0,
        }
    }
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.kind == LineageCountKindV1::Unknown && self.value != 0 {
            return Err(ProtocolError::InvalidPayload(
                "unknown lineage count must carry value 0".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.kind.lwrite(enc)?;
        self.value.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            kind: LineageCountKindV1::lread(dec)?,
            value: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One explicit notice explaining a completeness boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNoticeV1 {
    pub reason: LineageUnavailableReasonV1,
    pub at_tick: Option<u64>,
}

impl LineageNoticeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.reason.lwrite(enc)?;
        self.at_tick.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            reason: LineageUnavailableReasonV1::lread(dec)?,
            at_tick: Option::<u64>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Snapshot-scoped completeness and reliability window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCompletenessV1 {
    pub complete: bool,
    pub reliable_from_tick: Option<u64>,
    pub notices: Vec<LineageNoticeV1>,
}

impl LineageCompletenessV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        check_list_len(&self.notices, SIM_V2_LINEAGE_MAX_EVENTS, "lineage.notices")?;
        for notice in &self.notices {
            notice.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.complete.lwrite(enc)?;
        self.reliable_from_tick.lwrite(enc)?;
        write_list(
            enc,
            &self.notices,
            SIM_V2_LINEAGE_MAX_EVENTS,
            "lineage.notices",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            complete: dec.read_bool()?,
            reliable_from_tick: Option::<u64>::lread(dec)?,
            notices: read_list(dec, SIM_V2_LINEAGE_MAX_EVENTS, "lineage.notices")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Compact structured summary of a program difference or birth change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageProgramChangeV1 {
    pub kind: LineageProgramChangeKindV1,
    pub gene_index: Option<u16>,
    pub gene_name: Option<String>,
    pub genes_added: u16,
    pub genes_removed: u16,
    pub genes_modified: u16,
    pub promoter_changes: u16,
    pub priority_changes: u16,
    pub cost_changes: u16,
    pub instruction_changes: u16,
    pub constant_changes: u16,
    pub noncoding_changed: bool,
    pub mutator_changed: bool,
    pub alignment_assumed: bool,
    pub energy_threshold_before_q16_16: Option<i32>,
    pub energy_threshold_after_q16_16: Option<i32>,
    pub unavailable: bool,
}

impl LineageProgramChangeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(
            &self.gene_name,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.change.gene_name",
        )
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.kind.lwrite(enc)?;
        self.gene_index.lwrite(enc)?;
        write_opt_text(
            enc,
            &self.gene_name,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.change.gene_name",
        )?;
        self.genes_added.lwrite(enc)?;
        self.genes_removed.lwrite(enc)?;
        self.genes_modified.lwrite(enc)?;
        self.promoter_changes.lwrite(enc)?;
        self.priority_changes.lwrite(enc)?;
        self.cost_changes.lwrite(enc)?;
        self.instruction_changes.lwrite(enc)?;
        self.constant_changes.lwrite(enc)?;
        self.noncoding_changed.lwrite(enc)?;
        self.mutator_changed.lwrite(enc)?;
        self.alignment_assumed.lwrite(enc)?;
        self.energy_threshold_before_q16_16.lwrite(enc)?;
        self.energy_threshold_after_q16_16.lwrite(enc)?;
        self.unavailable.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            kind: LineageProgramChangeKindV1::lread(dec)?,
            gene_index: Option::<u16>::lread(dec)?,
            gene_name: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.change.gene_name",
            )?,
            genes_added: dec.read_u16()?,
            genes_removed: dec.read_u16()?,
            genes_modified: dec.read_u16()?,
            promoter_changes: dec.read_u16()?,
            priority_changes: dec.read_u16()?,
            cost_changes: dec.read_u16()?,
            instruction_changes: dec.read_u16()?,
            constant_changes: dec.read_u16()?,
            noncoding_changed: dec.read_bool()?,
            mutator_changed: dec.read_bool()?,
            alignment_assumed: dec.read_bool()?,
            energy_threshold_before_q16_16: Option::<i32>::lread(dec)?,
            energy_threshold_after_q16_16: Option::<i32>::lread(dec)?,
            unavailable: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

lwire_dto!(
    LineageCountV1,
    LineageNoticeV1,
    LineageCompletenessV1,
    LineageProgramChangeV1,
);

/// Maximum explicit gap reasons on one node/passport/event.
pub const SIM_V2_LINEAGE_MAX_GAPS: usize = 64;

/// One cell node in the lineage map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageMapNodeV1 {
    pub cell_id: u64,
    pub status: LineageLifeStatusV1,
    pub details_available: bool,
    pub genome: Option<GenomeRefV1>,
    pub birth_genome: Option<GenomeRefV1>,
    pub birth_tick: Option<u64>,
    pub death_tick: Option<u64>,
    pub birth_depth: Option<u32>,
    pub parent_cell_id: Option<u64>,
    pub origin: LineageOriginKindV1,
    pub origin_confirmed: bool,
    pub lineage_id: Option<u64>,
    pub branch_id: Option<u64>,
    pub branch_lane: u32,
    pub children: LineageCountV1,
    pub living_children: LineageCountV1,
    pub latest_change: Option<LineageProgramChangeV1>,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineageMapNodeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_cell_id == Some(self.cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "lineage node cannot be its own parent".to_owned(),
            ));
        }
        self.children.validate()?;
        self.living_children.validate()?;
        if self.living_children.kind == LineageCountKindV1::Exact
            && self.children.kind == LineageCountKindV1::Exact
            && self.living_children.value > self.children.value
        {
            return Err(ProtocolError::InvalidPayload(
                "lineage node living children exceed total children".to_owned(),
            ));
        }
        if let Some(change) = &self.latest_change {
            change.validate()?;
        }
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.node.gaps")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        self.status.lwrite(enc)?;
        self.details_available.lwrite(enc)?;
        self.genome.lwrite(enc)?;
        self.birth_genome.lwrite(enc)?;
        self.birth_tick.lwrite(enc)?;
        self.death_tick.lwrite(enc)?;
        self.birth_depth.lwrite(enc)?;
        self.parent_cell_id.lwrite(enc)?;
        self.origin.lwrite(enc)?;
        self.origin_confirmed.lwrite(enc)?;
        self.lineage_id.lwrite(enc)?;
        self.branch_id.lwrite(enc)?;
        self.branch_lane.lwrite(enc)?;
        self.children.lwrite(enc)?;
        self.living_children.lwrite(enc)?;
        self.latest_change.lwrite(enc)?;
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.node.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            status: LineageLifeStatusV1::lread(dec)?,
            details_available: dec.read_bool()?,
            genome: Option::<GenomeRefV1>::lread(dec)?,
            birth_genome: Option::<GenomeRefV1>::lread(dec)?,
            birth_tick: Option::<u64>::lread(dec)?,
            death_tick: Option::<u64>::lread(dec)?,
            birth_depth: Option::<u32>::lread(dec)?,
            parent_cell_id: Option::<u64>::lread(dec)?,
            origin: LineageOriginKindV1::lread(dec)?,
            origin_confirmed: dec.read_bool()?,
            lineage_id: Option::<u64>::lread(dec)?,
            branch_id: Option::<u64>::lread(dec)?,
            branch_lane: dec.read_u32()?,
            children: LineageCountV1::lread(dec)?,
            living_children: LineageCountV1::lread(dec)?,
            latest_change: Option::<LineageProgramChangeV1>::lread(dec)?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.node.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed lineage relation. Birth is vertical; crossover source and horizontal
/// transfer are genetic contributions that never add a generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRelationV1 {
    pub relation_id: u64,
    pub kind: LineageRelationKindV1,
    pub from_cell_id: Option<u64>,
    pub from_genome: Option<GenomeRefV1>,
    pub from_lineage_id: Option<u64>,
    pub to_cell_id: u64,
    pub genome: Option<GenomeRefV1>,
    pub tick: Option<u64>,
    pub confirmed: bool,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineageRelationV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.kind == LineageRelationKindV1::Birth && self.from_cell_id == Some(self.to_cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "lineage birth relation cannot point to itself".to_owned(),
            ));
        }
        if self.from_cell_id.is_none()
            && self.from_genome.is_none()
            && self.from_lineage_id.is_none()
        {
            return Err(ProtocolError::InvalidPayload(
                "lineage relation requires a source cell, genome or lineage".to_owned(),
            ));
        }
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.relation.gaps")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.relation_id.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        self.from_cell_id.lwrite(enc)?;
        self.from_genome.lwrite(enc)?;
        self.from_lineage_id.lwrite(enc)?;
        self.to_cell_id.lwrite(enc)?;
        self.genome.lwrite(enc)?;
        self.tick.lwrite(enc)?;
        self.confirmed.lwrite(enc)?;
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.relation.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            relation_id: dec.read_u64()?,
            kind: LineageRelationKindV1::lread(dec)?,
            from_cell_id: Option::<u64>::lread(dec)?,
            from_genome: Option::<GenomeRefV1>::lread(dec)?,
            from_lineage_id: Option::<u64>::lread(dec)?,
            to_cell_id: dec.read_u64()?,
            genome: Option::<GenomeRefV1>::lread(dec)?,
            tick: Option::<u64>::lread(dec)?,
            confirmed: dec.read_bool()?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.relation.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Detailed passport of the focused cell (biography, counts, current state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePassportV1 {
    pub cell_id: u64,
    pub status: LineageLifeStatusV1,
    pub origin: LineageOriginKindV1,
    pub origin_confirmed: bool,
    pub birth_tick: Option<u64>,
    pub observed_from: Option<u64>,
    pub death_tick: Option<u64>,
    pub death_cause: Option<LineageDeathCauseV1>,
    pub birth_depth: Option<u32>,
    pub age_ticks: Option<u64>,
    pub age_lower_bound: bool,
    pub energy_q16_16: Option<i32>,
    pub biomass_q16_16: Option<i32>,
    pub measured_at_tick: Option<u64>,
    pub genome: Option<GenomeRefV1>,
    pub birth_genome: Option<GenomeRefV1>,
    pub parent_cell_id: Option<u64>,
    pub parent_genome_at_division: Option<GenomeRefV1>,
    pub origin_event_id: Option<u64>,
    pub direct_children: LineageCountV1,
    pub living_children: LineageCountV1,
    pub direct_descendants: LineageCountV1,
    pub living_descendants: LineageCountV1,
    pub branch_fate: LineageBranchFateV1,
    pub branch_fate_confirmed: bool,
    pub counters: crate::career::CareerCounters,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineagePassportV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_cell_id == Some(self.cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "lineage passport cannot be its own parent".to_owned(),
            ));
        }
        if self.death_tick.is_some() && self.status == LineageLifeStatusV1::Alive {
            return Err(ProtocolError::InvalidPayload(
                "alive lineage passport cannot carry a death tick".to_owned(),
            ));
        }
        self.direct_children.validate()?;
        self.living_children.validate()?;
        self.direct_descendants.validate()?;
        self.living_descendants.validate()?;
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.passport.gaps")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        self.status.lwrite(enc)?;
        self.origin.lwrite(enc)?;
        self.origin_confirmed.lwrite(enc)?;
        self.birth_tick.lwrite(enc)?;
        self.observed_from.lwrite(enc)?;
        self.death_tick.lwrite(enc)?;
        self.death_cause.lwrite(enc)?;
        self.birth_depth.lwrite(enc)?;
        self.age_ticks.lwrite(enc)?;
        self.age_lower_bound.lwrite(enc)?;
        self.energy_q16_16.lwrite(enc)?;
        self.biomass_q16_16.lwrite(enc)?;
        self.measured_at_tick.lwrite(enc)?;
        self.genome.lwrite(enc)?;
        self.birth_genome.lwrite(enc)?;
        self.parent_cell_id.lwrite(enc)?;
        self.parent_genome_at_division.lwrite(enc)?;
        self.origin_event_id.lwrite(enc)?;
        self.direct_children.lwrite(enc)?;
        self.living_children.lwrite(enc)?;
        self.direct_descendants.lwrite(enc)?;
        self.living_descendants.lwrite(enc)?;
        self.branch_fate.lwrite(enc)?;
        self.branch_fate_confirmed.lwrite(enc)?;
        self.counters.encode_into(enc);
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.passport.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            status: LineageLifeStatusV1::lread(dec)?,
            origin: LineageOriginKindV1::lread(dec)?,
            origin_confirmed: dec.read_bool()?,
            birth_tick: Option::<u64>::lread(dec)?,
            observed_from: Option::<u64>::lread(dec)?,
            death_tick: Option::<u64>::lread(dec)?,
            death_cause: Option::<LineageDeathCauseV1>::lread(dec)?,
            birth_depth: Option::<u32>::lread(dec)?,
            age_ticks: Option::<u64>::lread(dec)?,
            age_lower_bound: dec.read_bool()?,
            energy_q16_16: Option::<i32>::lread(dec)?,
            biomass_q16_16: Option::<i32>::lread(dec)?,
            measured_at_tick: Option::<u64>::lread(dec)?,
            genome: Option::<GenomeRefV1>::lread(dec)?,
            birth_genome: Option::<GenomeRefV1>::lread(dec)?,
            parent_cell_id: Option::<u64>::lread(dec)?,
            parent_genome_at_division: Option::<GenomeRefV1>::lread(dec)?,
            origin_event_id: Option::<u64>::lread(dec)?,
            direct_children: LineageCountV1::lread(dec)?,
            living_children: LineageCountV1::lread(dec)?,
            direct_descendants: LineageCountV1::lread(dec)?,
            living_descendants: LineageCountV1::lread(dec)?,
            branch_fate: LineageBranchFateV1::lread(dec)?,
            branch_fate_confirmed: dec.read_bool()?,
            counters: crate::career::CareerCounters::decode_from(dec)?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.passport.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One ordered journal/map event bound to a concrete cell and program version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageJournalEventV1 {
    pub event_id: u64,
    pub tick: u64,
    pub sequence: u32,
    pub kind: LineageEventKindV1,
    pub cell_id: u64,
    pub related_cell_id: Option<u64>,
    pub donor_genome: Option<GenomeRefV1>,
    pub genome_before: Option<GenomeRefV1>,
    pub genome_after: Option<GenomeRefV1>,
    pub change: Option<LineageProgramChangeV1>,
    pub branch_id: Option<u64>,
    pub lane: u32,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineageJournalEventV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Some(change) = &self.change {
            change.validate()?;
        }
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.event.gaps")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.event_id.lwrite(enc)?;
        self.tick.lwrite(enc)?;
        self.sequence.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        self.cell_id.lwrite(enc)?;
        self.related_cell_id.lwrite(enc)?;
        self.donor_genome.lwrite(enc)?;
        self.genome_before.lwrite(enc)?;
        self.genome_after.lwrite(enc)?;
        self.change.lwrite(enc)?;
        self.branch_id.lwrite(enc)?;
        self.lane.lwrite(enc)?;
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.event.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            event_id: dec.read_u64()?,
            tick: dec.read_u64()?,
            sequence: dec.read_u32()?,
            kind: LineageEventKindV1::lread(dec)?,
            cell_id: dec.read_u64()?,
            related_cell_id: Option::<u64>::lread(dec)?,
            donor_genome: Option::<GenomeRefV1>::lread(dec)?,
            genome_before: Option::<GenomeRefV1>::lread(dec)?,
            genome_after: Option::<GenomeRefV1>::lread(dec)?,
            change: Option::<LineageProgramChangeV1>::lread(dec)?,
            branch_id: Option::<u64>::lread(dec)?,
            lane: dec.read_u32()?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.event.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One real energy/biomass measurement for the focused cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageEnergySampleV1 {
    pub tick: u64,
    pub energy_q16_16: i32,
    pub biomass_q16_16: Option<i32>,
    pub segment: u32,
}

impl LineageEnergySampleV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.tick.lwrite(enc)?;
        self.energy_q16_16.lwrite(enc)?;
        self.biomass_q16_16.lwrite(enc)?;
        self.segment.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            tick: dec.read_u64()?,
            energy_q16_16: dec.read_i32()?,
            biomass_q16_16: Option::<i32>::lread(dec)?,
            segment: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Division marker on the focused cell's energy timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEnergyDivisionV1 {
    pub tick: u64,
    pub child_cell_id: Option<u64>,
    pub child_genome: Option<GenomeRefV1>,
}

impl LineageEnergyDivisionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.tick.lwrite(enc)?;
        self.child_cell_id.lwrite(enc)?;
        self.child_genome.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            tick: dec.read_u64()?,
            child_cell_id: Option::<u64>::lread(dec)?,
            child_genome: Option::<GenomeRefV1>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Bounded observational energy series with explicit segments and gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEnergySeriesV1 {
    pub cell_id: u64,
    pub samples: Vec<LineageEnergySampleV1>,
    pub divisions: Vec<LineageEnergyDivisionV1>,
    pub sampling_interval_ticks: u32,
    pub capacity: u32,
    pub evicted_samples: u64,
    pub observed_from_tick: Option<u64>,
    pub observed_until_tick: Option<u64>,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineageEnergySeriesV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        check_list_len(
            &self.samples,
            SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES,
            "lineage.energy.samples",
        )?;
        check_list_len(
            &self.divisions,
            SIM_V2_LINEAGE_MAX_DIVISIONS,
            "lineage.energy.divisions",
        )?;
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.energy.gaps")?;
        for sample in &self.samples {
            sample.validate()?;
        }
        validate_strictly_sorted_by(&self.samples, |s| s.tick, "lineage.energy.samples")?;
        for division in &self.divisions {
            division.validate()?;
        }
        validate_strictly_sorted_by(
            &self.divisions,
            |d| (d.tick, d.child_cell_id.unwrap_or(0)),
            "lineage.energy.divisions",
        )?;
        let mut prev_segment = 0u32;
        for sample in &self.samples {
            if sample.segment < prev_segment {
                return Err(ProtocolError::InvalidPayload(
                    "lineage energy sample segments must be nondecreasing".to_owned(),
                ));
            }
            prev_segment = sample.segment;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        write_list(
            enc,
            &self.samples,
            SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES,
            "lineage.energy.samples",
        )?;
        write_list(
            enc,
            &self.divisions,
            SIM_V2_LINEAGE_MAX_DIVISIONS,
            "lineage.energy.divisions",
        )?;
        self.sampling_interval_ticks.lwrite(enc)?;
        self.capacity.lwrite(enc)?;
        self.evicted_samples.lwrite(enc)?;
        self.observed_from_tick.lwrite(enc)?;
        self.observed_until_tick.lwrite(enc)?;
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.energy.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            samples: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES,
                "lineage.energy.samples",
            )?,
            divisions: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_DIVISIONS,
                "lineage.energy.divisions",
            )?,
            sampling_interval_ticks: dec.read_u32()?,
            capacity: dec.read_u32()?,
            evicted_samples: dec.read_u64()?,
            observed_from_tick: Option::<u64>::lread(dec)?,
            observed_until_tick: Option::<u64>::lread(dec)?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.energy.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One branch/lane in the family view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageBranchV1 {
    pub branch_id: u64,
    pub lane: u32,
    pub root_cell_id: Option<u64>,
    pub fate: LineageBranchFateV1,
    pub fate_confirmed: bool,
    pub cells_known: u64,
    pub living_cells: LineageCountV1,
}

impl LineageBranchV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.living_cells.validate()
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.branch_id.lwrite(enc)?;
        self.lane.lwrite(enc)?;
        self.root_cell_id.lwrite(enc)?;
        self.fate.lwrite(enc)?;
        self.fate_confirmed.lwrite(enc)?;
        self.cells_known.lwrite(enc)?;
        self.living_cells.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            branch_id: dec.read_u64()?,
            lane: dec.read_u32()?,
            root_cell_id: Option::<u64>::lread(dec)?,
            fate: LineageBranchFateV1::lread(dec)?,
            fate_confirmed: dec.read_bool()?,
            cells_known: dec.read_u64()?,
            living_cells: LineageCountV1::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Bounded family aggregate for the map header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageFamilySummaryV1 {
    pub known_cells: u64,
    pub living_cells: LineageCountV1,
    pub branch_count: u64,
    pub extinct_branches: u64,
    pub complete: bool,
}

impl LineageFamilySummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.living_cells.validate()
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.known_cells.lwrite(enc)?;
        self.living_cells.lwrite(enc)?;
        self.branch_count.lwrite(enc)?;
        self.extinct_branches.lwrite(enc)?;
        self.complete.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            known_cells: dec.read_u64()?,
            living_cells: LineageCountV1::lread(dec)?,
            branch_count: dec.read_u64()?,
            extinct_branches: dec.read_u64()?,
            complete: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

lwire_dto!(
    LineageMapNodeV1,
    LineageRelationV1,
    LineagePassportV1,
    LineageJournalEventV1,
    LineageEnergySampleV1,
    LineageEnergyDivisionV1,
    LineageEnergySeriesV1,
    LineageBranchV1,
    LineageFamilySummaryV1,
);

/// Request for [`SimV2QueryId::GetLineageHead`].
///
/// `snapshot` carries the world/branch/epoch identity of one lineage screen
/// generation; its `tick`/`revision` may lag behind the committed host state.
/// The host resolves the current committed snapshot for that identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageHeadQueryV1 {
    pub snapshot: SnapshotRefV1,
}

impl GetLineageHeadQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.snapshot.snapshot_token.is_some() {
            return Err(ProtocolError::InvalidPayload(
                "GetLineageHead snapshot must not carry a snapshot_token".to_owned(),
            ));
        }
        Ok(())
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

/// Current committed snapshot head for one lineage screen generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageHeadViewV1 {
    pub snapshot: SnapshotRefV1,
}

impl LineageHeadViewV1 {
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

/// Request for [`SimV2QueryId::GetLineageMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageMapQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub expand_cell_id: Option<u64>,
    pub max_depth: u32,
    pub page: PageRequestV1,
}

impl GetLineageMapQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()?;
        if !(1..=16).contains(&self.max_depth) {
            return Err(ProtocolError::InvalidPayload(format!(
                "lineage map max_depth {} out of range 1..=16",
                self.max_depth
            )));
        }
        if self.page.limit as usize > SIM_V2_LINEAGE_MAX_NODES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.map.page",
                actual: self.page.limit as u64,
                limit: SIM_V2_LINEAGE_MAX_NODES as u64,
            });
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.cell_id.lwrite(enc)?;
        self.expand_cell_id.lwrite(enc)?;
        self.max_depth.lwrite(enc)?;
        write_page_request(enc, &self.page)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            cell_id: dec.read_u64()?,
            expand_cell_id: Option::<u64>::lread(dec)?,
            max_depth: dec.read_u32()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Bounded map result around one focused cell, from one committed snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageMapViewV1 {
    pub snapshot: SnapshotRefV1,
    pub focus_cell_id: u64,
    pub expanded_cell_id: u64,
    pub nodes: Vec<LineageMapNodeV1>,
    pub relations: Vec<LineageRelationV1>,
    pub focus_events: Vec<LineageJournalEventV1>,
    pub energy: LineageEnergySeriesV1,
    pub passport: LineagePassportV1,
    pub family: LineageFamilySummaryV1,
    pub branches: Vec<LineageBranchV1>,
    pub completeness: LineageCompletenessV1,
    pub next_cursor: Option<Vec<u8>>,
}

impl LineageMapViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.passport.validate()?;
        if self.passport.cell_id != self.focus_cell_id {
            return Err(ProtocolError::InvalidPayload(
                "lineage map passport must describe the focus cell".to_owned(),
            ));
        }
        if self.energy.cell_id != self.focus_cell_id {
            return Err(ProtocolError::InvalidPayload(
                "lineage map energy series must describe the focus cell".to_owned(),
            ));
        }
        check_list_len(&self.nodes, SIM_V2_LINEAGE_MAX_NODES, "lineage.map.nodes")?;
        for node in &self.nodes {
            node.validate()?;
        }
        validate_strictly_sorted_by(&self.nodes, |n| n.cell_id, "lineage.map.nodes")?;
        if self.nodes.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "lineage map page must contain at least one node".to_owned(),
            ));
        }
        check_list_len(
            &self.relations,
            SIM_V2_LINEAGE_MAX_RELATIONS,
            "lineage.map.relations",
        )?;
        for relation in &self.relations {
            relation.validate()?;
        }
        validate_strictly_sorted_by(&self.relations, |r| r.relation_id, "lineage.map.relations")?;
        check_list_len(
            &self.focus_events,
            SIM_V2_LINEAGE_MAX_FOCUS_EVENTS,
            "lineage.map.focus_events",
        )?;
        for event in &self.focus_events {
            event.validate()?;
        }
        validate_strictly_sorted_by(
            &self.focus_events,
            |e| (e.tick, e.event_id),
            "lineage.map.focus_events",
        )?;
        self.energy.validate()?;
        self.family.validate()?;
        check_list_len(
            &self.branches,
            SIM_V2_LINEAGE_MAX_BRANCHES,
            "lineage.map.branches",
        )?;
        for branch in &self.branches {
            branch.validate()?;
        }
        validate_strictly_sorted_by(&self.branches, |b| b.branch_id, "lineage.map.branches")?;
        self.completeness.validate()?;
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.focus_cell_id.lwrite(enc)?;
        self.expanded_cell_id.lwrite(enc)?;
        write_list(
            enc,
            &self.nodes,
            SIM_V2_LINEAGE_MAX_NODES,
            "lineage.map.nodes",
        )?;
        write_list(
            enc,
            &self.relations,
            SIM_V2_LINEAGE_MAX_RELATIONS,
            "lineage.map.relations",
        )?;
        write_list(
            enc,
            &self.focus_events,
            SIM_V2_LINEAGE_MAX_FOCUS_EVENTS,
            "lineage.map.focus_events",
        )?;
        self.energy.lwrite(enc)?;
        self.passport.lwrite(enc)?;
        self.family.lwrite(enc)?;
        write_list(
            enc,
            &self.branches,
            SIM_V2_LINEAGE_MAX_BRANCHES,
            "lineage.map.branches",
        )?;
        self.completeness.lwrite(enc)?;
        write_option_cursor(enc, &self.next_cursor)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            focus_cell_id: dec.read_u64()?,
            expanded_cell_id: dec.read_u64()?,
            nodes: read_list(dec, SIM_V2_LINEAGE_MAX_NODES, "lineage.map.nodes")?,
            relations: read_list(dec, SIM_V2_LINEAGE_MAX_RELATIONS, "lineage.map.relations")?,
            focus_events: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_FOCUS_EVENTS,
                "lineage.map.focus_events",
            )?,
            energy: LineageEnergySeriesV1::lread(dec)?,
            passport: LineagePassportV1::lread(dec)?,
            family: LineageFamilySummaryV1::lread(dec)?,
            branches: read_list(dec, SIM_V2_LINEAGE_MAX_BRANCHES, "lineage.map.branches")?,
            completeness: LineageCompletenessV1::lread(dec)?,
            next_cursor: read_option_cursor(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetLineageJournal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageJournalQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub focus_cell_id: u64,
    pub page: PageRequestV1,
}

impl GetLineageJournalQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()?;
        if self.page.limit as usize > SIM_V2_LINEAGE_MAX_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.journal.page",
                actual: self.page.limit as u64,
                limit: SIM_V2_LINEAGE_MAX_EVENTS as u64,
            });
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.focus_cell_id.lwrite(enc)?;
        write_page_request(enc, &self.page)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            focus_cell_id: dec.read_u64()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Paged journal of the family connected to `focus_cell_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageJournalViewV1 {
    pub snapshot: SnapshotRefV1,
    pub focus_cell_id: u64,
    pub events: Vec<LineageJournalEventV1>,
    pub branches: Vec<LineageBranchV1>,
    pub family: LineageFamilySummaryV1,
    pub completeness: LineageCompletenessV1,
    pub next_cursor: Option<Vec<u8>>,
}

impl LineageJournalViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        check_list_len(
            &self.events,
            SIM_V2_LINEAGE_MAX_EVENTS,
            "lineage.journal.events",
        )?;
        for event in &self.events {
            event.validate()?;
        }
        validate_strictly_sorted_by(
            &self.events,
            |e| (e.tick, e.event_id),
            "lineage.journal.events",
        )?;
        check_list_len(
            &self.branches,
            SIM_V2_LINEAGE_MAX_BRANCHES,
            "lineage.journal.branches",
        )?;
        for branch in &self.branches {
            branch.validate()?;
        }
        validate_strictly_sorted_by(&self.branches, |b| b.branch_id, "lineage.journal.branches")?;
        self.family.validate()?;
        self.completeness.validate()?;
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.focus_cell_id.lwrite(enc)?;
        write_list(
            enc,
            &self.events,
            SIM_V2_LINEAGE_MAX_EVENTS,
            "lineage.journal.events",
        )?;
        write_list(
            enc,
            &self.branches,
            SIM_V2_LINEAGE_MAX_BRANCHES,
            "lineage.journal.branches",
        )?;
        self.family.lwrite(enc)?;
        self.completeness.lwrite(enc)?;
        write_option_cursor(enc, &self.next_cursor)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            focus_cell_id: dec.read_u64()?,
            events: read_list(dec, SIM_V2_LINEAGE_MAX_EVENTS, "lineage.journal.events")?,
            branches: read_list(dec, SIM_V2_LINEAGE_MAX_BRANCHES, "lineage.journal.branches")?,
            family: LineageFamilySummaryV1::lread(dec)?,
            completeness: LineageCompletenessV1::lread(dec)?,
            next_cursor: read_option_cursor(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One promoter condition in wire form (mirrors `Condition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineagePromoterConditionV1 {
    pub source_kind: LineageConditionSourceKindV1,
    pub source_index: u8,
    pub op: LineageCompareOpV1,
    pub threshold_q16_16: i32,
}

impl LineagePromoterConditionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.source_kind == LineageConditionSourceKindV1::Channel && self.source_index >= 16 {
            return Err(ProtocolError::InvalidPayload(format!(
                "promoter channel index {} out of range 0..=15",
                self.source_index
            )));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.source_kind.lwrite(enc)?;
        self.source_index.lwrite(enc)?;
        self.op.lwrite(enc)?;
        self.threshold_q16_16.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            source_kind: LineageConditionSourceKindV1::lread(dec)?,
            source_index: dec.read_u8()?,
            op: LineageCompareOpV1::lread(dec)?,
            threshold_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Promoter in wire form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterV1 {
    pub logic: LineagePromoterLogicV1,
    pub conditions: Vec<LineagePromoterConditionV1>,
}

impl LineagePromoterV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        check_list_len(
            &self.conditions,
            SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
            "lineage.promoter.conditions",
        )?;
        for condition in &self.conditions {
            condition.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.logic.lwrite(enc)?;
        write_list(
            enc,
            &self.conditions,
            SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
            "lineage.promoter.conditions",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            logic: LineagePromoterLogicV1::lread(dec)?,
            conditions: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
                "lineage.promoter.conditions",
            )?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One promoter/gene to evaluate against a chosen energy input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterTargetV1 {
    pub cell_id: Option<u64>,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
}

impl LineagePromoterTargetV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        self.genome.lwrite(enc)?;
        self.gene_index.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: Option::<u64>::lread(dec)?,
            genome: GenomeRefV1::lread(dec)?,
            gene_index: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::EvaluatePromoters`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluateLineagePromotersQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub targets: Vec<LineagePromoterTargetV1>,
    pub energy_q16_16: i32,
}

impl EvaluateLineagePromotersQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.targets.is_empty() || self.targets.len() > SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS {
            return Err(ProtocolError::InvalidPayload(format!(
                "promoter evaluation requires 1..={} targets, got {}",
                SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS,
                self.targets.len()
            )));
        }
        for target in &self.targets {
            target.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_list(
            enc,
            &self.targets,
            SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS,
            "lineage.promoter.targets",
        )?;
        self.energy_q16_16.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            targets: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS,
                "lineage.promoter.targets",
            )?,
            energy_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Evaluated condition row with its input origin and value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterConditionEvaluationV1 {
    pub condition: LineagePromoterConditionV1,
    pub outcome: LineageTruthV1,
    pub value_q16_16: Option<i32>,
    pub origin: LineageInputOriginV1,
    pub unavailable_reason: Option<LineageUnavailableReasonV1>,
}

impl LineagePromoterConditionEvaluationV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.condition.validate()?;
        if self.outcome == LineageTruthV1::Unknown && self.unavailable_reason.is_none() {
            return Err(ProtocolError::InvalidPayload(
                "unknown promoter condition requires an unavailable reason".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.condition.lwrite(enc)?;
        self.outcome.lwrite(enc)?;
        self.value_q16_16.lwrite(enc)?;
        self.origin.lwrite(enc)?;
        self.unavailable_reason.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            condition: LineagePromoterConditionV1::lread(dec)?,
            outcome: LineageTruthV1::lread(dec)?,
            value_q16_16: Option::<i32>::lread(dec)?,
            origin: LineageInputOriginV1::lread(dec)?,
            unavailable_reason: Option::<LineageUnavailableReasonV1>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One input value used (or requested) by a promoter evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterInputV1 {
    pub source_kind: LineageConditionSourceKindV1,
    pub source_index: u8,
    pub value_q16_16: Option<i32>,
    pub origin: LineageInputOriginV1,
    pub unavailable_reason: Option<LineageUnavailableReasonV1>,
}

impl LineagePromoterInputV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.source_kind == LineageConditionSourceKindV1::Channel && self.source_index >= 16 {
            return Err(ProtocolError::InvalidPayload(
                "promoter input channel out of range".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.source_kind.lwrite(enc)?;
        self.source_index.lwrite(enc)?;
        self.value_q16_16.lwrite(enc)?;
        self.origin.lwrite(enc)?;
        self.unavailable_reason.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            source_kind: LineageConditionSourceKindV1::lread(dec)?,
            source_index: dec.read_u8()?,
            value_q16_16: Option::<i32>::lread(dec)?,
            origin: LineageInputOriginV1::lread(dec)?,
            unavailable_reason: Option::<LineageUnavailableReasonV1>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Evaluation of one target promoter. This is promoter-condition truth only;
/// no VM instruction or division is executed or implied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterTargetResultV1 {
    pub genome: GenomeRefV1,
    pub cell_id: Option<u64>,
    pub gene_index: u16,
    pub gene_name: Option<String>,
    pub promoter: Option<LineagePromoterV1>,
    pub logic: Option<LineagePromoterLogicV1>,
    pub outcome: LineagePromoterOutcomeV1,
    pub unavailable_reason: Option<LineageUnavailableReasonV1>,
    pub conditions: Vec<LineagePromoterConditionEvaluationV1>,
    pub inputs: Vec<LineagePromoterInputV1>,
}

impl LineagePromoterTargetResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(
            &self.gene_name,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.promoter.gene_name",
        )?;
        if let Some(promoter) = &self.promoter {
            promoter.validate()?;
        }
        if self.outcome == LineagePromoterOutcomeV1::Unavailable
            && self.unavailable_reason.is_none()
        {
            return Err(ProtocolError::InvalidPayload(
                "unavailable promoter result requires a reason".to_owned(),
            ));
        }
        check_list_len(
            &self.conditions,
            SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
            "lineage.promoter.condition_results",
        )?;
        for condition in &self.conditions {
            condition.validate()?;
        }
        check_list_len(&self.inputs, 64, "lineage.promoter.inputs")?;
        for input in &self.inputs {
            input.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.lwrite(enc)?;
        self.cell_id.lwrite(enc)?;
        self.gene_index.lwrite(enc)?;
        write_opt_text(
            enc,
            &self.gene_name,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.promoter.gene_name",
        )?;
        self.promoter.lwrite(enc)?;
        self.logic.lwrite(enc)?;
        self.outcome.lwrite(enc)?;
        self.unavailable_reason.lwrite(enc)?;
        write_list(
            enc,
            &self.conditions,
            SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
            "lineage.promoter.condition_results",
        )?;
        write_list(enc, &self.inputs, 64, "lineage.promoter.inputs")
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            genome: GenomeRefV1::lread(dec)?,
            cell_id: Option::<u64>::lread(dec)?,
            gene_index: dec.read_u16()?,
            gene_name: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.promoter.gene_name",
            )?,
            promoter: Option::<LineagePromoterV1>::lread(dec)?,
            logic: Option::<LineagePromoterLogicV1>::lread(dec)?,
            outcome: LineagePromoterOutcomeV1::lread(dec)?,
            unavailable_reason: Option::<LineageUnavailableReasonV1>::lread(dec)?,
            conditions: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_PROMOTER_CONDITIONS,
                "lineage.promoter.condition_results",
            )?,
            inputs: read_list(dec, 64, "lineage.promoter.inputs")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of [`SimV2QueryId::EvaluatePromoters`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineagePromoterEvaluationViewV1 {
    pub snapshot: SnapshotRefV1,
    pub energy_q16_16: i32,
    pub targets: Vec<LineagePromoterTargetResultV1>,
}

impl LineagePromoterEvaluationViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.targets.is_empty() || self.targets.len() > SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS {
            return Err(ProtocolError::InvalidPayload(
                "promoter evaluation result target count out of range".to_owned(),
            ));
        }
        for target in &self.targets {
            target.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.energy_q16_16.lwrite(enc)?;
        write_list(
            enc,
            &self.targets,
            SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS,
            "lineage.promoter.result_targets",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            energy_q16_16: dec.read_i32()?,
            targets: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_PROMOTER_TARGETS,
                "lineage.promoter.result_targets",
            )?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// VGEN v2 mutator locus (explicit locus only; absent means legacy v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageMutatorLocusV1 {
    pub fidelity_q16: u32,
    pub weights: Vec<u16>,
    pub crossover_weight: u16,
}

impl LineageMutatorLocusV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.weights.len() != 9 {
            return Err(ProtocolError::InvalidPayload(format!(
                "mutator locus requires 9 mutation weights, got {}",
                self.weights.len()
            )));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.fidelity_q16.lwrite(enc)?;
        write_list(enc, &self.weights, 9, "lineage.mutator.weights")?;
        self.crossover_weight.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            fidelity_q16: dec.read_u32()?,
            weights: read_list(dec, 9, "lineage.mutator.weights")?,
            crossover_weight: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Structural descriptor of one exact genome version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGenomeDescriptorV1 {
    pub genome: GenomeRefV1,
    pub format_version: u16,
    pub gene_count: u32,
    pub instruction_count: u32,
    pub constant_count: u32,
    pub noncoding_bytes: u32,
    pub founder_sized: bool,
    pub mutator: Option<LineageMutatorLocusV1>,
}

impl LineageGenomeDescriptorV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Some(mutator) = &self.mutator {
            mutator.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.lwrite(enc)?;
        self.format_version.lwrite(enc)?;
        self.gene_count.lwrite(enc)?;
        self.instruction_count.lwrite(enc)?;
        self.constant_count.lwrite(enc)?;
        self.noncoding_bytes.lwrite(enc)?;
        self.founder_sized.lwrite(enc)?;
        self.mutator.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            genome: GenomeRefV1::lread(dec)?,
            format_version: dec.read_u16()?,
            gene_count: dec.read_u32()?,
            instruction_count: dec.read_u32()?,
            constant_count: dec.read_u32()?,
            noncoding_bytes: dec.read_u32()?,
            founder_sized: dec.read_bool()?,
            mutator: Option::<LineageMutatorLocusV1>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Aggregate structural comparison summary (never a fitness ranking).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineageGenomeChangeSummaryV1 {
    pub identical: bool,
    pub gene_diffs: u32,
    pub instruction_diffs: u32,
    pub metadata_changes: u32,
    pub constant_diffs: u32,
    pub noncoding_changed: bool,
    pub genes_added: u32,
    pub genes_removed: u32,
    pub genes_modified: u32,
    pub instructions_replaced: u32,
    pub instructions_inserted: u32,
    pub instructions_removed: u32,
    pub name_changes: u32,
    pub promoter_changes: u32,
    pub priority_changes: u32,
    pub expression_cost_changes: u32,
    pub constant_pool_changes: u32,
    pub noncoding_differing_bytes: u32,
    pub noncoding_bytes_added: u32,
    pub noncoding_bytes_removed: u32,
    pub mutator_changed: bool,
}

impl LineageGenomeChangeSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.identical
            && (self.gene_diffs != 0
                || self.instruction_diffs != 0
                || self.constant_diffs != 0
                || self.noncoding_changed
                || self.mutator_changed)
        {
            return Err(ProtocolError::InvalidPayload(
                "identical genome summary cannot carry differences".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.identical.lwrite(enc)?;
        self.gene_diffs.lwrite(enc)?;
        self.instruction_diffs.lwrite(enc)?;
        self.metadata_changes.lwrite(enc)?;
        self.constant_diffs.lwrite(enc)?;
        self.noncoding_changed.lwrite(enc)?;
        self.genes_added.lwrite(enc)?;
        self.genes_removed.lwrite(enc)?;
        self.genes_modified.lwrite(enc)?;
        self.instructions_replaced.lwrite(enc)?;
        self.instructions_inserted.lwrite(enc)?;
        self.instructions_removed.lwrite(enc)?;
        self.name_changes.lwrite(enc)?;
        self.promoter_changes.lwrite(enc)?;
        self.priority_changes.lwrite(enc)?;
        self.expression_cost_changes.lwrite(enc)?;
        self.constant_pool_changes.lwrite(enc)?;
        self.noncoding_differing_bytes.lwrite(enc)?;
        self.noncoding_bytes_added.lwrite(enc)?;
        self.noncoding_bytes_removed.lwrite(enc)?;
        self.mutator_changed.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            identical: dec.read_bool()?,
            gene_diffs: dec.read_u32()?,
            instruction_diffs: dec.read_u32()?,
            metadata_changes: dec.read_u32()?,
            constant_diffs: dec.read_u32()?,
            noncoding_changed: dec.read_bool()?,
            genes_added: dec.read_u32()?,
            genes_removed: dec.read_u32()?,
            genes_modified: dec.read_u32()?,
            instructions_replaced: dec.read_u32()?,
            instructions_inserted: dec.read_u32()?,
            instructions_removed: dec.read_u32()?,
            name_changes: dec.read_u32()?,
            promoter_changes: dec.read_u32()?,
            priority_changes: dec.read_u32()?,
            expression_cost_changes: dec.read_u32()?,
            constant_pool_changes: dec.read_u32()?,
            noncoding_differing_bytes: dec.read_u32()?,
            noncoding_bytes_added: dec.read_u32()?,
            noncoding_bytes_removed: dec.read_u32()?,
            mutator_changed: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One row of the gene comparison table (including identical slots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGeneComparisonV1 {
    pub index: u16,
    pub kind: LineageGeneDiffKindV1,
    pub name_left: Option<String>,
    pub name_right: Option<String>,
    pub name_changed: bool,
    pub promoter_changed: bool,
    pub promoter_left: Option<LineagePromoterV1>,
    pub promoter_right: Option<LineagePromoterV1>,
    pub priority_changed: bool,
    pub priority_left: Option<i16>,
    pub priority_right: Option<i16>,
    pub expression_cost_changed: bool,
    pub expression_cost_left: Option<i32>,
    pub expression_cost_right: Option<i32>,
    pub instruction_count_left: Option<u32>,
    pub instruction_count_right: Option<u32>,
    pub instruction_diff_count: u32,
}

impl LineageGeneComparisonV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(
            &self.name_left,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.name_left",
        )?;
        validate_optional_text(
            &self.name_right,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.name_right",
        )?;
        if let Some(promoter) = &self.promoter_left {
            promoter.validate()?;
        }
        if let Some(promoter) = &self.promoter_right {
            promoter.validate()?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.index.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        write_opt_text(
            enc,
            &self.name_left,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.name_left",
        )?;
        write_opt_text(
            enc,
            &self.name_right,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.name_right",
        )?;
        self.name_changed.lwrite(enc)?;
        self.promoter_changed.lwrite(enc)?;
        self.promoter_left.lwrite(enc)?;
        self.promoter_right.lwrite(enc)?;
        self.priority_changed.lwrite(enc)?;
        self.priority_left.lwrite(enc)?;
        self.priority_right.lwrite(enc)?;
        self.expression_cost_changed.lwrite(enc)?;
        self.expression_cost_left.lwrite(enc)?;
        self.expression_cost_right.lwrite(enc)?;
        self.instruction_count_left.lwrite(enc)?;
        self.instruction_count_right.lwrite(enc)?;
        self.instruction_diff_count.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            index: dec.read_u16()?,
            kind: LineageGeneDiffKindV1::lread(dec)?,
            name_left: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.compare.name_left",
            )?,
            name_right: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.compare.name_right",
            )?,
            name_changed: dec.read_bool()?,
            promoter_changed: dec.read_bool()?,
            promoter_left: Option::<LineagePromoterV1>::lread(dec)?,
            promoter_right: Option::<LineagePromoterV1>::lread(dec)?,
            priority_changed: dec.read_bool()?,
            priority_left: Option::<i16>::lread(dec)?,
            priority_right: Option::<i16>::lread(dec)?,
            expression_cost_changed: dec.read_bool()?,
            expression_cost_left: Option::<i32>::lread(dec)?,
            expression_cost_right: Option::<i32>::lread(dec)?,
            instruction_count_left: Option::<u32>::lread(dec)?,
            instruction_count_right: Option::<u32>::lread(dec)?,
            instruction_diff_count: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

fn write_context_lines(enc: &mut Encoder, lines: &[String]) -> Result<(), ProtocolError> {
    check_list_len(lines, 4, "lineage.compare.context")?;
    enc.write_count_u32(lines.len(), 4, "lineage.compare.context")?;
    for line in lines {
        enc.write_str_u32(
            line,
            SIM_V2_LINEAGE_MAX_TEXT_BYTES,
            "lineage.compare.context",
        )?;
    }
    Ok(())
}

fn read_context_lines(dec: &mut Decoder<'_>) -> Result<Vec<String>, ProtocolError> {
    let count = dec.read_count_u32(4, "lineage.compare.context")?;
    let mut lines = Vec::with_capacity(count);
    for _ in 0..count {
        lines.push(dec.read_string_u32(SIM_V2_LINEAGE_MAX_TEXT_BYTES, "lineage.compare.context")?);
    }
    Ok(lines)
}

/// One positional instruction-word difference with readable context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageInstructionDiffV1 {
    pub gene_index: u16,
    pub gene_name_left: Option<String>,
    pub gene_name_right: Option<String>,
    pub pc: u32,
    pub kind: LineageWordDiffKindV1,
    pub left_word: Option<u32>,
    pub right_word: Option<u32>,
    pub left_text: Option<String>,
    pub right_text: Option<String>,
    pub left_line: Option<u32>,
    pub right_line: Option<u32>,
    pub left_context: Vec<String>,
    pub right_context: Vec<String>,
}

impl LineageInstructionDiffV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(
            &self.gene_name_left,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.gene_name_left",
        )?;
        validate_optional_text(
            &self.gene_name_right,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.gene_name_right",
        )?;
        validate_optional_text(
            &self.left_text,
            SIM_V2_LINEAGE_MAX_TEXT_BYTES,
            "lineage.compare.left_text",
        )?;
        validate_optional_text(
            &self.right_text,
            SIM_V2_LINEAGE_MAX_TEXT_BYTES,
            "lineage.compare.right_text",
        )?;
        check_list_len(&self.left_context, 4, "lineage.compare.left_context")?;
        check_list_len(&self.right_context, 4, "lineage.compare.right_context")?;
        for line in self.left_context.iter().chain(&self.right_context) {
            validate_bounded_text(
                line,
                SIM_V2_LINEAGE_MAX_TEXT_BYTES,
                "lineage.compare.context",
            )?;
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.gene_index.lwrite(enc)?;
        write_opt_text(
            enc,
            &self.gene_name_left,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.gene_name_left",
        )?;
        write_opt_text(
            enc,
            &self.gene_name_right,
            SIM_V2_LINEAGE_MAX_NAME_BYTES,
            "lineage.compare.gene_name_right",
        )?;
        self.pc.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        self.left_word.lwrite(enc)?;
        self.right_word.lwrite(enc)?;
        write_opt_text(
            enc,
            &self.left_text,
            SIM_V2_LINEAGE_MAX_TEXT_BYTES,
            "lineage.compare.left_text",
        )?;
        write_opt_text(
            enc,
            &self.right_text,
            SIM_V2_LINEAGE_MAX_TEXT_BYTES,
            "lineage.compare.right_text",
        )?;
        self.left_line.lwrite(enc)?;
        self.right_line.lwrite(enc)?;
        write_context_lines(enc, &self.left_context)?;
        write_context_lines(enc, &self.right_context)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            gene_index: dec.read_u16()?,
            gene_name_left: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.compare.gene_name_left",
            )?,
            gene_name_right: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_NAME_BYTES,
                "lineage.compare.gene_name_right",
            )?,
            pc: dec.read_u32()?,
            kind: LineageWordDiffKindV1::lread(dec)?,
            left_word: Option::<u32>::lread(dec)?,
            right_word: Option::<u32>::lread(dec)?,
            left_text: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_TEXT_BYTES,
                "lineage.compare.left_text",
            )?,
            right_text: read_opt_text(
                dec,
                SIM_V2_LINEAGE_MAX_TEXT_BYTES,
                "lineage.compare.right_text",
            )?,
            left_line: Option::<u32>::lread(dec)?,
            right_line: Option::<u32>::lread(dec)?,
            left_context: read_context_lines(dec)?,
            right_context: read_context_lines(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Constant-pool difference row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageConstantDiffV1 {
    pub index: u32,
    pub kind: LineageConstantDiffKindV1,
    pub left: Option<i32>,
    pub right: Option<i32>,
}

impl LineageConstantDiffV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.index.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        self.left.lwrite(enc)?;
        self.right.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            index: dec.read_u32()?,
            kind: LineageConstantDiffKindV1::lread(dec)?,
            left: Option::<i32>::lread(dec)?,
            right: Option::<i32>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Non-coding region delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageNoncodingDiffV1 {
    pub changed: bool,
    pub left_len: u32,
    pub right_len: u32,
    pub differing_bytes: u32,
    pub bytes_added: u32,
    pub bytes_removed: u32,
}

impl LineageNoncodingDiffV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.changed.lwrite(enc)?;
        self.left_len.lwrite(enc)?;
        self.right_len.lwrite(enc)?;
        self.differing_bytes.lwrite(enc)?;
        self.bytes_added.lwrite(enc)?;
        self.bytes_removed.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            changed: dec.read_bool()?,
            left_len: dec.read_u32()?,
            right_len: dec.read_u32()?,
            differing_bytes: dec.read_u32()?,
            bytes_added: dec.read_u32()?,
            bytes_removed: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Optional confirmed-event context supplied by the caller for a pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCompareContextV1 {
    pub cell_id: u64,
    pub parent_cell_id: Option<u64>,
}

impl LineageCompareContextV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_cell_id == Some(self.cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "lineage compare context parent cannot equal cell".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        self.parent_cell_id.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            parent_cell_id: Option::<u64>::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::CompareGenomes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareLineageGenomesQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub left: GenomeRefV1,
    pub right: GenomeRefV1,
    pub context: Option<LineageCompareContextV1>,
    pub page: PageRequestV1,
}

impl CompareLineageGenomesQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if let Some(context) = &self.context {
            context.validate()?;
        }
        self.page.validate()?;
        if self.page.limit as usize > SIM_V2_LINEAGE_MAX_COMPARE_ROWS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.compare.page",
                actual: self.page.limit as u64,
                limit: SIM_V2_LINEAGE_MAX_COMPARE_ROWS as u64,
            });
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.left.lwrite(enc)?;
        self.right.lwrite(enc)?;
        self.context.lwrite(enc)?;
        write_page_request(enc, &self.page)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            left: GenomeRefV1::lread(dec)?,
            right: GenomeRefV1::lread(dec)?,
            context: Option::<LineageCompareContextV1>::lread(dec)?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Confirmed provenance attached to a comparison when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCompareProvenanceV1 {
    pub event_id: Option<u64>,
    pub event_kind: Option<LineageEventKindV1>,
    pub event_tick: Option<u64>,
    pub confirmed: bool,
}

impl LineageCompareProvenanceV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.confirmed && (self.event_id.is_none() || self.event_kind.is_none()) {
            return Err(ProtocolError::InvalidPayload(
                "confirmed comparison provenance requires event id and kind".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.event_id.lwrite(enc)?;
        self.event_kind.lwrite(enc)?;
        self.event_tick.lwrite(enc)?;
        self.confirmed.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            event_id: Option::<u64>::lread(dec)?,
            event_kind: Option::<LineageEventKindV1>::lread(dec)?,
            event_tick: Option::<u64>::lread(dec)?,
            confirmed: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Full structured comparison between two exact genome versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGenomeComparisonViewV1 {
    pub snapshot: SnapshotRefV1,
    pub left: GenomeRefV1,
    pub right: GenomeRefV1,
    pub available: bool,
    pub unavailable_side: Option<LineageGenomeSideV1>,
    pub unavailable_reason: Option<LineageUnavailableReasonV1>,
    pub left_description: Option<LineageGenomeDescriptorV1>,
    pub right_description: Option<LineageGenomeDescriptorV1>,
    pub alignment: LineageAlignmentBasisV1,
    pub provenance: LineageCompareProvenanceV1,
    pub summary: LineageGenomeChangeSummaryV1,
    pub genes: Vec<LineageGeneComparisonV1>,
    pub instructions: Vec<LineageInstructionDiffV1>,
    pub constants: Vec<LineageConstantDiffV1>,
    pub noncoding: LineageNoncodingDiffV1,
    pub total_instruction_diffs: u32,
    pub next_cursor: Option<Vec<u8>>,
    pub gaps: Vec<LineageUnavailableReasonV1>,
}

impl LineageGenomeComparisonViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if !self.available && self.unavailable_reason.is_none() {
            return Err(ProtocolError::InvalidPayload(
                "unavailable genome comparison requires a reason".to_owned(),
            ));
        }
        if let Some(desc) = &self.left_description {
            desc.validate()?;
        }
        if let Some(desc) = &self.right_description {
            desc.validate()?;
        }
        self.provenance.validate()?;
        self.summary.validate()?;
        check_list_len(&self.genes, SIM_V2_QUERY_MAX_GENES, "lineage.compare.genes")?;
        for gene in &self.genes {
            gene.validate()?;
        }
        validate_strictly_sorted_by(&self.genes, |g| g.index, "lineage.compare.genes")?;
        check_list_len(
            &self.instructions,
            SIM_V2_LINEAGE_MAX_COMPARE_ROWS,
            "lineage.compare.instructions",
        )?;
        for row in &self.instructions {
            row.validate()?;
        }
        validate_strictly_sorted_by(
            &self.instructions,
            |r| (r.gene_index, r.pc),
            "lineage.compare.instructions",
        )?;
        check_list_len(
            &self.constants,
            SIM_V2_QUERY_MAX_GENES,
            "lineage.compare.constants",
        )?;
        for row in &self.constants {
            row.validate()?;
        }
        validate_strictly_sorted_by(&self.constants, |r| r.index, "lineage.compare.constants")?;
        self.noncoding.validate()?;
        check_list_len(&self.gaps, SIM_V2_LINEAGE_MAX_GAPS, "lineage.compare.gaps")?;
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.left.lwrite(enc)?;
        self.right.lwrite(enc)?;
        self.available.lwrite(enc)?;
        self.unavailable_side.lwrite(enc)?;
        self.unavailable_reason.lwrite(enc)?;
        self.left_description.lwrite(enc)?;
        self.right_description.lwrite(enc)?;
        self.alignment.lwrite(enc)?;
        self.provenance.lwrite(enc)?;
        self.summary.lwrite(enc)?;
        write_list(
            enc,
            &self.genes,
            SIM_V2_QUERY_MAX_GENES,
            "lineage.compare.genes",
        )?;
        write_list(
            enc,
            &self.instructions,
            SIM_V2_LINEAGE_MAX_COMPARE_ROWS,
            "lineage.compare.instructions",
        )?;
        write_list(
            enc,
            &self.constants,
            SIM_V2_QUERY_MAX_GENES,
            "lineage.compare.constants",
        )?;
        self.noncoding.lwrite(enc)?;
        self.total_instruction_diffs.lwrite(enc)?;
        write_option_cursor(enc, &self.next_cursor)?;
        write_list(
            enc,
            &self.gaps,
            SIM_V2_LINEAGE_MAX_GAPS,
            "lineage.compare.gaps",
        )
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            left: GenomeRefV1::lread(dec)?,
            right: GenomeRefV1::lread(dec)?,
            available: dec.read_bool()?,
            unavailable_side: Option::<LineageGenomeSideV1>::lread(dec)?,
            unavailable_reason: Option::<LineageUnavailableReasonV1>::lread(dec)?,
            left_description: Option::<LineageGenomeDescriptorV1>::lread(dec)?,
            right_description: Option::<LineageGenomeDescriptorV1>::lread(dec)?,
            alignment: LineageAlignmentBasisV1::lread(dec)?,
            provenance: LineageCompareProvenanceV1::lread(dec)?,
            summary: LineageGenomeChangeSummaryV1::lread(dec)?,
            genes: read_list(dec, SIM_V2_QUERY_MAX_GENES, "lineage.compare.genes")?,
            instructions: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_COMPARE_ROWS,
                "lineage.compare.instructions",
            )?,
            constants: read_list(dec, SIM_V2_QUERY_MAX_GENES, "lineage.compare.constants")?,
            noncoding: LineageNoncodingDiffV1::lread(dec)?,
            total_instruction_diffs: dec.read_u32()?,
            next_cursor: read_option_cursor(dec)?,
            gaps: read_list(dec, SIM_V2_LINEAGE_MAX_GAPS, "lineage.compare.gaps")?,
        };
        value.validate()?;
        Ok(value)
    }
}

lwire_dto!(
    LineagePromoterConditionV1,
    LineagePromoterV1,
    LineagePromoterTargetV1,
    LineagePromoterConditionEvaluationV1,
    LineagePromoterInputV1,
    LineagePromoterTargetResultV1,
    LineageMutatorLocusV1,
    LineageGenomeDescriptorV1,
    LineageGenomeChangeSummaryV1,
    LineageGeneComparisonV1,
    LineageInstructionDiffV1,
    LineageConstantDiffV1,
    LineageNoncodingDiffV1,
    LineageCompareContextV1,
    LineageCompareProvenanceV1,
);

/// Maximum candidate common ancestors returned for a pair.
pub const SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS: usize = 16;

lineage_enum! {
    /// Confirmed relationship between two cells at one snapshot.
    pub enum LineageRelationshipKindV1 {
        SameCell = 1,
        DirectAncestor = 2,
        Siblings = 3,
        Related = 4,
        Unrelated = 5,
        Unknown = 6,
    }
}

/// One candidate nearest confirmed common ancestor for a pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageCommonAncestorV1 {
    pub cell_id: u64,
    pub generation_gap_left: u32,
    pub generation_gap_right: u32,
    pub confirmed: bool,
}

impl LineageCommonAncestorV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.cell_id.lwrite(enc)?;
        self.generation_gap_left.lwrite(enc)?;
        self.generation_gap_right.lwrite(enc)?;
        self.confirmed.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            generation_gap_left: dec.read_u32()?,
            generation_gap_right: dec.read_u32()?,
            confirmed: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetLineageRelationship`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageRelationshipQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub left_cell_id: u64,
    pub right_cell_id: u64,
}

impl GetLineageRelationshipQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.left_cell_id.lwrite(enc)?;
        self.right_cell_id.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            left_cell_id: dec.read_u64()?,
            right_cell_id: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Nearest confirmed common ancestor(s) for a cell pair. Ambiguity keeps all
/// admissible candidates; incomplete archive yields `Unknown`, never
/// `Unrelated` or an invented root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRelationshipViewV1 {
    pub snapshot: SnapshotRefV1,
    pub left_cell_id: u64,
    pub right_cell_id: u64,
    pub kind: LineageRelationshipKindV1,
    pub common_ancestors: Vec<LineageCommonAncestorV1>,
    pub complete: bool,
    pub completeness: LineageCompletenessV1,
}

impl LineageRelationshipViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        check_list_len(
            &self.common_ancestors,
            SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS,
            "lineage.relationship.common_ancestors",
        )?;
        for ancestor in &self.common_ancestors {
            ancestor.validate()?;
        }
        validate_strictly_sorted_by(
            &self.common_ancestors,
            |a| a.cell_id,
            "lineage.relationship.common_ancestors",
        )?;
        self.completeness.validate()?;
        if self.kind == LineageRelationshipKindV1::Unrelated
            && (!self.complete || !self.common_ancestors.is_empty())
        {
            return Err(ProtocolError::InvalidPayload(
                "unrelated cells require a complete search and no candidates".to_owned(),
            ));
        }
        if matches!(
            self.kind,
            LineageRelationshipKindV1::SameCell
                | LineageRelationshipKindV1::DirectAncestor
                | LineageRelationshipKindV1::Siblings
                | LineageRelationshipKindV1::Related
        ) && self.common_ancestors.is_empty()
        {
            return Err(ProtocolError::InvalidPayload(
                "related cells require at least one common ancestor candidate".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.left_cell_id.lwrite(enc)?;
        self.right_cell_id.lwrite(enc)?;
        self.kind.lwrite(enc)?;
        write_list(
            enc,
            &self.common_ancestors,
            SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS,
            "lineage.relationship.common_ancestors",
        )?;
        self.complete.lwrite(enc)?;
        self.completeness.lwrite(enc)
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            left_cell_id: dec.read_u64()?,
            right_cell_id: dec.read_u64()?,
            kind: LineageRelationshipKindV1::lread(dec)?,
            common_ancestors: read_list(
                dec,
                SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS,
                "lineage.relationship.common_ancestors",
            )?,
            complete: dec.read_bool()?,
            completeness: LineageCompletenessV1::lread(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

lwire_dto!(LineageCommonAncestorV1);

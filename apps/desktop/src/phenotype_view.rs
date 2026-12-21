//! Desktop phenotype state and projections (VIT-84).
//!
//! Converts the protocol `VisualPhenotypeV1` / `PhenotypeTableV1` DTOs from
//! VIT-83 and the local `PHN1` cassette decode into UI models. This module is
//! pure data (no GPUI painting) so it can be unit-tested deterministically.

use std::collections::{BTreeMap, HashMap};

use vitagene_genome::{
    PHENOTYPE_PALETTE_VERSION as GENOME_PHENOTYPE_PALETTE_VERSION, PHN1_CASSETTE_LEN, PhenotypeV1,
};
use vitagene_protocol::BranchId;
use vitagene_protocol::sim::SimFrameV1;
use vitagene_protocol::sim_v2_queries::{PhenotypeResultV1, PhenotypeTableV1, VisualPhenotypeV1};
use vitagene_render::{PhenotypeLoci, PhenotypeVisual, WorldSnapshot};

/// Minimum tick distance between background phenotype-table refreshes while
/// the world is running.
pub(crate) const PHENOTYPE_TABLE_REFRESH_TICKS: u64 = 30;

/// Map one protocol `VisualPhenotypeV1` DTO into render-ready phenotype data.
pub(crate) fn phenotype_visual_from_dto(dto: &VisualPhenotypeV1) -> PhenotypeVisual {
    PhenotypeVisual::from_parts(
        dto.palette_version,
        dto.rgb8,
        dto.wall_thickness_q16,
        dto.wall_waviness_q16,
        dto.shape_class,
        dto.shape_param_q16,
        Some(dto.phenotype_digest),
    )
}

/// Convert decoded `PhenotypeV1` loci into the render crate representation.
pub(crate) fn phenotype_loci_from_genome_loci(phenotype: &PhenotypeV1) -> PhenotypeLoci {
    let clamped = phenotype.clamped();
    PhenotypeLoci {
        pigment_warm: clamped.pigment_warm,
        pigment_cool: clamped.pigment_cool,
        pigment_dark: clamped.pigment_dark,
        pigment_sat: clamped.pigment_sat,
        wall_thickness: clamped.wall_thickness,
        wall_waviness: clamped.wall_waviness,
        shape_class: clamped.shape_class,
        shape_param: clamped.shape_param,
    }
}

/// Runtime phenotype query/state cache (UI-local, never persisted).
#[derive(Debug, Default)]
pub(crate) struct PhenotypeUiState {
    /// Latest compact per-cell phenotype table.
    pub table: Option<PhenotypeTableIndex>,
    /// In-flight `GetPhenotypeTable` request id.
    pub table_request: Option<u128>,
    /// Last requested snapshot `(world_epoch, branch_id, tick, revision)`.
    pub table_last_key: Option<(u64, BranchId, u64, u64)>,
    /// Last non-transient table error, shown honestly in the legend/HUD.
    pub table_error: Option<String>,
    /// In-flight `GetPhenotype` request id for the selected cell.
    pub selected_request: Option<u128>,
    /// Cell id the selected request belongs to.
    pub selected_cell: Option<u64>,
    /// Latest `GetPhenotype` DTO for the selected cell.
    pub selected: Option<PhenotypeResultV1>,
    /// Last selected-phenotype error.
    pub selected_error: Option<String>,
}

impl PhenotypeUiState {
    pub(crate) fn reset_selected(&mut self) {
        self.selected_request = None;
        self.selected_cell = None;
        self.selected = None;
        self.selected_error = None;
    }

    pub(crate) fn reset_table(&mut self) {
        self.table = None;
        self.table_request = None;
        self.table_last_key = None;
        self.table_error = None;
    }

    pub(crate) fn has_pending_work(&self) -> bool {
        self.table_request.is_some() || self.selected_request.is_some()
    }
}

/// Compact per-cell phenotype lookup derived from `PhenotypeTableV1`.
#[derive(Debug, Clone, Default)]
pub(crate) struct PhenotypeTableIndex {
    pub palette_version: u16,
    pub world_epoch: Option<u64>,
    pub branch_id: Option<BranchId>,
    pub tick: u64,
    pub revision: u64,
    /// Once attached, only rows present in the displayed frame belong here.
    pub cells: HashMap<u64, PhenotypeVisual>,
    /// LatestVisual can report births before the viewport reaches that tick.
    upcoming: Vec<(u64, PhenotypeVisual)>,
}

impl PhenotypeTableIndex {
    pub(crate) fn from_table(table: &PhenotypeTableV1) -> Self {
        let mut palette: Vec<PhenotypeVisual> = Vec::with_capacity(table.palette.len());
        for slot in &table.palette {
            let visual = phenotype_visual_from_dto(&slot.phenotype);
            if usize::from(slot.slot) == palette.len() {
                palette.push(visual);
            } else if let Some(entry) = palette.get_mut(usize::from(slot.slot)) {
                *entry = visual;
            }
        }
        let mut cells = HashMap::with_capacity(table.cells.len());
        for row in &table.cells {
            if let Some(visual) = palette.get(usize::from(row.phenotype_slot)) {
                cells.insert(row.cell_id, *visual);
            }
        }
        Self {
            palette_version: table.palette_version,
            world_epoch: Some(table.snapshot.world_epoch),
            branch_id: Some(table.snapshot.branch_id),
            tick: table.snapshot.tick,
            revision: table.snapshot.revision,
            cells,
            upcoming: Vec::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn visual_for(&self, cell_id: u64) -> Option<PhenotypeVisual> {
        self.cells.get(&cell_id).copied()
    }

    /// Number of live cells per `phenotype_digest`, sorted by count desc then
    /// digest for stable legend ordering.
    pub(crate) fn digest_counts(&self) -> Vec<([u8; 32], usize)> {
        let mut counts: BTreeMap<[u8; 32], usize> = BTreeMap::new();
        for visual in self.cells.values() {
            if let Some(digest) = visual.phenotype_digest {
                *counts.entry(digest).or_default() += 1;
            }
        }
        let mut rows: Vec<([u8; 32], usize)> = counts.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rows
    }

    pub(crate) fn matches_context(&self, frame: &SimFrameV1) -> bool {
        // A normal tick advances the revision once. Either snapshot may
        // lead, but no intervening edit is allowed, even at the same tick.
        self.world_epoch == Some(frame.world_epoch)
            && self.branch_id == Some(frame.branch_id)
            && i128::from(self.revision) - i128::from(self.tick)
                == i128::from(frame.revision) - i128::from(frame.tick)
    }

    pub(crate) fn matches_snapshot(&self, frame: &SimFrameV1) -> bool {
        self.matches_context(frame) && self.tick == frame.tick && self.revision == frame.revision
    }

    /// The render snapshot preserves the validated, strictly increasing
    /// SimFrame cell ids. Keep both the count and per-digest legend exact.
    pub(crate) fn apply_to_snapshot(&mut self, snapshot: &mut WorldSnapshot) {
        let ahead = self.tick > snapshot.tick;
        self.upcoming.retain(|&(id, visual)| {
            if snapshot.cells.binary_search_by_key(&id, |c| c.id).is_ok() {
                self.cells.insert(id, visual);
                false
            } else {
                ahead
            }
        });
        let mut mapped = 0;
        for cell in &mut snapshot.cells {
            cell.phenotype = self.cells.get(&cell.id).copied();
            mapped += usize::from(cell.phenotype.is_some());
        }
        // Most frames have no departures. Only scan the table when at least
        // one row was unused, and keep a future birth until its source tick.
        if mapped != self.cells.len() {
            self.cells.retain(|id, visual| {
                let live = snapshot.cells.binary_search_by_key(id, |c| c.id).is_ok();
                if !live && ahead {
                    self.upcoming.push((*id, *visual));
                }
                live
            });
        }
    }
}

/// Source of a phenotype inspector/Genome Lab block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhenotypeBlockSource {
    /// `GetPhenotype` DTO (VIT-83).
    Protocol,
    /// Locally decoded `PHN1` cassette from VGEN genome bytes.
    DecodedGenome,
    /// Genome has no valid `PHN1` cassette: honest neutral default.
    DefaultNoCassette,
    /// No genome/phenotype loaded yet.
    Unavailable,
}

impl PhenotypeBlockSource {
    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Protocol => "phenotype.source.protocol",
            Self::DecodedGenome => "phenotype.source.decoded",
            Self::DefaultNoCassette => "phenotype.source.default",
            Self::Unavailable => "phenotype.source.unavailable",
        }
    }
}

/// Complete phenotype block model for Inspector and Genome Lab.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PhenotypeBlockModel {
    pub source: PhenotypeBlockSource,
    pub cassette_present: bool,
    pub visual: PhenotypeVisual,
    pub loci: Option<PhenotypeLoci>,
    pub cassette_hex: Option<String>,
    pub digest: Option<[u8; 32]>,
}

impl PhenotypeBlockModel {
    pub(crate) fn unavailable() -> Self {
        Self {
            source: PhenotypeBlockSource::Unavailable,
            cassette_present: false,
            visual: PhenotypeVisual::default(),
            loci: None,
            cassette_hex: None,
            digest: None,
        }
    }

    pub(crate) fn from_dto(result: &PhenotypeResultV1, genome_bytes: Option<&[u8]>) -> Self {
        let visual = phenotype_visual_from_dto(&result.phenotype);
        let digest = Some(result.phenotype.phenotype_digest);
        let local = genome_bytes.and_then(decode_genome_bytes);
        if result.cassette_present {
            let loci = local.as_ref().map(|decoded| decoded.loci);
            let cassette_hex = local
                .as_ref()
                .and_then(|decoded| decoded.cassette_hex.clone());
            Self {
                source: PhenotypeBlockSource::Protocol,
                cassette_present: true,
                visual,
                loci,
                cassette_hex,
                digest,
            }
        } else {
            Self {
                source: PhenotypeBlockSource::DefaultNoCassette,
                cassette_present: false,
                visual,
                loci: Some(PhenotypeLoci::default()),
                cassette_hex: None,
                digest,
            }
        }
    }

    pub(crate) fn from_genome_bytes(bytes: &[u8]) -> Option<Self> {
        decode_genome_bytes(bytes).map(Self::from_decoded)
    }

    /// Build directly from an assembled/decoded genome (Genome Lab draft).
    pub(crate) fn from_genome(genome: &vitagene_genome::Genome) -> Self {
        Self::from_decoded(decode_genome(genome))
    }

    fn from_decoded(decoded: DecodedGenomePhenotype) -> Self {
        Self {
            source: if decoded.cassette_present {
                PhenotypeBlockSource::DecodedGenome
            } else {
                PhenotypeBlockSource::DefaultNoCassette
            },
            cassette_present: decoded.cassette_present,
            visual: decoded.visual,
            loci: Some(decoded.loci),
            cassette_hex: decoded.cassette_hex,
            digest: Some(decoded.digest),
        }
    }
}

/// Locally decoded genome phenotype details.
#[derive(Debug, Clone)]
pub(crate) struct DecodedGenomePhenotype {
    pub cassette_present: bool,
    pub loci: PhenotypeLoci,
    pub visual: PhenotypeVisual,
    pub cassette_hex: Option<String>,
    pub digest: [u8; 32],
}

fn decode_genome_bytes(bytes: &[u8]) -> Option<DecodedGenomePhenotype> {
    let genome = vitagene_genome::Genome::decode(bytes).ok()?;
    Some(decode_genome(&genome))
}

pub(crate) fn decode_genome(genome: &vitagene_genome::Genome) -> DecodedGenomePhenotype {
    let phenotype = genome.phenotype();
    let cassette_present = PhenotypeV1::decode_cassette(&genome.noncoding).is_some();
    let loci = phenotype_loci_from_genome_loci(&phenotype);
    let mut visual = PhenotypeVisual::from_loci(&loci);
    let digest = phenotype.phenotype_digest_with_palette(GENOME_PHENOTYPE_PALETTE_VERSION);
    visual.phenotype_digest = Some(digest);
    let cassette_hex = cassette_present
        .then(|| hex_bytes(&genome.noncoding[..PHN1_CASSETTE_LEN.min(genome.noncoding.len())]));
    DecodedGenomePhenotype {
        cassette_present,
        loci,
        visual,
        cassette_hex,
        digest,
    }
}

pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02X}");
    }
    out
}

/// Short digest hex for compact labels.
pub(crate) fn digest_preview(digest: &[u8; 32], chars: usize) -> String {
    let full = hex_bytes(digest);
    full.chars().take(chars).collect()
}

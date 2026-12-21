//! Reference-genome visual lookup for the natural phenotype legend.
//!
//! Presentation-only: maps a cell's `phenotype_digest` back to the shipped
//! reference genome that carries the same `PHN1` cassette, so the viewport
//! legend can label swatches with the existing Genome Lab library names.
//! Mutated genomes or cells without a matching reference stay unlabelled.

use std::sync::OnceLock;

use vitagene_genome::PHENOTYPE_PALETTE_VERSION;
use vitagene_render::{PhenotypeLoci, PhenotypeVisual};
use vitagene_scheduler::host::REFERENCE_GENOMES;

#[derive(Debug, Clone)]
pub(crate) struct ReferenceVisual {
    /// Reference genome name (also the `lab.library.<name>` i18n suffix).
    pub name: &'static str,
    pub visual: PhenotypeVisual,
    pub digest: [u8; 32],
}

static REFERENCE_VISUALS: OnceLock<Vec<ReferenceVisual>> = OnceLock::new();

fn build_reference_visuals() -> Vec<ReferenceVisual> {
    let mut out = Vec::with_capacity(REFERENCE_GENOMES.len());
    for &(name, source) in REFERENCE_GENOMES {
        let Ok(genome) = vitagene_genome::assemble(source) else {
            continue;
        };
        let phenotype = genome.phenotype();
        let loci = PhenotypeLoci {
            pigment_warm: phenotype.pigment_warm,
            pigment_cool: phenotype.pigment_cool,
            pigment_dark: phenotype.pigment_dark,
            pigment_sat: phenotype.pigment_sat,
            wall_thickness: phenotype.wall_thickness,
            wall_waviness: phenotype.wall_waviness,
            shape_class: phenotype.shape_class,
            shape_param: phenotype.shape_param,
        };
        let digest = phenotype.phenotype_digest_with_palette(PHENOTYPE_PALETTE_VERSION);
        let mut visual = PhenotypeVisual::from_loci(&loci);
        visual.phenotype_digest = Some(digest);
        out.push(ReferenceVisual {
            name,
            visual,
            digest,
        });
    }
    out
}

pub(crate) fn reference_visuals() -> &'static [ReferenceVisual] {
    REFERENCE_VISUALS.get_or_init(build_reference_visuals)
}

pub(crate) fn reference_visual_for_digest(digest: &[u8; 32]) -> Option<&'static ReferenceVisual> {
    reference_visuals()
        .iter()
        .find(|entry| entry.digest == *digest)
}

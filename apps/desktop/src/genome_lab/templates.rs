//! Deterministic embedded assembly templates for new Genome Lab documents.
//!
//! Templates are static strings compiled into the desktop binary; creating a
//! document from a template performs no filesystem or simulation access and is
//! fully deterministic.

/// Minimal valid genome: one idle gene that halts immediately.
pub(crate) const MINIMAL_TEMPLATE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

/// Phototroph-like template embedded from the reference G0 assembly source.
pub(crate) const PHOTOTROPH_TEMPLATE_ASM: &str =
    include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");

/// Stable identifier and labels of a built-in genome template.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GenomeTemplateId {
    Minimal,
    Phototroph,
}

impl GenomeTemplateId {
    pub(crate) const ALL: [GenomeTemplateId; 2] =
        [GenomeTemplateId::Minimal, GenomeTemplateId::Phototroph];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            GenomeTemplateId::Minimal => "minimal",
            GenomeTemplateId::Phototroph => "phototroph",
        }
    }

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            GenomeTemplateId::Minimal => "lab.template.minimal",
            GenomeTemplateId::Phototroph => "lab.template.phototroph",
        }
    }

    pub(crate) const fn suggested_file_name(self) -> &'static str {
        match self {
            GenomeTemplateId::Minimal => "minimal.asm",
            GenomeTemplateId::Phototroph => "phototroph.asm",
        }
    }

    pub(crate) const fn source(self) -> &'static str {
        match self {
            GenomeTemplateId::Minimal => MINIMAL_TEMPLATE_ASM,
            GenomeTemplateId::Phototroph => PHOTOTROPH_TEMPLATE_ASM,
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|template| template.id() == id)
    }
}

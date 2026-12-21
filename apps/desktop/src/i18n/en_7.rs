//! English catalog additions for genome-driven visual phenotype (VIT-84).
//!
//! Kept in a separate catalog section so concurrent editor/catalog work in
//! earlier sections does not conflict with these keys.

pub(super) const EN_7: &[(&str, &str)] = &[
    ("visual.mode.phenotype_natural", "PHENOTYPE NATURAL"),
    (
        "visual.mode.phenotype_natural.desc",
        "Pigment mix from the PHN1 phenotype cassette (warm/cool/dark/sat) with wall thickness and membrane shapes; GenomeHash stays diagnostic. Shape/wall are cosmetic in v1 and never change collision radius.",
    ),
    (
        "visual.label.phenotype",
        "PHENOTYPE RGB({},{},{}) · shape {} · wall {}% · waviness {}% · palette v{}",
    ),
    (
        "visual.label.phenotype_unavailable",
        "PHENOTYPE Unavailable — no PHN1/VisualPhenotype in snapshot · palette v{}",
    ),
    (
        "visual.reason.phenotype_unavailable",
        "Visual phenotype unavailable (no PHN1/GetPhenotype)",
    ),
    ("visual.shape.round", "Round"),
    ("visual.shape.wavy", "Wavy"),
    ("visual.shape.lobed", "Lobed"),
    ("visual.shape.rod", "Rod"),
    ("visual.shape.polygon", "Polygon"),
    ("phenotype.title", "PHENOTYPE · PHN1"),
    ("phenotype.palette_version", "palette v{}"),
    (
        "phenotype.no_selection",
        "Select a cell to inspect its PHN1 phenotype (GetPhenotype + GetGenome).",
    ),
    (
        "phenotype.unavailable",
        "◇ Visual phenotype unavailable (select a cell / GetPhenotype pending)",
    ),
    ("phenotype.source.protocol", "GetPhenotype DTO"),
    ("phenotype.source.decoded", "decoded PHN1 cassette"),
    (
        "phenotype.source.default",
        "default phenotype (no PHN1 cassette)",
    ),
    ("phenotype.source.unavailable", "Unavailable"),
    ("phenotype.cassette.present", "PHN1 present"),
    ("phenotype.cassette.absent", "no PHN1"),
    ("phenotype.pigments", "Pigments (warm/cool/dark/sat)"),
    ("phenotype.pigments_value", "{}% / {}% / {}% / {}%"),
    ("phenotype.thickness", "Wall thickness"),
    ("phenotype.thickness_value", "{}% · ratio {}"),
    ("phenotype.shape", "Membrane shape"),
    ("phenotype.class", "class"),
    ("phenotype.waviness", "Waviness"),
    ("phenotype.waviness_value", "{}% · norm {}"),
    ("phenotype.cassette", "Cassette hex"),
    ("phenotype.no_cassette", "— (no PHN1 cassette)"),
    ("phenotype.digest", "Phenotype digest"),
    ("phenotype.library", "Reference archetype"),
    (
        "phenotype.default_notice",
        "Default phenotype (no PHN1 cassette): neutral colour, Round shape, thin wall.",
    ),
    ("phenotype.pending", "GetPhenotype pending…"),
    (
        "phenotype.legend",
        "Wall thickness is an inner stroke hidden below 4 px; shape is cosmetic in v1 (collision stays a circle).",
    ),
    (
        "phenotype.legend_short",
        "wall inner stroke ≥4 px · shapes Round/Wavy/Lobed/Rod/Polygon · cosmetic (circle collision)",
    ),
    (
        "viewport.phenotype_legend",
        "PHENOTYPE · PHN1 · palette v{} · {} cells · {}",
    ),
    (
        "viewport.phenotype_legend_compact",
        "PHN1 · palette v{} · phenotype cells {}",
    ),
    ("viewport.archetype_legend", "ARCHETYPES · PHN1"),
    ("viewport.archetype_other", "other / mutated ×{}"),
    (
        "phenotype.summary",
        "RGB({},{},{}) · {} · wall {}% · waviness {}% · palette v{}",
    ),
    (
        "phenotype.err.table_unexpected",
        "GetPhenotypeTable: unexpected reply kind",
    ),
    (
        "phenotype.err.cell_mismatch",
        "GetPhenotype: cell id mismatch",
    ),
    (
        "phenotype.err.selected_unexpected",
        "GetPhenotype: unexpected reply kind",
    ),
];

//! Russian catalog additions for genome-driven visual phenotype (VIT-84).

pub(super) const RU_7: &[(&str, &str)] = &[
    ("visual.mode.phenotype_natural", "ПРИРОДНЫЙ ФЕНОТИП"),
    (
        "visual.mode.phenotype_natural.desc",
        "Смесь пигментов из кассеты фенотипа PHN1 (warm/cool/dark/sat) с толщиной стенки и формами мембраны; GenomeHash остаётся диагностическим. Форма и стенка в v1 косметические и не меняют радиус коллизии.",
    ),
    (
        "visual.label.phenotype",
        "ФЕНОТИП RGB({},{},{}) · форма {} · стенка {}% · волнистость {}% · палитра v{}",
    ),
    (
        "visual.label.phenotype_unavailable",
        "ФЕНОТИП недоступен — нет PHN1/VisualPhenotype в снимке · палитра v{}",
    ),
    (
        "visual.reason.phenotype_unavailable",
        "Визуальный фенотип недоступен (нет PHN1/GetPhenotype)",
    ),
    ("visual.shape.round", "Круглая"),
    ("visual.shape.wavy", "Волнистая"),
    ("visual.shape.lobed", "Лопастная"),
    ("visual.shape.rod", "Палочка"),
    ("visual.shape.polygon", "Полигон"),
    ("phenotype.title", "ФЕНОТИП · PHN1"),
    ("phenotype.palette_version", "палитра v{}"),
    (
        "phenotype.no_selection",
        "Выберите клетку, чтобы увидеть её фенотип PHN1 (GetPhenotype + GetGenome).",
    ),
    (
        "phenotype.unavailable",
        "◇ Визуальный фенотип недоступен (выберите клетку / GetPhenotype в ожидании)",
    ),
    ("phenotype.source.protocol", "DTO GetPhenotype"),
    ("phenotype.source.decoded", "декодированная кассета PHN1"),
    (
        "phenotype.source.default",
        "фенотип по умолчанию (нет кассеты PHN1)",
    ),
    ("phenotype.source.unavailable", "Недоступно"),
    ("phenotype.cassette.present", "PHN1 есть"),
    ("phenotype.cassette.absent", "PHN1 нет"),
    ("phenotype.pigments", "Пигменты (warm/cool/dark/sat)"),
    ("phenotype.pigments_value", "{}% / {}% / {}% / {}%"),
    ("phenotype.thickness", "Толщина стенки"),
    ("phenotype.thickness_value", "{}% · доля {}"),
    ("phenotype.shape", "Форма мембраны"),
    ("phenotype.class", "класс"),
    ("phenotype.waviness", "Волнистость"),
    ("phenotype.waviness_value", "{}% · норм {}"),
    ("phenotype.cassette", "HEX кассеты"),
    ("phenotype.no_cassette", "— (нет кассеты PHN1)"),
    ("phenotype.digest", "Дайджест фенотипа"),
    ("phenotype.library", "Эталонный архетип"),
    (
        "phenotype.default_notice",
        "Фенотип по умолчанию (нет кассеты PHN1): нейтральный цвет, форма Round, тонкая стенка.",
    ),
    ("phenotype.pending", "GetPhenotype в ожидании…"),
    (
        "phenotype.legend",
        "Толщина стенки — внутренняя обводка, скрытая ниже 4 px; форма в v1 косметическая (коллизия остаётся кругом).",
    ),
    (
        "phenotype.legend_short",
        "внутренняя стенка ≥4 px · формы Round/Wavy/Lobed/Rod/Polygon · косметика (коллизия круг)",
    ),
    (
        "viewport.phenotype_legend",
        "ФЕНОТИП · PHN1 · палитра v{} · клеток {} · {}",
    ),
    (
        "viewport.phenotype_legend_compact",
        "PHN1 · палитра v{} · клеток с фенотипом {}",
    ),
    ("viewport.archetype_legend", "АРХЕТИПЫ · PHN1"),
    ("viewport.archetype_other", "прочие / мутанты ×{}"),
    (
        "phenotype.summary",
        "RGB({},{},{}) · {} · стенка {}% · волнистость {}% · палитра v{}",
    ),
    (
        "phenotype.err.table_unexpected",
        "GetPhenotypeTable: неожиданный вид ответа",
    ),
    (
        "phenotype.err.cell_mismatch",
        "GetPhenotype: несовпадение идентификатора клетки",
    ),
    (
        "phenotype.err.selected_unexpected",
        "GetPhenotype: неожиданный вид ответа",
    ),
];

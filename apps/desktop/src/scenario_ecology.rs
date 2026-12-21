//! Pure workshop options. The original recipe and the live world are read-only.
use crate::game_modes::WorldConfigDraft;
use crate::i18n::{Language, tr};
use crate::scenario_shared::{
    FounderPositionFile, FounderRoster, FounderSpecFile, LightCycleFile, NutrientPatchesFile,
    ScenarioFile, apply_scenario, validate_scenario,
};
use vitagene_scheduler::{LIGHT_FULL_RAW, SimConfig, four_shoals, straits_reef};

pub(crate) const MAX_SITES: u64 = 1024 * 1024;
pub(crate) const MAX_FOUNDERS: u32 = 16_384;
const DAY: u64 = 300;
const NORMAL_DAYLIGHT: u64 = 240;
const SHORT_DAYLIGHT: u64 = 90;
const PATCH_COUNT: u32 = 8;
const PATCH_SCALE: u32 = 12;
const Q: i32 = LIGHT_FULL_RAW;

fn text(lang: Language, ru: &'static str, en: &'static str) -> &'static str {
    match lang {
        Language::Ru => ru,
        Language::En => en,
    }
}

// One list defines the serialized choices, picker order and both languages.
macro_rules! options {
    ($name:ident { $($choice:ident => ($ru:literal, $en:literal)),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(crate) enum $name {
            #[default]
            Template,
            $($choice,)+
        }
        impl $name {
            pub const ALL: [Self; 1 + [$(Self::$choice),+].len()] = [Self::Template, $(Self::$choice),+];
            pub fn label(self, lang: Language) -> &'static str {
                match self {
                    Self::Template => text(lang, "По шаблону", "From template"),
                    $(Self::$choice => text(lang, $ru, $en),)+
                }
            }
        }
    };
}

options!(LightMode {
    Constant => ("Постоянный", "Constant"),
    DayNight => ("День и ночь", "Day and night"),
    LongNight => ("Долгая ночь", "Long night"),
});
options!(FieldMode {
    Uniform => ("Равномерно", "Uniform"),
    Patches => ("Пятна", "Patches"),
});
options!(OxygenMode {
    None => ("Без O₂", "No O₂"),
    Low => ("Мало · 1 q", "Low · 1 q"),
    Rich => ("Много · 8 q", "Rich · 8 q"),
});
options!(LayoutMode {
    Center => ("В центре", "Center"),
    FourShoals => ("Четыре отмели", "Four shoals"),
});
options!(FounderMode {
    Photosynthesis => ("Фотосинтез", "Photosynthesis"),
    Predation => ("Игла и Ковёр", "Needle and Meadow"),
    Defense => ("Охота и защита", "Hunt and defense"),
    NightPair => ("Пара · ночь", "Night pair"),
    FinPair => ("Пара · движение", "Movement pair"),
    ShellPair => ("Пара · ремонт", "Repair pair"),
    AllTraits => ("Все шесть", "All six"),
    NightKeeper => ("Ночник", "Night Keeper"),
    NightBlind => ("Слепец", "Night Blind"),
    RestingFin => ("Тихий плавник", "Resting Fin"),
    RestlessFin => ("Непоседа", "Restless Fin"),
    Patcher => ("Латальщик", "Patcher"),
    Brittle => ("Хрупкий", "Brittle"),
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EcologyOptions {
    pub light: LightMode,
    pub nutrients: FieldMode,
    pub toxins: FieldMode,
    pub oxygen: OxygenMode,
    pub founders: FounderMode,
    pub layout: LayoutMode,
}

impl FounderMode {
    fn paths(self) -> &'static [&'static str] {
        const NEEDLE: &str = "../genomes/reference/g19_needle.asm";
        const MEADOW: &str = "../genomes/reference/g23_meadow.asm";
        const SAIL: &str = "../genomes/defense/alert_sail.asm";
        const KEEPER: &str = "../genomes/traits/night_keeper.asm";
        const BLIND: &str = "../genomes/traits/night_blind.asm";
        const RESTING: &str = "../genomes/traits/resting_fin.asm";
        const RESTLESS: &str = "../genomes/traits/restless_fin.asm";
        const PATCHER: &str = "../genomes/traits/patcher.asm";
        const BRITTLE: &str = "../genomes/traits/brittle.asm";
        match self {
            Self::Template => &[],
            Self::Photosynthesis => &["../genomes/reference/g0_phototroph.asm"],
            Self::Predation => &[NEEDLE, MEADOW],
            Self::Defense => &[NEEDLE, SAIL],
            Self::NightKeeper => &[KEEPER],
            Self::NightBlind => &[BLIND],
            Self::RestingFin => &[RESTING],
            Self::RestlessFin => &[RESTLESS],
            Self::Patcher => &[PATCHER],
            Self::Brittle => &[BRITTLE],
            Self::NightPair => &[KEEPER, BLIND],
            Self::FinPair => &[RESTING, RESTLESS],
            Self::ShellPair => &[PATCHER, BRITTLE],
            Self::AllTraits => &[KEEPER, BLIND, RESTING, RESTLESS, PATCHER, BRITTLE],
        }
    }

    pub fn hint(self, lang: Language) -> &'static str {
        match self {
            Self::Template => text(
                lang,
                "Сохраняется состав исходного мира.",
                "Keep the original founder mix.",
            ),
            Self::Photosynthesis => text(
                lang,
                "Фототрофу нужны свет и питание.",
                "The phototroph needs light and nutrients.",
            ),
            Self::Predation => text(
                lang,
                "Синяя игла охотится на клетки Ковра.",
                "Blue Needle hunts Meadow cells.",
            ),
            Self::Defense => text(
                lang,
                "Парусник уходит от Иглы и может выпустить токсин.",
                "The Sail flees the Needle and can release toxin.",
            ),
            Self::NightKeeper | Self::NightBlind | Self::NightPair => text(
                lang,
                "Ночью Ночник тратит запас топлива, а Слепец пытается поймать свет.",
                "At night the Keeper burns stored fuel while Night Blind looks for light.",
            ),
            Self::RestingFin | Self::RestlessFin | Self::FinPair => text(
                lang,
                "Тихий плавник ночью отдыхает. Непоседа продолжает платить за движение.",
                "Resting Fin stops at dusk. Restless Fin keeps spending energy on movement.",
            ),
            Self::Patcher | Self::Brittle | Self::ShellPair => text(
                lang,
                "Добавьте токсин. Латальщик оплачивает ремонт, Хрупкий оставляет повреждения.",
                "Add toxin. Patcher pays for repair while Brittle leaves damage untreated.",
            ),
            Self::AllTraits => text(
                lang,
                "Три пары сравнивают ночной обмен, движение и ремонт. Нужно от шести клеток.",
                "Three pairs test night metabolism, movement and repair. Start with at least six cells.",
            ),
        }
    }
}

fn cycle(daylight: u64, light: i32) -> LightCycleFile {
    LightCycleFile {
        period_ticks: DAY,
        on_ticks: daylight,
        on_level_q16: light,
        off_level_q16: 0,
    }
}

/// A reproducible two-founder experiment, selected explicitly in the workshop.
pub(crate) fn trial_template() -> ScenarioFile {
    ScenarioFile {
        name: Some("breathing_lagoon".into()),
        schema_version: Some(2),
        ruleset_version: Some(4),
        seed: Some(43),
        ticks: Some(DAY),
        genome: Some("../genomes/reference/g0_phototroph.asm".into()),
        initial_cells: Some(2),
        max_cells: Some(256),
        world_width_cells: Some(32),
        world_height_cells: Some(32),
        cell_size_q16: Some(8 * Q),
        chunk_size: Some(16),
        founder_layout: Some("lattice".into()),
        founder_spacing_q16: Some(64 * Q),
        light_cycle: Some(cycle(NORMAL_DAYLIGHT, Q)),
        nutrients_q16: Some(48 * Q),
        carbon_dioxide_q16: Some(48 * Q),
        oxygen_q16: Some(4 * Q),
        toxins_q16: Some(0),
        initial_fuel_raw: Some(0),
        initial_detritus_raw: Some(0),
        mutation_enabled: Some(false),
        ..Default::default()
    }
}

impl EcologyOptions {
    pub fn hint(&self, lang: Language) -> &'static str {
        self.founders.hint(lang)
    }

    /// The displayed values are the active day / patch settings, not the
    /// ignored fallback values that also occur in some older recipes.
    pub fn draft(source: &ScenarioFile) -> Result<WorldConfigDraft, String> {
        let mut draft = WorldConfigDraft::from_scenario_file(source)?;
        if let Some(day) = &source.light_cycle {
            draft.light_q16 = if day.on_ticks == 0 {
                day.off_level_q16
            } else {
                day.on_level_q16
            }
            .to_string();
        } else if let Some(gradient) = &source.light_gradient {
            draft.light_q16 = gradient.max_q16.to_string();
        }
        for (patch, field) in [
            (&source.nutrient_patches, &mut draft.nutrients_q16),
            (&source.toxin_patches, &mut draft.toxins_q16),
            (&source.temperature_patches, &mut draft.temperature_q16),
        ] {
            if let Some(patch) = patch {
                *field = patch.inside_q16.to_string();
            }
        }
        if let Some(cycle) = &source.temperature_cycle {
            draft.temperature_q16 = if cycle.high_ticks == 0 {
                cycle.low_level_q16
            } else {
                cycle.high_level_q16
            }
            .to_string();
        }
        Ok(draft)
    }

    pub fn apply(
        &self,
        source: &ScenarioFile,
        draft: &WorldConfigDraft,
    ) -> Result<ScenarioFile, String> {
        let overlay = draft.apply_to_scenario(source).map_err(|_| {
            if let Some(error) = draft.validate().first() {
                format!(
                    "{} · {}",
                    tr(Language::Ru, error.field.label_key()),
                    tr(Language::Ru, error.error.key())
                )
            } else {
                "Слишком большое число в размере мира, числе клеток или частоте мутаций.".to_owned()
            }
        })?;
        let mut cfg = SimConfig::default();
        apply_scenario(&mut cfg, &overlay);
        // Reject unbounded requests before expanding a single founder slot.
        let (width, height) = (cfg.world.width_cells, cfg.world.height_cells);
        let sites = u64::from(width) * u64::from(height);
        let limit = cfg.max_cells.min(MAX_FOUNDERS);
        if sites > MAX_SITES {
            return Err(format!(
                "Слишком большое поле. Уменьшите площадь до {MAX_SITES} ячеек."
            ));
        }
        if cfg.initial_cells > limit {
            return Err(format!("Этот мир вмещает до {limit} начальных клеток."));
        }
        if cfg.offspring.mutation_rate_ppm > 1_000_000 {
            return Err("Вероятность мутации не может превышать 100 %.".into());
        }
        if !(0..=Q).contains(&cfg.light_uniform_raw) {
            return Err("Яркость должна быть от нуля до полного света.".into());
        }
        if cfg.nutrients_uniform_raw < 0 || cfg.toxins_uniform_raw < 0 {
            return Err("Уровни питания и токсинов не могут быть отрицательными.".into());
        }

        // Copy only overrides, preserving even omitted defaults on a round trip.
        let base = Self::draft(source)?;
        let mut out = source.clone();
        macro_rules! copy_changes {
            ($($field:ident),+) => {
                $(if draft.$field != base.$field { out.$field = overlay.$field; })+
            };
        }
        copy_changes!(
            seed,
            ticks,
            initial_cells,
            world_width_cells,
            world_height_cells,
            mutation_enabled,
            mutation_rate_ppm
        );
        if self.light != LightMode::Template || draft.light_q16 != base.light_q16 {
            self.light.apply(&mut out, &cfg)?;
        }
        if self.nutrients != FieldMode::Template || draft.nutrients_q16 != base.nutrients_q16 {
            self.nutrients.apply(
                &mut out.nutrients_q16,
                &mut out.nutrient_patches,
                cfg.nutrients_uniform_raw,
                &cfg,
                "питания",
            )?;
        }
        if self.toxins != FieldMode::Template || draft.toxins_q16 != base.toxins_q16 {
            self.toxins.apply(
                &mut out.toxins_q16,
                &mut out.toxin_patches,
                cfg.toxins_uniform_raw,
                &cfg,
                "токсинов",
            )?;
        }
        if draft.temperature_q16 != base.temperature_q16 {
            let raw = cfg.temperature_uniform_raw;
            if let Some(cycle) = &mut out.temperature_cycle {
                if cycle.high_ticks == 0 {
                    cycle.low_level_q16 = raw;
                } else {
                    cycle.high_level_q16 = raw;
                }
            } else if let Some(pattern) = &mut out.temperature_patches {
                pattern.inside_q16 = raw;
            } else {
                out.temperature_q16 = Some(raw);
            }
        }
        let oxygen = match self.oxygen {
            OxygenMode::Template => None,
            OxygenMode::None => Some(0),
            OxygenMode::Low => Some(Q),
            OxygenMode::Rich => Some(8 * Q),
        };
        if let Some(raw) = oxygen {
            out.oxygen_q16 = Some(raw);
            out.oxygen_patches = None;
        }
        self.set_founders(&mut out, cfg.initial_cells)?;
        validate_scenario(&out)
            .map_err(|_| "Проверьте состав основателей, их позиции и версию шаблона.".to_owned())?;
        let mut effective = SimConfig::default();
        apply_scenario(&mut effective, &out);
        effective
            .validate()
            .map_err(|_| "Проверьте размеры мира, уровни полей и цикл света.".to_owned())?;
        check_placement(&out, &effective)?;
        Ok(out)
    }

    fn set_founders(&self, out: &mut ScenarioFile, count: u32) -> Result<(), String> {
        if self.layout != LayoutMode::Template {
            out.founder_positions_q16 = None;
            out.founder_layout = Some(
                if self.layout == LayoutMode::Center {
                    "lattice"
                } else {
                    "four_shoals"
                }
                .into(),
            );
        }
        let positions = out.founder_positions_q16.as_ref();
        if let Some(points) = positions
            && points.len() != count as usize
        {
            return Err(format!(
                "В шаблоне задано {} позиций. Верните это число клеток или выберите центр либо четыре отмели.",
                points.len()
            ));
        }
        let paths = self.founders.paths();
        if !paths.is_empty() {
            if paths.len() > count as usize {
                return Err(format!(
                    "Для выбранного состава нужно не менее {} клеток.",
                    paths.len()
                ));
            }
            out.initial_cells = Some(count);
            out.genome = None;
            out.founder_roster = None;
            out.founders = None;
            if positions.is_some() {
                // Explicit positions require the schema-v2 list in slot order.
                out.founders = Some(
                    paths
                        .iter()
                        .cycle()
                        .take(count as usize)
                        .map(|&path| FounderSpecFile {
                            genome: path.into(),
                            count: None,
                        })
                        .collect(),
                );
            } else if let [path] = paths {
                out.genome = Some((*path).into());
            } else {
                out.founder_roster = Some(FounderRoster::Paths(
                    paths.iter().map(|&s| s.into()).collect(),
                ));
            }
        } else if let Some(FounderRoster::Paths(list) | FounderRoster::VariedV1(list)) =
            &out.founder_roster
            && list.len() > count as usize
        {
            return Err(format!(
                "Для списка шаблона нужно от {} клеток. Выберите более короткий состав.",
                list.len()
            ));
        } else if let Some(groups) = &mut out.founders {
            // Round cumulative quotas so the last boundary is always count.
            let total: u64 = groups.iter().map(|g| u64::from(g.count.unwrap_or(1))).sum();
            if total != u64::from(count) {
                if total == 0 || total > u64::from(MAX_FOUNDERS) {
                    return Err("Исходный состав выходит за пределы мастерской.".into());
                }
                let (mut prefix, mut assigned) = (0, 0);
                for group in groups {
                    prefix += u64::from(group.count.unwrap_or(1));
                    let end = (prefix * u64::from(count) + total / 2) / total;
                    if end == assigned {
                        return Err("Для всех групп шаблона не хватает клеток. Увеличьте число или смените состав.".into());
                    }
                    group.count = Some((end - assigned) as u32);
                    assigned = end;
                }
            }
        }
        Ok(())
    }
}

impl LightMode {
    fn apply(self, out: &mut ScenarioFile, cfg: &SimConfig) -> Result<(), String> {
        let level = cfg.light_uniform_raw;
        if self == Self::Template {
            if let Some(day) = &mut out.light_cycle {
                if day.on_ticks == 0 {
                    day.off_level_q16 = level;
                } else {
                    day.on_level_q16 = level;
                }
            } else if let Some(g) = &mut out.light_gradient {
                g.max_q16 = level;
                let axis_length = match g.axis {
                    crate::scenario_shared::GradientAxisFile::X => cfg.world.width_cells,
                    crate::scenario_shared::GradientAxisFile::Y => cfg.world.height_cells,
                };
                if axis_length == 1 {
                    g.min_q16 = level;
                }
            } else {
                out.light_q16 = Some(level);
            }
            return Ok(());
        }
        out.light_q16 = Some(level);
        out.light_gradient_q16 = None;
        out.light_gradient = None;
        out.light_cycle = match self {
            Self::DayNight => Some(cycle(NORMAL_DAYLIGHT, level)),
            Self::LongNight => Some(cycle(SHORT_DAYLIGHT, level)),
            _ => None,
        };
        if out.light_cycle.is_some() && level == 0 {
            return Err("Для смены дня и ночи задайте яркость выше нуля.".into());
        }
        Ok(())
    }
}

impl FieldMode {
    fn apply(
        self,
        uniform: &mut Option<i32>,
        pattern: &mut Option<NutrientPatchesFile>,
        level: i32,
        cfg: &SimConfig,
        name: &str,
    ) -> Result<(), String> {
        if self == Self::Template
            && let Some(patch) = pattern
        {
            patch.inside_q16 = level;
            return Ok(());
        }
        *uniform = Some(level);
        *pattern = if self == Self::Patches {
            if level == 0 {
                return Err(format!("Для пятен {name} нужен уровень выше нуля."));
            }
            let (w, h) = (cfg.world.width_cells, cfg.world.height_cells);
            // Bound the footprint so even overlapping draws leave open water.
            let radius = (w.min(h) / PATCH_SCALE).max(1);
            let area = w * h;
            if area <= 5 {
                return Err("Для пятен нужно хотя бы шесть ячеек поля.".into());
            }
            let count = (area / (2 * radius + 1).pow(2) / 2).clamp(1, PATCH_COUNT);
            Some(NutrientPatchesFile {
                seed: None,
                count,
                radius,
                inside_q16: level,
                outside_q16: 0,
            })
        } else {
            None
        };
        Ok(())
    }
}

fn check_placement(out: &ScenarioFile, cfg: &SimConfig) -> Result<(), String> {
    let size = cfg.world.world_size();
    let check = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= size.x.raw() || y >= size.y.raw() {
            return Err(
                "Позиции шаблона выходят за границы мира. Увеличьте поле или смените расстановку."
                    .to_owned(),
            );
        }
        let index = |v: i32| (v / cfg.world.cell_size.raw()) as u32;
        if cfg.ruleset.uses_straits()
            && straits_reef(
                cfg.world.width_cells,
                cfg.world.height_cells,
                index(x),
                index(y),
            )
        {
            return Err(
                "Одна из клеток попадает на риф. Измените размер мира или выберите центр.".into(),
            );
        }
        Ok(())
    };
    if let Some(positions) = &out.founder_positions_q16 {
        for &position in positions {
            let (FounderPositionFile::Pair([x_q16, y_q16])
            | FounderPositionFile::Object { x_q16, y_q16 }) = position;
            check(x_q16, y_q16)?;
        }
    } else if out.founder_layout.as_deref() == Some("four_shoals") {
        let positions = four_shoals(cfg).map_err(|_| "На четырёх отмелях тесно. Увеличьте поле, уменьшите число клеток или выберите центр.".to_owned())?;
        for p in positions {
            check(p.x.raw(), p.y.raw())?;
        }
    } else {
        // Match the scheduler's centered row-major lattice without creating a world.
        let columns = (cfg.initial_cells - 1).isqrt() + 1;
        let rows = cfg.initial_cells.div_ceil(columns);
        let span = |slots: u32| i64::from(slots - 1) * i64::from(cfg.initial_spacing.raw());
        if span(columns) >= i64::from(size.x.raw()) || span(rows) >= i64::from(size.y.raw()) {
            return Err(
                "Клетки не помещаются в центре. Увеличьте поле или уменьшите число клеток.".into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{AssetResolver, EMBEDDED_SCENARIOS};
    use crate::game_modes::GameMode;
    use crate::scenario_launch::PreparedScenarioLaunch;
    use crate::scenario_shared::{GradientAxisFile, LightGradientFile, parse_scenario_str};
    use vitagene_scheduler::{ScenarioFieldChannel as Channel, Simulation};

    fn template(name: &str) -> ScenarioFile {
        let path = format!("scenarios/{name}.json");
        let asset = EMBEDDED_SCENARIOS
            .iter()
            .find(|asset| asset.relative_path == path)
            .unwrap();
        parse_scenario_str(asset.source).unwrap()
    }

    fn launch(recipe: &ScenarioFile) -> Simulation {
        let resolver = AssetResolver::new(None, None, None, Default::default());
        let draft = WorldConfigDraft::from_scenario_file(recipe).unwrap();
        PreparedScenarioLaunch::from_file(&resolver, recipe, None, &draft, GameMode::Ecosystem)
            .unwrap()
            .build_simulation()
            .unwrap()
    }

    #[test]
    fn unedited_recipes_remain_identical_including_hidden_fallbacks() {
        for asset in EMBEDDED_SCENARIOS {
            let source = parse_scenario_str(asset.source).unwrap();
            let draft = EcologyOptions::draft(&source).unwrap();
            let effective = EcologyOptions::default().apply(&source, &draft);
            assert_eq!(effective, Ok(source), "{}", asset.relative_path);
        }
    }

    #[test]
    fn template_edits_reach_cycles_gradients_and_inside_of_patches() {
        let options = EcologyOptions::default();
        let s = template("s8_seasonal_closed_cycle");
        let mut d = EcologyOptions::draft(&s).unwrap();
        assert_eq!(d.temperature_q16, "32768");
        d.temperature_q16 = "20000".into();
        d.light_q16 = "40000".into();
        let edited = options.apply(&s, &d).unwrap();
        assert_eq!(edited.light_cycle.as_ref().unwrap().period_ticks, 600);
        assert_eq!(
            edited.temperature_cycle.as_ref().unwrap().low_level_q16,
            -32768
        );
        let sim = launch(&edited);
        assert_eq!(sim.world().get_field(Channel::Light, 0, 0).raw(), 40_000);
        assert_eq!(
            sim.world().get_field(Channel::Temperature, 0, 0).raw(),
            20_000
        );

        let mut s = template("s2_patchy_nutrients");
        s.light_gradient = Some(LightGradientFile {
            axis: GradientAxisFile::Y,
            min_q16: 123,
            max_q16: 48_000,
        });
        s.toxin_patches = template("s7_toxin_inhibition").toxin_patches;
        let mut d = EcologyOptions::draft(&s).unwrap();
        assert_eq!(d.nutrients_q16, (64 * Q).to_string());
        assert_eq!(d.toxins_q16, Q.to_string());
        assert_eq!(d.light_q16, "48000");
        d.world_width_cells = "48".into();
        d.world_height_cells = "48".into();
        d.initial_cells = "1".into();
        d.nutrients_q16 = (17 * Q).to_string();
        d.toxins_q16 = (3 * Q).to_string();
        d.light_q16 = "33000".into();
        let edited = options.apply(&s, &d).unwrap();
        let sim = launch(&edited);
        assert_eq!(sim.world().get_field(Channel::Light, 0, 0).raw(), 123);
        assert_eq!(sim.world().get_field(Channel::Light, 0, 47).raw(), 33_000);
        assert_eq!(edited.nutrient_patches.as_ref().unwrap().outside_q16, 2 * Q);
        assert_eq!(edited.toxin_patches.as_ref().unwrap().seed, Some(7000));
        for (channel, inside) in [(Channel::Nutrients, 17 * Q), (Channel::Toxins, 3 * Q)] {
            assert!(
                (0..48)
                    .any(|x| (0..48).any(|y| sim.world().get_field(channel, x, y).raw() == inside))
            );
        }
    }

    #[test]
    fn explicit_choices_clear_conflicts_and_custom_patterns_replay() {
        let mut s = trial_template();
        s.light_cycle = None;
        s.light_gradient = template("s1_light_gradient").light_gradient;
        s.oxygen_patches = template("s7_toxin_inhibition").toxin_patches;
        let mut d = EcologyOptions::draft(&s).unwrap();
        let mut options = EcologyOptions {
            light: LightMode::LongNight,
            nutrients: FieldMode::Patches,
            toxins: FieldMode::Patches,
            oxygen: OxygenMode::Low,
            ..Default::default()
        };
        assert!(options.apply(&s, &d).unwrap_err().contains("токсинов"));
        d.toxins_q16 = (4 * Q).to_string();
        let edited = options.apply(&s, &d).unwrap();
        assert!(edited.light_gradient.is_none() && edited.light_gradient_q16.is_none());
        assert!(edited.oxygen_patches.is_none());
        let mut sim = launch(&edited);
        assert_eq!(sim.state_hash(), launch(&edited).state_hash());
        assert_eq!(sim.world().get_field(Channel::Oxygen, 2, 2).raw(), Q);
        for (channel, level) in [(Channel::Nutrients, 48 * Q), (Channel::Toxins, 4 * Q)] {
            let total = sim.world().field_total_raw(channel);
            assert!(total > 0 && total < i64::from(level) * 32 * 32);
        }
        sim.run_ticks(SHORT_DAYLIGHT).unwrap();
        assert_eq!(sim.world().field_total_raw(Channel::Light), 0);
        options.light = LightMode::Constant;
        options.toxins = FieldMode::Uniform;
        options.nutrients = FieldMode::Uniform;
        let plain = options.apply(&edited, &d).unwrap();
        assert!(
            plain.light_cycle.is_none()
                && plain.toxin_patches.is_none()
                && plain.nutrient_patches.is_none()
        );
        assert_eq!(
            launch(&plain).world().field_total_raw(Channel::Toxins),
            4 * i64::from(Q) * 32 * 32
        );
    }

    #[test]
    fn explicit_positions_preserve_order_and_refuse_wrapping_or_silent_loss() {
        let s = template("filter_garden");
        let mut d = EcologyOptions::draft(&s).unwrap();
        let mut options = EcologyOptions {
            founders: FounderMode::NightPair,
            ..Default::default()
        };
        let pair = options.apply(&s, &d).unwrap();
        assert_eq!(pair.founder_positions_q16, s.founder_positions_q16);
        let sim = launch(&pair);
        let genomes: Vec<_> = sim.cells().iter().map(|c| c.genome).collect();
        assert_eq!(genomes.len(), 18);
        assert_ne!(genomes[0], genomes[1]);
        assert!(
            genomes
                .iter()
                .enumerate()
                .all(|(i, g)| *g == genomes[i % 2])
        );
        d.world_width_cells = "8".into();
        assert!(options.apply(&s, &d).unwrap_err().contains("границы"));
        d.initial_cells = "9".into();
        assert!(options.apply(&s, &d).unwrap_err().contains("18"));
        options.layout = LayoutMode::FourShoals;
        options.founders = FounderMode::Template;
        let smaller = options.apply(&s, &d).unwrap();
        assert!(smaller.founder_positions_q16.is_none());
        assert_eq!(smaller.founder_layout.as_deref(), Some("four_shoals"));
        assert_eq!(
            smaller
                .founders
                .as_ref()
                .unwrap()
                .iter()
                .map(|g| g.count.unwrap())
                .collect::<Vec<_>>(),
            [4, 4, 1]
        );
        assert_eq!(launch(&smaller).cells().len(), 9);
    }

    #[test]
    fn every_workshop_choice_launches_in_the_straits() {
        let s = template("living_straits");
        let draft = EcologyOptions::draft(&s).unwrap();
        let check = |options: EcologyOptions| {
            let json = serde_json::to_string(&options).unwrap();
            let saved: EcologyOptions = serde_json::from_str(&json).unwrap();
            assert_eq!(saved, options);
            assert!(!saved.hint(Language::Ru).is_empty());
            let sim = launch(&saved.apply(&s, &draft).unwrap());
            assert_eq!(sim.cells().len(), s.initial_cells.unwrap() as usize);
            assert!(sim.cells().iter().all(|c| !sim.is_reef(c.position)));
            if saved.founders != FounderMode::Template {
                let genomes: std::collections::BTreeSet<_> =
                    sim.cells().iter().map(|c| c.genome).collect();
                assert_eq!(genomes.len(), saved.founders.paths().len());
            }
        };
        macro_rules! exercise {
            ($field:ident, $ty:ident) => {
                for value in $ty::ALL {
                    for lang in Language::ALL {
                        assert!(!value.label(lang).is_empty());
                    }
                    check(EcologyOptions {
                        $field: value,
                        ..Default::default()
                    });
                }
            };
        }
        exercise!(founders, FounderMode);
        exercise!(layout, LayoutMode);
        exercise!(light, LightMode);
        exercise!(nutrients, FieldMode);
        exercise!(toxins, FieldMode);
        exercise!(oxygen, OxygenMode);
    }

    #[test]
    fn refuse_unknown_fields_and_arbitrary_genome_paths() {
        let mut invalid = serde_json::to_value(EcologyOptions::default()).unwrap();
        invalid["path"] = "unexpected".into();
        assert!(serde_json::from_value::<EcologyOptions>(invalid).is_err());
        let mut invalid = serde_json::to_value(EcologyOptions::default()).unwrap();
        invalid["founders"] = "../custom.asm".into();
        assert!(serde_json::from_value::<EcologyOptions>(invalid).is_err());
    }

    #[test]
    fn pair_trials_use_the_matching_two_founder_world() {
        let source = trial_template();
        for founders in [
            FounderMode::NightPair,
            FounderMode::FinPair,
            FounderMode::ShellPair,
        ] {
            let mut draft = EcologyOptions::draft(&source).unwrap();
            if founders == FounderMode::ShellPair {
                draft.toxins_q16 = (4 * Q).to_string();
            }
            let options = EcologyOptions {
                founders,
                ..Default::default()
            };
            let mut sim = launch(&options.apply(&source, &draft).unwrap());
            let ids: Vec<_> = sim.cells().ids().collect();
            assert_eq!(ids.len(), 2);
            let pos = |i: usize| sim.cells().get(ids[i]).unwrap().position;
            assert_eq!(pos(1).x.raw() - pos(0).x.raw(), 64 * Q);
            assert_eq!(pos(1).y, pos(0).y);
            sim.run_ticks(167).unwrap();
            assert!(sim.cells().get(ids[0]).is_some());
            if founders == FounderMode::ShellPair {
                assert!(sim.cells().get(ids[1]).is_none());
                continue;
            }
            sim.run_ticks(239 - 167).unwrap();
            let paid = |sim: &Simulation| {
                ids.iter()
                    .map(|&id| sim.career(id).unwrap().counts.movement_raw)
                    .collect::<Vec<_>>()
            };
            let before = paid(&sim);
            sim.run_ticks(60).unwrap();
            if founders == FounderMode::NightPair {
                let a = sim.cells().get(ids[0]).unwrap();
                let b = sim.cells().get(ids[1]).unwrap();
                assert_eq!((a.f_raw, b.f_raw), (Q / 2, 9 * Q / 2));
                assert_eq!(a.energy_raw - b.energy_raw, 224 * 256);
            } else {
                let after = paid(&sim);
                assert_eq!(after[0], before[0]);
                assert_eq!(after[1] - before[1], 135 * 256 / 2);
            }
            assert!(sim.audit().balanced);
        }
    }

    #[test]
    fn reject_oversized_worlds_before_roster_expansion_and_allow_wide_maps() {
        let mut s = trial_template();
        s.max_cells = Some(u32::MAX);
        let options = EcologyOptions::default();
        let mut d = EcologyOptions::draft(&s).unwrap();
        d.world_width_cells = "2048".into();
        d.world_height_cells = "512".into();
        options.apply(&s, &d).unwrap();
        d.world_height_cells = "513".into();
        assert!(options.apply(&s, &d).unwrap_err().contains("площадь"));
        d.world_height_cells = "512".into();
        d.initial_cells = u32::MAX.to_string();
        assert!(options.apply(&s, &d).unwrap_err().contains("16384"));
        d.initial_cells = "1".into();
        let pair = EcologyOptions {
            founders: FounderMode::FinPair,
            ..Default::default()
        };
        assert!(pair.apply(&s, &d).unwrap_err().contains("2"));
        d.initial_cells = "0".into();
        assert!(options.apply(&s, &d).is_err());
        d.initial_cells = "1".into();
        d.light_q16 = (Q + 1).to_string();
        assert!(options.apply(&s, &d).unwrap_err().contains("Яркость"));
    }
}

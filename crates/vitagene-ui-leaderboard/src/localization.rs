//! Local EN/RU dictionary, death-cause/preview labels and metric display
//! helpers for the Leaderboard UI (VIT-142).
//!
//! The crate keeps its own small dictionary instead of depending on
//! `apps/desktop`: every user-visible string has an EN and an RU field, and
//! the parity test walks [`LeaderboardTextKey::ALL`].

use vitagene_protocol::sim_v2_queries::{
    LifeFilter, RankingGroup, RankingMetric, VisualPhenotypeV1,
};
use vitagene_render::{
    PhenotypeVisual, PreviewPattern, PreviewPigmentCast, PreviewTheme, describe_preview,
    sanitize_preview_visual,
};

/// UI language supported by the standalone leaderboard crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LeaderboardLanguage {
    /// English strings.
    #[default]
    En,
    /// Russian strings.
    Ru,
}

impl LeaderboardLanguage {
    /// All supported languages.
    pub const ALL: [Self; 2] = [Self::En, Self::Ru];

    /// Stable language code used by host UI session helpers.
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }

    /// Return a localized text value.
    pub const fn text(self, key: LeaderboardTextKey) -> &'static str {
        key.text(self)
    }
}

macro_rules! leaderboard_texts {
    ($($variant:ident => ($en:literal, $ru:literal)),+ $(,)?) => {
        /// Every localized UI string used by the Leaderboard crate.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum LeaderboardTextKey {
            $(
                #[allow(missing_docs)]
                $variant,
            )+
        }

        impl LeaderboardTextKey {
            /// Every key, for parity tests and palette indexing.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Stable debug/name identifier.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant)),+
                }
            }

            /// Localized string for `language`.
            pub const fn text(self, language: LeaderboardLanguage) -> &'static str {
                match language {
                    LeaderboardLanguage::En => match self {
                        $(Self::$variant => $en),+
                    },
                    LeaderboardLanguage::Ru => match self {
                        $(Self::$variant => $ru),+
                    },
                }
            }
        }
    };
}

leaderboard_texts! {
    // Panel chrome and states.
    Title => ("Leaderboard · Hall of Fame", "Рейтинг · Зал славы"),
    HeaderTitle => ("Hall of Fame", "Зал славы"),
    Subtitle => ("Snapshot-bound read-only ranking of cell careers", "Рейтинг карьер клеток только для чтения, привязанный к снимку"),
    ShortcutHint => ("Open: Ctrl+Shift+H", "Открыть: Ctrl+Shift+H"),
    CloseButton => ("Close", "Закрыть"),
    CloseHint => ("Close (Esc)", "Закрыть (Esc)"),
    Refresh => ("Refresh", "Обновить"),
    Retry => ("Retry", "Повторить"),
    Reset => ("Reset", "Сбросить"),
    ResetFilters => ("Reset filters", "Сбросить фильтры"),
    Apply => ("Apply", "Применить"),
    Cancel => ("Cancel", "Отмена"),
    Loading => ("Loading leaderboard…", "Загрузка рейтинга…"),
    LoadingMore => ("Loading next page…", "Загрузка следующей страницы…"),
    LoadingCompact => ("Loading…", "Загрузка…"),
    LoadingMoreCompact => ("Loading more…", "Загрузка ещё…"),
    Empty => ("No ranked records for this snapshot and filters.", "Нет записей рейтинга для этого снимка и фильтров."),
    EmptyCompact => ("No records", "Нет записей"),
    EmptyWorld => ("Empty world: no cells, genomes or lineages recorded yet.", "Пустой мир: клетки, геномы и линии ещё не записаны."),
    NoSearchMatches => ("No loaded rows match the search.", "Среди загруженных строк ничего не найдено."),
    Unavailable => ("Unavailable", "Недоступно"),
    UnavailableStatus => ("Leaderboard is unavailable", "Рейтинг недоступен"),
    UnavailableNoSnapshot => ("No committed snapshot is bound yet.", "Снимок мира ещё не привязан."),
    ErrorStatus => ("Failed to load leaderboard", "Не удалось загрузить рейтинг"),
    ErrorCompact => ("Error", "Ошибка"),
    ErrorInvalidQuery => ("Invalid leaderboard query: ", "Некорректный запрос рейтинга: "),
    ErrorInvalidPage => ("Invalid leaderboard page: ", "Некорректная страница рейтинга: "),
    ErrorUnexpectedResult => ("Unexpected leaderboard result type", "Неожиданный тип ответа рейтинга"),
    StaleIgnoredPrefix => ("Stale responses ignored: ", "Устаревших ответов проигнорировано: "),
    SearchHint => ("Filters loaded rows only", "Фильтрует только загруженные строки"),
    EvictedPrefix => ("Evicted records: ", "Вытеснено записей: "),
    EvictedNotice => ("Evicted records are absent from the saved sample.", "Вытесненные записи отсутствуют в сохранённой выборке."),
    LoadedLabel => ("Loaded", "Загружено"),
    OfLabel => ("of", "из"),
    RowsLabel => ("rows", "строк"),
    PagesLabel => ("pages", "страниц"),
    LoadMore => ("Load more", "Загрузить ещё"),
    NoMorePages => ("All matching rows loaded", "Все подходящие строки загружены"),
    Snapshot => ("Snapshot", "Снимок"),
    Tick => ("tick", "тик"),
    Revision => ("revision", "ревизия"),
    Epoch => ("epoch", "эпоха"),
    SnapshotModeLive => ("Live", "Живой"),
    SnapshotModeFrozen => ("Frozen", "Заморожен"),
    FreezeAction => ("Freeze snapshot", "Заморозить снимок"),
    LiveAction => ("Return to live snapshot", "Вернуться к живому снимку"),
    LiveHint => ("Live mode follows the newest committed snapshot with throttling.", "Живой режим следует за новым зафиксированным снимком с ограничением частоты."),
    FrozenHint => ("Frozen mode keeps queries bound to the frozen snapshot and ignores live updates.", "Замороженный режим удерживает запросы на замороженном снимке и игнорирует живые обновления."),
    DataSnapshotPrefix => ("Data snapshot tick ", "Снимок данных, тик "),
    StatusPrefix => ("Status: ", "Статус: "),
    SnapshotTooltipTitle => ("Snapshot details", "Детали снимка"),
    StatusTooltipAria => ("Status and snapshot details", "Статус и детали снимка"),

    // Tabs.
    TabCells => ("Cells", "Клетки"),
    TabGenomes => ("Genomes", "Геномы"),
    TabLineages => ("Lineages", "Линии"),
    TabsAria => ("Leaderboard ranking group", "Группа рейтинга"),
    TabAriaSuffix => ("leaderboard tab", "вкладка рейтинга"),
    SelectedTab => ("selected", "выбрана"),

    // Filters and search.
    FiltersAria => ("Leaderboard filters", "Фильтры рейтинга"),
    FiltersButton => ("Filters", "Фильтры"),
    FiltersPopoverAria => ("Secondary filter controls", "Дополнительные фильтры рейтинга"),
    Search => ("Search", "Поиск"),
    SearchPlaceholder => ("Search cell, genome, lineage…", "Поиск клетки, генома, линии…"),
    LifeFilter => ("Life", "Жизнь"),
    LifeAll => ("All", "Все"),
    LifeAlive => ("Alive", "Живые"),
    LifeDead => ("Dead", "Мёртвые"),
    TimeWindow => ("Time window", "Окно времени"),
    FromTick => ("From tick", "С тика"),
    ToTick => ("To tick", "По тик"),
    ToTickUnbounded => ("snapshot", "снимок"),
    MinAge => ("Min age", "Мин. возраст"),
    MinObservations => ("Min records", "Мин. записей"),
    GenomeFilter => ("Genome", "Геном"),
    LineageFilter => ("Lineage", "Линия"),
    Any => ("Any", "Любой"),
    ActiveGenome => ("Genome filter", "Фильтр генома"),
    ActiveLineage => ("Lineage filter", "Фильтр линии"),
    FilterEditingHint => ("Type value, Enter applies, Esc cancels", "Введите значение, Enter — применить, Esc — отмена"),
    FilterLifeHint => ("Enter cycles All / Alive / Dead", "Enter переключает Все / Живые / Мёртвые"),
    FilterResetHint => ("Enter resets filters", "Enter сбрасывает фильтры"),
    FilterGenomeHint => ("Enter edits genome as isa:hex or 64-hex", "Enter редактирует геном как isa:hex или 64 hex-символа"),
    FilterNumericHint => ("Enter edits the number", "Enter редактирует число"),
    FilterControlsAria => ("Filter controls", "Элементы фильтров"),

    // Table, columns, units and sorting.
    TableAria => ("Leaderboard table", "Таблица рейтинга"),
    ColumnRank => ("Rank", "Место"),
    ColumnCandidate => ("Candidate", "Кандидат"),
    ColumnStatus => ("Status", "Статус"),
    ColumnLifespan => ("Lifespan", "Продолжительность жизни"),
    ColumnEfficiency => ("Efficiency", "Эффективность"),
    ColumnOffspring => ("Offspring", "Потомство"),
    ColumnEnergyRate => ("Energy rate", "Поток энергии"),
    ColumnMatterRate => ("Matter rate", "Поток материи"),
    ColumnActions => ("Actions", "Действия"),
    ColumnMutations => ("Mutations", "Мутации"),
    ColumnCompare => ("Compare", "Сравнить"),
    UnitTicks => ("ticks", "тики"),
    UnitSeconds => ("s", "с"),
    UnitRatio => ("ratio", "доля"),
    UnitRaw => ("raw", "сырые ед."),
    UnitCount => ("count", "кол-во"),
    UnitRawPerSecond => ("raw/s", "сырые ед./с"),
    UnitPerSecond => ("1/s", "1/с"),
    UnitRawPerChild => ("raw/child", "сырые ед./потомка"),
    SortBy => ("Sort by", "Сортировать по"),
    SortedAscending => ("sorted ascending", "по возрастанию"),
    SortedDescending => ("sorted descending", "по убыванию"),
    SortHint => ("Enter sorts; arrows choose column", "Enter сортирует; стрелки выбирают столбец"),
    TableHint => ("Arrows select row; Enter opens details; Space toggles compare", "Стрелки выбирают строку; Enter открывает детали; Пробел переключает сравнение"),
    RowAriaPrefix => ("Row", "Строка"),
    RankLabel => ("Rank", "Место"),
    ScoreLabel => ("Score", "Балл"),
    ActiveMetricLabel => ("Active sort metric", "Активная метрика сортировки"),
    MetricLabel => ("Metric", "Метрика"),

    // Candidate identity and life state.
    Cell => ("Cell", "Клетка"),
    Genome => ("Genome", "Геном"),
    Lineage => ("Lineage", "Линия"),
    RepresentativeCell => ("Representative cell", "Представительная клетка"),
    GenomeIdShort => ("Genome ID", "ID генома"),
    LineageIdShort => ("Lineage ID", "ID линии"),
    CellIdShort => ("Cell ID", "ID клетки"),
    StatusAlive => ("Alive", "Живая"),
    StatusDead => ("Dead", "Мёртвая"),
    StatusMixed => ("Mixed", "Смешанная группа"),
    Censored => ("Censored", "Цензурировано"),
    CensoredCaveat => ("Right-censored: still alive at the snapshot; completed lifespan is unavailable.", "Правое цензурирование: клетка жива на момент снимка; завершённая продолжительность жизни недоступна."),
    Partial => ("Partial", "Неполное наблюдение"),
    PartialCaveat => ("Partial observation: history started after birth and is excluded from fitness metrics.", "Неполное наблюдение: история началась после рождения и исключена из метрик приспособленности."),

    // Podium.
    PodiumTitle => ("Top 3", "Топ-3"),
    PodiumAria => ("Podium top candidates", "Подиум лучших кандидатов"),
    PodiumRankLabel => ("Rank", "Место"),
    PodiumCardAria => ("Podium card", "Карточка подиума"),
    TableTopThreeOnly => ("Top 3 candidates are shown in the strip above; no lower ranks are loaded.", "Топ-3 кандидата показаны в полосе выше; строки ниже 3-го места не загружены."),
    MetricsButton => ("Metrics", "Метрики"),
    MetricsMenuAria => ("Sort metrics", "Метрики сортировки"),
    LivingCount => ("Living", "Живых"),
    DeadCount => ("Dead", "Мёртвых"),
    PartialCount => ("Partial", "Неполных"),
    RecordsCount => ("Records", "Записей"),

    // Detail drawer.
    DetailTitle => ("Candidate details", "Детали кандидата"),
    DetailAria => ("Candidate details drawer", "Панель деталей кандидата"),
    Identity => ("Identity", "Идентичность"),
    ParentCell => ("Parent cell", "Родительская клетка"),
    NoneValue => ("none", "нет"),
    BirthDepth => ("Birth depth", "Глубина рождения"),
    BirthTick => ("Birth tick", "Тик рождения"),
    ObservedFrom => ("Observed from tick", "Наблюдение с тика"),
    AgeTicks => ("Age (ticks)", "Возраст (тики)"),
    DeathTick => ("Death tick", "Тик смерти"),
    DeathCause => ("Death cause", "Причина смерти"),
    SampleInfo => ("Representative sample", "Представительная запись"),
    GroupSummary => ("Group summary", "Сводка группы"),
    TotalTicks => ("Total ticks", "Всего тиков"),
    MaxAge => ("Max age", "Макс. возраст"),
    MedianAge => ("Median age", "Медианный возраст"),
    MaxDepth => ("Max depth", "Макс. глубина"),
    ParetoFront => ("Pareto front", "Фронт Парето"),
    ParetoYes => ("On front", "На фронте"),
    ParetoNo => ("Not on front", "Не на фронте"),
    ParetoUnknown => ("Not computed", "Не вычислено"),
    FitnessMetrics => ("Fitness metrics", "Метрики приспособленности"),
    CareerCounters => ("Career counters", "Счётчики карьеры"),
    Counter => ("Counter", "Счётчик"),
    RawColumn => ("Raw", "Сырое"),
    Q16Column => ("Q16.16 (fixed)", "Q16.16 (фикс.)"),
    ValueColumn => ("Value", "Значение"),
    UnitsColumn => ("Units", "Единицы"),
    EfficiencyBreakdown => ("Efficiency breakdown", "Разбор эффективности"),
    EnergyEfficiency => ("Energy efficiency", "Эффективность энергии"),
    FormulaUseful => ("useful / (external + chemical)", "полезная / (внешняя + химическая)"),
    UsefulRaw => ("Useful raw", "Полезное сырое"),
    ExternalRaw => ("External raw", "Внешнее сырое"),
    ChemicalRaw => ("Chemical raw", "Химическое сырое"),
    ConsumedRaw => ("Consumed raw", "Потреблённое сырое"),
    MatterEfficiency => ("Matter efficiency", "Эффективность материи"),
    FormulaMatter => ("built / converted", "построено / преобразовано"),
    BuiltRaw => ("Built raw", "Построенное сырое"),
    ConvertedRaw => ("Converted raw", "Преобразованное сырое"),
    SpentRaw => ("Spent raw", "Затраченное сырое"),
    SpentBreakdown => ("Spent breakdown", "Разбор затрат"),
    Share => ("Share", "Доля"),
    DetailActions => ("Detail actions", "Действия с кандидатом"),
    DetailActionsHint => ("Arrows choose action; Enter activates; Esc closes", "Стрелки выбирают действие; Enter запускает; Esc закрывает"),
    ActionOpenGenomeLab => ("Open Genome Lab", "Открыть Genome Lab"),
    ActionShowTimeline => ("Show on timeline", "Показать на таймлайне"),
    ActionShowLineage => ("Show in lineage", "Показать в линии"),
    ActionFollowCell => ("Follow cell", "Следовать за клеткой"),
    ActionCompare => ("Compare", "Сравнить"),
    ActionAddCompare => ("Add to compare", "Добавить в сравнение"),
    ActionRemoveCompare => ("Remove from compare", "Убрать из сравнения"),
    ActionCloseDetail => ("Close details", "Закрыть детали"),
    FollowUnavailable => ("Follow unavailable: representative cell is dead.", "Следование недоступно: представительная клетка мертва."),

    // Compare.
    CompareTitle => ("Compare candidates", "Сравнение кандидатов"),
    CompareAria => ("Compare up to three candidates", "Сравнение до трёх кандидатов"),
    CompareEmpty => ("Select up to three rows to compare side by side.", "Выберите до трёх строк для сравнения рядом."),
    CompareLimit => ("Compare limit reached: at most 3 candidates.", "Достигнут предел сравнения: максимум 3 кандидата."),
    CompareAdd => ("Add to compare", "Добавить к сравнению"),
    CompareRemove => ("Remove from compare", "Убрать из сравнения"),
    CompareSelected => ("In compare", "В сравнении"),
    CompareNotSelected => ("Not in compare", "Не в сравнении"),
    CompareNoVerdict => ("No automatic verdict: values are shown side by side without a better/worse ranking.", "Без автоматического вердикта: значения показаны рядом, без ранжирования «лучше/хуже»."),
    CompareCensored => ("Censored candidate", "Кандидат с цензурированием"),
    ComparePartial => ("Partial candidate", "Кандидат с неполным наблюдением"),
    CompareDifferentGroup => ("Incomparable: different ranking groups.", "Несопоставимо: разные группы рейтинга."),
    CompareMissing => ("Incomparable: missing or unavailable measurements.", "Несопоставимо: отсутствуют или недоступны измерения."),
    CompareLifespanCensored => ("Incomparable lifespan: right-censored candidate.", "Несопоставимая продолжительность жизни: есть цензурированный кандидат."),
    ComparePartialTotals => ("Incomparable totals: partial candidate is excluded.", "Несопоставимые итоги: кандидат с неполным наблюдением исключён."),
    CompareIncomparable => ("Incomparable", "Несопоставимо"),
    CompareNotLoaded => ("Candidate is not in loaded rows.", "Кандидат отсутствует среди загруженных строк."),

    // Death causes (protocol u8 codes match DeathCause declaration order).
    DeathMaintenanceUnpaid => ("Maintenance unpaid", "Не оплачено обслуживание"),
    DeathMembraneRuptured => ("Membrane ruptured", "Мембрана разорвана"),
    DeathDamageLimitExceeded => ("Damage limit exceeded", "Превышен предел повреждений"),
    DeathBiomassCollapsed => ("Biomass collapsed", "Биомасса разрушилась"),
    DeathEnvironmental => ("Environmental", "Воздействие среды"),
    DeathToxinDamage => ("Toxin damage", "Урон токсинами"),
    DeathUserCommand => ("User command", "Команда пользователя"),
    DeathUnknown => ("Unknown cause", "Неизвестная причина"),

    // Phenotype preview description.
    PreviewDefault => ("Default portrait (no valid PHN1 phenotype)", "Базовый портрет (нет валидного фенотипа PHN1)"),
    PreviewAriaPrefix => ("Phenotype preview", "Портрет фенотипа"),
    PreviewAltPrefix => ("Phenotype portrait", "Портрет фенотипа"),
    PreviewDefaultSentence => ("Default portrait because no valid PHN1 phenotype is attached.", "Базовый портрет, так как валидный фенотип PHN1 отсутствует."),
    PreviewPatternLabel => ("pattern", "узор"),
    PreviewPigmentLabel => ("pigment", "пигмент"),
    PreviewWallLabel => ("wall", "стенка"),
    PreviewWavinessLabel => ("waviness", "волнистость"),
    PreviewPaletteLabel => ("palette", "палитра"),
    PreviewThemeLabel => ("theme", "тема"),
    PreviewBackgroundDark => ("dark background", "тёмный фон"),
    PreviewBackgroundLight => ("light background", "светлый фон"),
    ShapeRound => ("Round", "Круглая"),
    ShapeWavy => ("Wavy", "Волнистая"),
    ShapeLobed => ("Lobed", "Лопастная"),
    ShapeRod => ("Rod", "Палочковидная"),
    ShapePolygon => ("Polygon", "Многоугольная"),
    PigmentNeutral => ("neutral", "нейтральный"),
    PigmentWarm => ("warm-dominant", "тёплый"),
    PigmentCool => ("cool-dominant", "холодный"),
    PigmentDark => ("low-luminance", "тёмный"),
    PatternSolid => ("solid", "сплошной"),
    PatternDiagonalHatch => ("diagonal hatch", "диагональная штриховка"),
    PatternStipple => ("stipple", "крапинки"),
    PatternCrossHatch => ("cross-hatch", "перекрёстная штриховка"),

    // Fitness metric labels.
    MetricLifespanTicks => ("Completed lifespan (ticks)", "Завершённая жизнь (тики)"),
    MetricSecondsQ16 => ("Completed lifespan (seconds, Q16.16)", "Завершённая жизнь (секунды, Q16.16)"),
    MetricEfficiencyQ16 => ("Energy efficiency (Q16.16)", "Энергоэффективность (Q16.16)"),
    MetricMatterEfficiencyQ16 => ("Matter efficiency (Q16.16)", "Эффективность материи (Q16.16)"),
    MetricEnergyPerChildRaw => ("Energy per child (raw)", "Энергия на потомка (сырое)"),
    MetricMatterPerChildRaw => ("Matter per child (raw)", "Материя на потомка (сырое)"),
    MetricEnergyRateQ16 => ("Energy rate (Q16.16/s)", "Поток энергии (Q16.16/с)"),
    MetricMatterRateQ16 => ("Matter rate (Q16.16/s)", "Поток материи (Q16.16/с)"),
    MetricReproductionQ16 => ("Offspring rate (Q16.16/s)", "Скорость размножения (Q16.16/с)"),
    MetricForagingQ16 => ("Foraging efficiency (Q16.16)", "Эффективность фуражировки (Q16.16)"),
    MetricDefenseQ16 => ("Defense efficiency (Q16.16)", "Эффективность защиты (Q16.16)"),
    MetricInnovationQ16 => ("Innovation rate (Q16.16/s)", "Скорость новаций (Q16.16/с)"),
    MetricAbsorptionSuccessQ16 => ("Absorption success (Q16.16)", "Успешность поглощения (Q16.16)"),
    MetricAttackSuccessQ16 => ("Attack success (Q16.16)", "Успешность атаки (Q16.16)"),
    MetricRepairSuccessQ16 => ("Repair success (Q16.16)", "Успешность ремонта (Q16.16)"),
    MetricTransferSuccessQ16 => ("Transfer success (Q16.16)", "Успешность переноса (Q16.16)"),
    MetricTotalsOffspring => ("Total offspring", "Всего потомства"),
    MetricTotalsActions => ("Total actions", "Всего действий"),
    MetricTotalsMutations => ("Total mutations", "Всего мутаций"),

    // Keyboard/help.
    KeyHint => ("Tab: sections · Arrows: navigate · Enter: activate · Space: compare · Esc: back/close", "Tab: разделы · Стрелки: навигация · Enter: выбрать · Пробел: сравнить · Esc: назад/закрыть"),
    FocusTabs => ("Tabs", "Вкладки"),
    FocusSearch => ("Search", "Поиск"),
    FocusFilters => ("Filters", "Фильтры"),
    FocusHeaders => ("Columns", "Столбцы"),
    FocusTable => ("Table", "Таблица"),
    FocusDetail => ("Details", "Детали"),
    FocusAreaAria => ("Keyboard focus area", "Область фокуса клавиатуры"),

    // Command/palette metadata.
    CommandTitle => ("Open Leaderboard / Hall of Fame", "Открыть рейтинг / Зал славы"),
    CommandDescription => ("Open the read-only snapshot-bound leaderboard with filters, candidate details and comparison.", "Открыть рейтинг только для чтения, привязанный к снимку, с фильтрами, деталями кандидатов и сравнением."),
}

/// Localized lookup by key.
pub const fn text(language: LeaderboardLanguage, key: LeaderboardTextKey) -> &'static str {
    key.text(language)
}

/// Tab label for a protocol ranking group.
pub const fn tab_label(language: LeaderboardLanguage, group: RankingGroup) -> &'static str {
    match group {
        RankingGroup::Cells => text(language, LeaderboardTextKey::TabCells),
        RankingGroup::Genomes => text(language, LeaderboardTextKey::TabGenomes),
        RankingGroup::Lineages => text(language, LeaderboardTextKey::TabLineages),
    }
}

/// Life filter label.
pub const fn life_label(language: LeaderboardLanguage, life: LifeFilter) -> &'static str {
    match life {
        LifeFilter::All => text(language, LeaderboardTextKey::LifeAll),
        LifeFilter::Alive => text(language, LeaderboardTextKey::LifeAlive),
        LifeFilter::Dead => text(language, LeaderboardTextKey::LifeDead),
    }
}

/// Death cause label for the permanent protocol code `1..=7`.
pub const fn death_cause_label(language: LeaderboardLanguage, code: u8) -> &'static str {
    match code {
        1 => text(language, LeaderboardTextKey::DeathMaintenanceUnpaid),
        2 => text(language, LeaderboardTextKey::DeathMembraneRuptured),
        3 => text(language, LeaderboardTextKey::DeathDamageLimitExceeded),
        4 => text(language, LeaderboardTextKey::DeathBiomassCollapsed),
        5 => text(language, LeaderboardTextKey::DeathEnvironmental),
        6 => text(language, LeaderboardTextKey::DeathToxinDamage),
        7 => text(language, LeaderboardTextKey::DeathUserCommand),
        _ => text(language, LeaderboardTextKey::DeathUnknown),
    }
}

/// Stable key/name for a death code (mirrors `DeathCause::name` order in
/// `vitagene-cell` without making this UI crate depend on the cell crate).
pub const fn death_cause_key(code: u8) -> &'static str {
    match code {
        1 => "maintenance_unpaid",
        2 => "membrane_ruptured",
        3 => "damage_limit_exceeded",
        4 => "biomass_collapsed",
        5 => "environmental",
        6 => "toxin_damage",
        7 => "user_command",
        _ => "unknown",
    }
}

/// Localized shape name used by preview alt text.
pub const fn shape_label(language: LeaderboardLanguage, shape_class: u8) -> &'static str {
    match shape_class {
        0 => text(language, LeaderboardTextKey::ShapeRound),
        1 => text(language, LeaderboardTextKey::ShapeWavy),
        2 => text(language, LeaderboardTextKey::ShapeLobed),
        3 => text(language, LeaderboardTextKey::ShapeRod),
        4 => text(language, LeaderboardTextKey::ShapePolygon),
        _ => text(language, LeaderboardTextKey::ShapeRound),
    }
}

/// Localized pigment-cast description.
pub const fn pigment_label(
    language: LeaderboardLanguage,
    cast: PreviewPigmentCast,
) -> &'static str {
    match cast {
        PreviewPigmentCast::Neutral => text(language, LeaderboardTextKey::PigmentNeutral),
        PreviewPigmentCast::Warm => text(language, LeaderboardTextKey::PigmentWarm),
        PreviewPigmentCast::Cool => text(language, LeaderboardTextKey::PigmentCool),
        PreviewPigmentCast::Dark => text(language, LeaderboardTextKey::PigmentDark),
    }
}

/// Localized non-colour pattern description.
pub const fn pattern_label(language: LeaderboardLanguage, pattern: PreviewPattern) -> &'static str {
    match pattern {
        PreviewPattern::Solid => text(language, LeaderboardTextKey::PatternSolid),
        PreviewPattern::DiagonalHatch => text(language, LeaderboardTextKey::PatternDiagonalHatch),
        PreviewPattern::Stipple => text(language, LeaderboardTextKey::PatternStipple),
        PreviewPattern::CrossHatch => text(language, LeaderboardTextKey::PatternCrossHatch),
    }
}

/// Localized metric label for a protocol `FitnessMetricsV1` field or one of
/// the scorecard total rows (`totals.offspring`, `totals.actions`,
/// `totals.mutations`).
pub const fn metric_label(language: LeaderboardLanguage, key: &str) -> &'static str {
    match key.as_bytes() {
        b"lifespan_ticks" => text(language, LeaderboardTextKey::MetricLifespanTicks),
        b"seconds_q16" => text(language, LeaderboardTextKey::MetricSecondsQ16),
        b"efficiency_q16" => text(language, LeaderboardTextKey::MetricEfficiencyQ16),
        b"matter_efficiency_q16" => text(language, LeaderboardTextKey::MetricMatterEfficiencyQ16),
        b"energy_per_child_raw" => text(language, LeaderboardTextKey::MetricEnergyPerChildRaw),
        b"matter_per_child_raw" => text(language, LeaderboardTextKey::MetricMatterPerChildRaw),
        b"energy_rate_q16" => text(language, LeaderboardTextKey::MetricEnergyRateQ16),
        b"matter_rate_q16" => text(language, LeaderboardTextKey::MetricMatterRateQ16),
        b"reproduction_q16" => text(language, LeaderboardTextKey::MetricReproductionQ16),
        b"foraging_q16" => text(language, LeaderboardTextKey::MetricForagingQ16),
        b"defense_q16" => text(language, LeaderboardTextKey::MetricDefenseQ16),
        b"innovation_q16" => text(language, LeaderboardTextKey::MetricInnovationQ16),
        b"absorption_success_q16" => text(language, LeaderboardTextKey::MetricAbsorptionSuccessQ16),
        b"attack_success_q16" => text(language, LeaderboardTextKey::MetricAttackSuccessQ16),
        b"repair_success_q16" => text(language, LeaderboardTextKey::MetricRepairSuccessQ16),
        b"transfer_success_q16" => text(language, LeaderboardTextKey::MetricTransferSuccessQ16),
        b"totals.offspring" => text(language, LeaderboardTextKey::MetricTotalsOffspring),
        b"totals.actions" => text(language, LeaderboardTextKey::MetricTotalsActions),
        b"totals.mutations" => text(language, LeaderboardTextKey::MetricTotalsMutations),
        _ => text(language, LeaderboardTextKey::Unavailable),
    }
}

/// Protocol ranking metric label.
pub const fn ranking_metric_label(
    language: LeaderboardLanguage,
    metric: RankingMetric,
) -> &'static str {
    match metric {
        RankingMetric::Longevity => text(language, LeaderboardTextKey::MetricLifespanTicks),
        RankingMetric::Efficiency => text(language, LeaderboardTextKey::MetricEfficiencyQ16),
        RankingMetric::Reproduction => text(language, LeaderboardTextKey::MetricReproductionQ16),
        RankingMetric::Foraging => text(language, LeaderboardTextKey::MetricForagingQ16),
        RankingMetric::Defense => text(language, LeaderboardTextKey::MetricDefenseQ16),
        RankingMetric::Innovation => text(language, LeaderboardTextKey::MetricInnovationQ16),
        RankingMetric::EnergyRate => text(language, LeaderboardTextKey::MetricEnergyRateQ16),
        RankingMetric::MatterRate => text(language, LeaderboardTextKey::MetricMatterRateQ16),
        RankingMetric::Offspring => text(language, LeaderboardTextKey::MetricTotalsOffspring),
        RankingMetric::Actions => text(language, LeaderboardTextKey::MetricTotalsActions),
        RankingMetric::Mutations => text(language, LeaderboardTextKey::MetricTotalsMutations),
        RankingMetric::MatterEfficiency => {
            text(language, LeaderboardTextKey::MetricMatterEfficiencyQ16)
        }
        RankingMetric::Age => text(language, LeaderboardTextKey::AgeTicks),
    }
}

/// Convert a wire `VisualPhenotypeV1` into the render crate's visual value.
pub fn phenotype_visual_from_dto(visual: &VisualPhenotypeV1) -> PhenotypeVisual {
    PhenotypeVisual::from_parts(
        visual.palette_version,
        visual.rgb8,
        visual.wall_thickness_q16,
        visual.wall_waviness_q16,
        visual.shape_class,
        visual.shape_param_q16,
        Some(visual.phenotype_digest),
    )
}

/// Localized accessible preview description matching the raster's actual
/// sanitized fields (same data as `vitagene-render::describe_preview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalizedPreviewDescription {
    /// Accessible short label (`Role::Image` aria-label).
    pub aria_label: String,
    /// Longer alt text with non-colour shape/pattern/theme details.
    pub alt_text: String,
    /// Visible non-colour shape glyph + localized name.
    pub caption: String,
}

/// Build a localized accessible description for a preview portrait.
pub fn describe_preview_localized(
    language: LeaderboardLanguage,
    visual: Option<&PhenotypeVisual>,
    size_px: u16,
    theme: PreviewTheme,
) -> LocalizedPreviewDescription {
    let description = describe_preview(visual, size_px, theme);
    let sanitized = sanitize_preview_visual(visual);
    let shape = shape_label(language, sanitized.shape_class);
    let pigment = pigment_label(language, description.pigment_cast);
    let pattern = pattern_label(language, description.pattern);
    let theme_label = match description.theme {
        PreviewTheme::Dark => text(language, LeaderboardTextKey::PreviewBackgroundDark),
        PreviewTheme::Light => text(language, LeaderboardTextKey::PreviewBackgroundLight),
    };
    let default_sentence = if visual.is_none() {
        Some(text(language, LeaderboardTextKey::PreviewDefaultSentence))
    } else {
        None
    };

    let (aria_label, alt_text) = match language {
        LeaderboardLanguage::En => {
            let mut aria = format!(
                "{}: {} ({}) shape, {} {}{}, {} {}, {} {}%, {} {}%, {} v{}, {} {}, {} px",
                text(language, LeaderboardTextKey::PreviewAriaPrefix),
                shape,
                description.shape_glyph,
                text(language, LeaderboardTextKey::PreviewPigmentLabel),
                pigment,
                format_args!(" {}", description.color_hex),
                text(language, LeaderboardTextKey::PreviewPatternLabel),
                pattern,
                text(language, LeaderboardTextKey::PreviewWallLabel),
                description.wall_thickness_percent,
                text(language, LeaderboardTextKey::PreviewWavinessLabel),
                description.wall_waviness_percent,
                text(language, LeaderboardTextKey::PreviewPaletteLabel),
                description.palette_version,
                text(language, LeaderboardTextKey::PreviewThemeLabel),
                theme_label,
                description.size_px,
            );
            let mut alt = format!(
                "{}: {} cell with {} {} pattern, {} {}% thickness, {} {}% waviness, {}{} colour, on {}.",
                text(language, LeaderboardTextKey::PreviewAltPrefix),
                shape,
                pigment,
                pattern,
                text(language, LeaderboardTextKey::PreviewWallLabel),
                description.wall_thickness_percent,
                text(language, LeaderboardTextKey::PreviewWavinessLabel),
                description.wall_waviness_percent,
                text(language, LeaderboardTextKey::PreviewPatternLabel),
                format_args!(" {}", description.color_hex),
                theme_label,
            );
            if let Some(sentence) = default_sentence {
                aria = format!("{sentence} {aria}");
                alt = format!("{sentence} {alt}");
            }
            (aria, alt)
        }
        LeaderboardLanguage::Ru => {
            let mut aria = format!(
                "{}: {} ({}), {} {}{}, {} {}, {} {}%, {} {}%, {} v{}, {} {}, {} px",
                text(language, LeaderboardTextKey::PreviewAriaPrefix),
                shape,
                description.shape_glyph,
                text(language, LeaderboardTextKey::PreviewPigmentLabel),
                pigment,
                format_args!(" {}", description.color_hex),
                text(language, LeaderboardTextKey::PreviewPatternLabel),
                pattern,
                text(language, LeaderboardTextKey::PreviewWallLabel),
                description.wall_thickness_percent,
                text(language, LeaderboardTextKey::PreviewWavinessLabel),
                description.wall_waviness_percent,
                text(language, LeaderboardTextKey::PreviewPaletteLabel),
                description.palette_version,
                text(language, LeaderboardTextKey::PreviewThemeLabel),
                theme_label,
                description.size_px,
            );
            let mut alt = format!(
                "{}: клетка «{}» с узором «{}», {} {}% толщины, {} {}% волнистости, цвет {}, {}.",
                text(language, LeaderboardTextKey::PreviewAltPrefix),
                shape,
                pattern,
                text(language, LeaderboardTextKey::PreviewWallLabel),
                description.wall_thickness_percent,
                text(language, LeaderboardTextKey::PreviewWavinessLabel),
                description.wall_waviness_percent,
                description.color_hex,
                theme_label,
            );
            if let Some(sentence) = default_sentence {
                aria = format!("{sentence} {aria}");
                alt = format!("{sentence} {alt}");
            }
            (aria, alt)
        }
    };

    LocalizedPreviewDescription {
        aria_label,
        alt_text,
        caption: format!("{} {}", description.shape_glyph, shape),
    }
}

/// Canonical column unit kind for localized display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitKind {
    /// Raw simulation units.
    Raw,
    /// Whole event/record count.
    Count,
    /// Base simulation ticks.
    Ticks,
    /// Seconds (Q16.16 value rendered as seconds).
    Seconds,
    /// Dimensionless Q16.16 ratio.
    Ratio,
    /// Raw energy/matter per second.
    RawPerSecond,
    /// Count-like rate per second.
    PerSecond,
    /// Raw units per offspring.
    RawPerChild,
}

impl UnitKind {
    /// Localized unit label.
    pub const fn label(self, language: LeaderboardLanguage) -> &'static str {
        match self {
            Self::Raw => text(language, LeaderboardTextKey::UnitRaw),
            Self::Count => text(language, LeaderboardTextKey::UnitCount),
            Self::Ticks => text(language, LeaderboardTextKey::UnitTicks),
            Self::Seconds => text(language, LeaderboardTextKey::UnitSeconds),
            Self::Ratio => text(language, LeaderboardTextKey::UnitRatio),
            Self::RawPerSecond => text(language, LeaderboardTextKey::UnitRawPerSecond),
            Self::PerSecond => text(language, LeaderboardTextKey::UnitPerSecond),
            Self::RawPerChild => text(language, LeaderboardTextKey::UnitRawPerChild),
        }
    }
}

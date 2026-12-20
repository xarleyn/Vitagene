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
    EvictedNotice => ("They are no longer in the saved sample.", "Эти записи больше не входят в сохранённую выборку."),
    LoadedLabel => ("Loaded", "Загружено"),
    OfLabel => ("of", "из"),
    RowsLabel => ("rows", "строк"),
    PagesLabel => ("Pages", "Страниц"),
    LoadMore => ("Load more", "Загрузить ещё"),
    NoMorePages => ("All matching rows loaded", "Все подходящие строки загружены"),
    Snapshot => ("Snapshot", "Снимок"),
    Tick => ("tick", "тик"),
    Revision => ("revision", "ревизия"),
    Epoch => ("epoch", "эпоха"),
    SnapshotModeLive => ("Auto-refresh on", "Автообновление вкл."),
    SnapshotModeFrozen => ("Auto-refresh off", "Автообновление выкл."),
    FreezeAction => ("Pause auto-refresh", "Остановить автообновление"),
    LiveAction => ("Resume auto-refresh", "Включить автообновление"),
    LiveHint => ("The table follows the latest snapshot. Click to keep the current results.", "Таблица обновляется по новым снимкам мира. Нажмите, чтобы зафиксировать текущие результаты."),
    FrozenHint => ("The table stays on one snapshot. Click to resume automatic updates.", "Таблица показывает один снимок мира. Нажмите, чтобы снова получать обновления."),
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
    LifespanShort => ("Lifespan", "Срок жизни"),
    PodiumLifespan => ("Life", "Жизнь"),
    PodiumOffspring => ("Offspring", "Потомки"),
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
    UnitRaw => ("base units", "учётные ед."),
    UnitCount => ("count", "шт."),
    UnitRawPerSecond => ("base units/s", "учётные ед./с"),
    UnitPerSecond => ("1/s", "1/с"),
    UnitRawPerChild => ("base units/offspring", "учётные ед./потомка"),
    UnitEnergyPerChild => ("E/65536 per offspring", "E/65536 на потомка"),
    UnitMatterPerChild => ("q/65536 per offspring", "q/65536 на потомка"),
    UnitEnergyRate => ("E/65536 per s", "E/65536 в секунду"),
    UnitMatterRate => ("q/65536 per s", "q/65536 в секунду"),
    UnitDamage => ("damage/65536", "урон/65536"),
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
    RawColumn => ("Stored integer", "Целое число"),
    Q16Column => ("Format", "Формат"),
    FixedPointHint => ("For Q16.16 and Q48.16, divide the stored integer by 65,536. Hover over the four-place decimal for its exact value.", "Для Q16.16 и Q48.16 делите целое число на 65 536. В таблице видны четыре дробных знака. Наведите курсор на значение, чтобы увидеть все разряды."),
    CounterUnitsHint => ("65,536 counter increments equal 1 E of energy, 1 q of matter or 1 damage point. For energy, 256 increments equal 1 u.", "65 536 делений счётчика соответствуют 1 E энергии, 1 q вещества или 1 единице урона. Для энергии 256 делений равны 1 u."),
    ValueColumn => ("Value", "Значение"),
    UnitsColumn => ("Units", "Единицы"),
    EfficiencyBreakdown => ("Efficiency breakdown", "Разбор эффективности"),
    EnergyEfficiency => ("Energy efficiency", "Эффективность энергии"),
    FormulaUseful => ("useful / (external + chemical)", "полезная / (внешняя + химическая)"),
    UsefulRaw => ("Useful energy from reactions", "Полезная энергия реакций"),
    ExternalRaw => ("External energy input", "Энергия из среды"),
    ChemicalRaw => ("Chemical energy consumed", "Расход химической энергии"),
    ConsumedRaw => ("External and chemical energy", "Внешняя и химическая энергия"),
    MatterEfficiency => ("Matter efficiency", "Эффективность материи"),
    FormulaMatter => ("biomass and membrane formed / matter converted", "прирост биомассы и мембраны / переработанное вещество"),
    BuiltRaw => ("Biomass and membrane formed", "Создано биомассы и мембраны"),
    ConvertedRaw => ("Matter converted", "Переработано вещества"),
    SpentRaw => ("Total energy spent", "Всего затрачено энергии"),
    SpentBreakdown => ("Energy expenditure", "На что ушла энергия"),
    SpendingCategory => ("Expense", "Статья расходов"),
    SpendingAmount => ("Energy, E/65536", "Энергия, E/65536"),
    Share => ("Share", "Доля"),
    CounterOffspring => ("Offspring born", "Родилось потомков"),
    CounterMutations => ("Offspring with mutations", "Потомки с мутациями"),
    CounterExchanges => ("Genetic exchanges", "Обмены генетическим материалом"),
    CounterIntegrations => ("Donor gene integrations", "Встраивания донорских генов"),
    CounterPreyEnergy => ("Energy gained from prey", "Энергия от добычи"),
    CounterLostEnergy => ("Energy lost", "Потери энергии"),
    CounterVm => ("GeneVM execution", "Исполнение генома в GeneVM"),
    CounterMaintenance => ("Basic maintenance", "Поддержание жизни"),
    CounterMovement => ("Movement and rotation", "Движение и повороты"),
    CounterActionsCost => ("Other actions", "Прочие действия"),
    CounterBondsCost => ("Bond formation and upkeep", "Создание и поддержание связей"),
    CounterRepairCost => ("Cell and wall repair", "Ремонт клетки и стенки"),
    CounterReinforce => ("Membrane reinforcement", "Усиление мембраны"),
    CounterDivision => ("Genome copying and division", "Копирование генома и деление"),
    CounterEnvelope => ("Cell envelope and pigments", "Оболочка и пигменты"),
    CounterMetabolism => ("Metabolic reactions", "Обмен веществ"),
    CounterAbsorbed => ("Matter absorbed", "Поглощено вещества"),
    CounterTransferred => ("Matter sent through bonds", "Передано вещества по связям"),
    CounterReceived => ("Matter received through bonds", "Получено вещества по связям"),
    CounterLostMatter => ("Matter lost", "Потери вещества"),
    CounterActions => ("Action requests", "Заявки на действия"),
    CounterReactions => ("Completed reactions", "Завершённые реакции"),
    CounterAbsorbAttempts => ("Absorption attempts", "Попытки поглощения"),
    CounterAbsorptions => ("Successful absorptions", "Успешные поглощения"),
    CounterAttackAttempts => ("Attack attempts", "Попытки атаки"),
    CounterAttacks => ("Successful attacks", "Успешные атаки"),
    CounterRepairAttempts => ("Repair attempts", "Попытки ремонта"),
    CounterRepairs => ("Completed repairs", "Выполнено ремонтов"),
    CounterTransferAttempts => ("Transfer attempts", "Попытки передачи вещества"),
    CounterTransfers => ("Successful transfers", "Успешные передачи вещества"),
    CounterSignals => ("Signals sent", "Отправлено сигналов"),
    CounterBonds => ("Bonds formed", "Создано связей"),
    CounterDamageDealt => ("Damage dealt", "Нанесённый урон"),
    CounterDamageTaken => ("Damage taken", "Полученный урон"),
    CounterHealed => ("Damage repaired", "Устранённый урон"),
    CounterMitigated => ("Damage prevented", "Предотвращённый урон"),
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
    MetricSecondsQ16 => ("Completed lifespan (seconds)", "Завершённая жизнь (с)"),
    MetricEfficiencyQ16 => ("Energy efficiency", "Энергоэффективность"),
    MetricMatterEfficiencyQ16 => ("Matter efficiency", "Эффективность вещества"),
    MetricEnergyPerChildRaw => ("Energy spent per offspring", "Затраты энергии на потомка"),
    MetricMatterPerChildRaw => ("Matter converted per offspring", "Переработано вещества на потомка"),
    MetricEnergyRateQ16 => ("Energy rate", "Поступление энергии"),
    MetricMatterRateQ16 => ("Matter rate", "Прирост вещества"),
    MetricReproductionQ16 => ("Offspring rate", "Скорость размножения"),
    MetricForagingQ16 => ("Foraging efficiency", "Эффективность кормления"),
    MetricDefenseQ16 => ("Defense efficiency", "Эффективность защиты"),
    MetricInnovationQ16 => ("Innovation rate", "Скорость новаций"),
    MetricAbsorptionSuccessQ16 => ("Absorption success", "Успешность поглощения"),
    MetricAttackSuccessQ16 => ("Attack success", "Успешность атаки"),
    MetricRepairSuccessQ16 => ("Repair success", "Успешность ремонта"),
    MetricTransferSuccessQ16 => ("Transfer success", "Успешность переноса"),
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

/// Accounting increments from ADR-0009. Values stay in their original units
/// so decimal rendering never causes small positive counters to read zero.
pub(crate) const ENERGY_INCREMENT: &str = "E/65536";
pub(crate) const MATTER_INCREMENT: &str = "q/65536";

/// Display name and accounting unit of a lifetime counter. Keep the protocol
/// field as a lookup key and in tooltips, never as the visible fallback.
pub fn counter_labels(language: LeaderboardLanguage, field: &str) -> (&'static str, &'static str) {
    use LeaderboardTextKey as Key;
    let count = text(language, Key::UnitCount);
    let damage = text(language, Key::UnitDamage);
    let (key, unit) = match field {
        "offspring" => (Key::CounterOffspring, count),
        "mutations" => (Key::CounterMutations, count),
        "hgt_exchanges" => (Key::CounterExchanges, count),
        "hgt_integrations" => (Key::CounterIntegrations, count),
        "external_raw" => (Key::ExternalRaw, ENERGY_INCREMENT),
        "chemical_raw" => (Key::ChemicalRaw, ENERGY_INCREMENT),
        "useful_raw" => (Key::UsefulRaw, ENERGY_INCREMENT),
        "prey_energy_raw" => (Key::CounterPreyEnergy, ENERGY_INCREMENT),
        "energy_lost_raw" => (Key::CounterLostEnergy, ENERGY_INCREMENT),
        "vm_raw" => (Key::CounterVm, ENERGY_INCREMENT),
        "maintenance_raw" => (Key::CounterMaintenance, ENERGY_INCREMENT),
        "movement_raw" => (Key::CounterMovement, ENERGY_INCREMENT),
        "actions_raw" => (Key::CounterActionsCost, ENERGY_INCREMENT),
        "bonds_raw" => (Key::CounterBondsCost, ENERGY_INCREMENT),
        "repair_raw" => (Key::CounterRepairCost, ENERGY_INCREMENT),
        "reinforce_raw" => (Key::CounterReinforce, ENERGY_INCREMENT),
        "division_raw" => (Key::CounterDivision, ENERGY_INCREMENT),
        "envelope_raw" => (Key::CounterEnvelope, ENERGY_INCREMENT),
        "metabolism_raw" => (Key::CounterMetabolism, ENERGY_INCREMENT),
        "absorbed_raw" => (Key::CounterAbsorbed, MATTER_INCREMENT),
        "converted_raw" => (Key::ConvertedRaw, MATTER_INCREMENT),
        "built_raw" => (Key::BuiltRaw, MATTER_INCREMENT),
        "transferred_raw" => (Key::CounterTransferred, MATTER_INCREMENT),
        "received_raw" => (Key::CounterReceived, MATTER_INCREMENT),
        "lost_raw" => (Key::CounterLostMatter, MATTER_INCREMENT),
        "actions" => (Key::CounterActions, count),
        "reactions" => (Key::CounterReactions, count),
        "absorb_attempts" => (Key::CounterAbsorbAttempts, count),
        "absorptions" => (Key::CounterAbsorptions, count),
        "attack_attempts" => (Key::CounterAttackAttempts, count),
        "attacks" => (Key::CounterAttacks, count),
        "repair_attempts" => (Key::CounterRepairAttempts, count),
        "repairs" => (Key::CounterRepairs, count),
        "transfer_attempts" => (Key::CounterTransferAttempts, count),
        "transfers" => (Key::CounterTransfers, count),
        "signals" => (Key::CounterSignals, count),
        "bonds" => (Key::CounterBonds, count),
        "damage_dealt_raw" => (Key::CounterDamageDealt, damage),
        "damage_taken_raw" => (Key::CounterDamageTaken, damage),
        "healed_raw" => (Key::CounterHealed, damage),
        "mitigated_raw" => (Key::CounterMitigated, damage),
        _ => (Key::Unavailable, "—"),
    };
    (text(language, key), unit)
}

/// Flow units describe the decoded decimal. The separate format column
/// describes the additional 16 fractional bits in the protocol integer.
pub fn metric_unit_label(
    language: LeaderboardLanguage,
    field: &str,
    unit: UnitKind,
) -> &'static str {
    match field {
        "energy_per_child_raw" => text(language, LeaderboardTextKey::UnitEnergyPerChild),
        "matter_per_child_raw" => text(language, LeaderboardTextKey::UnitMatterPerChild),
        "energy_rate_q16" => text(language, LeaderboardTextKey::UnitEnergyRate),
        "matter_rate_q16" => text(language, LeaderboardTextKey::UnitMatterRate),
        _ => unit.label(language),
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

pub(super) const RU_8: &[(&str, &str)] = &[
    // VIT-115: scenario catalog, real launch and capability-driven policy.
    (
        "wizard.launch_ready",
        "Новый локальный SimHost можно запустить из валидированного файла сценария и черновика WorldConfig.",
    ),
    (
        "wizard.launch_hint",
        "Запускает новый локальный SimHost из валидированного сценария + черновика в состоянии Paused на новом world_epoch. Текущая сессия остаётся нетронутой до готовности нового хоста.",
    ),
    (
        "wizard.review_required",
        "Перейдите к шагу «Проверка» перед запуском.",
    ),
    (
        "wizard.scenario_available",
        "Сценарий загружен и валидирован через asset resolver",
    ),
    ("wizard.scenario_unavailable", "Сценарий недоступен"),
    (
        "wizard.launch_summary_title",
        "РЕАЛЬНЫЙ ЛОКАЛЬНЫЙ ЗАПУСК · СТАРТ PAUSED",
    ),
    (
        "wizard.launch_summary_body",
        "Подтверждение создаёт новую сессию/SimHost из файла сценария + черновика. Живой мир не мутируется, wire v1 не меняется, а selection, подписки, трассы и breakpoints сбрасываются только после старта нового хоста.",
    ),
    ("wizard.launching", "Фоновый запуск нового мира…"),
    ("wizard.launched", "Новый мир запущен (Paused)."),
    ("wizard.launch_failed", "Запуск мира не удался"),
    (
        "scenario.s4_predation_detritus.desc",
        "S4 короткий экологический сценарий: G0 жертвы + G2 детритофаг + G10 охотник на явных позициях; цепь хищничество/детрит без скрытых дотаций.",
    ),
    (
        "scenario.s5_parasitism_transfer.desc",
        "S5 короткий экологический сценарий: G0 хозяин + G13 риф на решётке; перенос/паразитизм без скрытых дотаций.",
    ),
    (
        "scenario.s6_mutualism_crossfeeding.desc",
        "S6 короткий экологический сценарий: G0 фототроф + G8 рециклер через абиотическое разложение и пищеварение.",
    ),
    (
        "scenario.s7_toxin_inhibition.desc",
        "S7 короткий экологический сценарий: G0 чувствительные клетки + G5 ремонтники в детерминированных пятнах токсинов.",
    ),
    (
        "scenario.s8_seasonal_closed_cycle.desc",
        "S8 короткий экологический сценарий: замкнутое сообщество G0+G2+G8 с циклами света/температуры и абиотическим разложением.",
    ),
    (
        "scenario.s9_family_predation.desc",
        "S9 · Охотники щадят клетки со своим маркером и атакуют чужих соседей.",
    ),
    (
        "scenario.s10_swarm_cohesion.desc",
        "S10 · Клетки роя ищут родственных соседей и образуют с ними связи.",
    ),
    (
        "scenario.s11_green_beard.desc",
        "S11 · Подражатель использует общий маркер, чтобы приблизиться к другим охотникам.",
    ),
    (
        "scenario.desktop_living.desc",
        "Лагуна 256×256. 64 клетки в центре, охота, переработка остатков, смена дня и ночи.",
    ),
    ("scenario.desktop_living.title", "Лагуна"),
    ("scenario.open_lagoon.title", "Большая Лагуна"),
    ("scenario.tidal_archipelago.title", "Приливный архипелаг"),
    ("scenario.living_straits.title", "Живые проливы"),
    ("scenario.reef_contact.title", "Касание рифа"),
    ("scenario.toxin_bloom.title", "Токсинотрофы в проливах"),
    (
        "scenario.toxin_bloom.desc",
        "Клетки получают энергию из яда и детрита. В чистой воде токсинотрофы дремлют до следующего выброса.",
    ),
    (
        "scenario.reef_contact.desc",
        "Четыре разведчика плывут на восток. Следи за первым касанием скалы. Геном разворачивает клетку по сигналу от той стороны, где она встретила преграду.",
    ),
    (
        "scenario.living_straits.desc",
        "Рифы преграждают путь, вода меняет направление, а кормовые зоны смещаются по сезонам. Следопыт запоминает путь к добыче и подаёт сигнал Попутчику.",
    ),
    ("straits.map", "Рифы и течения"),
    ("straits.feeding", "Питание и сигналы"),
    ("straits.drift", "Перенос питания"),
    (
        "straits.reefs",
        "Светлая кромка обозначает риф. Бирюзовые стрелки показывают течение. Включите слой питания, чтобы найти кормовые зоны.",
    ),
    ("season.growth", "Рост"),
    ("season.abundance", "Изобилие"),
    ("season.turbidity", "Помутнение"),
    ("season.lull", "Затишье"),
    ("season.progress", "{} · такт {} из {}"),
    ("season.plume", "Останки → яд за такт по миру"),
    ("season.layers", "На карте только свет и яд"),
    (
        "scenario.tidal_archipelago.desc",
        "Четыре отмели в мире 768 × 768. Пятна света движутся, запасы еды истощаются. В сезон помутнения часть останков превращается в яд. Успеют ли чистильщики?",
    ),
    ("scenario.guarded_lagoon.title", "Чернильная Лагуна"),
    ("scenario.filter_bay.title", "Лазурная Бухта"),
    ("scenario.filter_garden.title", "Сад Чистильщиков"),
    (
        "scenario.filter_garden.desc",
        "У восьми пар Ковра и Чистильщика мало кислорода. Днём Ковёр выделяет его, а Чистильщик расходует на очистку воды. К двум парам подплывают Иглы.",
    ),
    ("scenario.sunlit_refuge.title", "Солнечная заводь"),
    (
        "scenario.sunlit_refuge.desc",
        "Чернила мешают Спорам прорасти. Свет и Чистильщики расходуют кислород, очищая воду. Найдите проснувшиеся Споры и посмотрите, как Парусники уходят от Игл.",
    ),
    (
        "scenario.filter_bay.desc",
        "Два косяка попали в ядовитые пятна. Стражи укрепляют оболочку, Чистильщики тратят кислород на очистку воды. Включите слой «Токсины» и нажмите «Очистка» в режиме «Активность».",
    ),
    (
        "scenario.guarded_lagoon.desc",
        "Парусники и Сборщики делают рывок вбок. Часть Парусников выпускает токсин, который задевает и своих. В «Активности» нажмите «Выброс» или «Защита», чтобы найти их.",
    ),
    ("scenario.breathing_lagoon.title", "Дышащая Лагуна"),
    ("scenario.solar_corona.title", "Солнечная корона"),
    ("scenario.living_corona.title", "Живая корона"),
    ("scenario.mending_corona.title", "Регенерация короны"),
    ("scenario.pulse_corona.title", "Пульс короны"),
    (
        "scenario.pulse_corona.desc",
        "Кровообращение по связям. Клетки запрашивают энергию и материалы, соседи доставляют их по цепочке. В «Активности» нажмите «Передача».",
    ),
    (
        "scenario.mending_corona.desc",
        "Клетки стягивают края раны и передают биомассу и материал мембраны по связям. В «Активности» следите за разрывами и заменами.",
    ),
    (
        "scenario.living_corona.desc",
        "Клетки делят защиту, предупреждают об атаке и выращивают замену на месте потери. Включите «Активность» и следите за тревогой.",
    ),
    (
        "scenario.solar_corona.desc",
        "25 клеток с одним геномом. Днём ядро копит топливо, ночью делится им. На краю охотники кусают чужаков, соседи подбирают останки. Включите «Активность», чтобы увидеть обмен.",
    ),
    (
        "scenario.breathing_lagoon.desc",
        "Днём заросли кормят соседей и выделяют кислород. Ночью за последний кислород в бухте борются едоки и Сборщики.",
    ),
    ("lab.library.g23_meadow", "Ковёр"),
    ("lab.library.g24_bough", "Ветвь"),
    ("lab.library.g25_grazer", "Щипач"),
    ("lab.library.sail_guard", "Парусник в паре"),
    ("lab.library.skimmer_guard", "Вёрткий Сборщик"),
    ("lab.library.ink_sail", "Чернильный Парусник"),
    ("lab.library.mantle", "Страж"),
    ("lab.library.filter", "Чистильщик"),
    ("lab.library.alert_sail", "Дозорный Парусник"),
    ("lab.library.armored_filter", "Бронированный Чистильщик"),
    ("lab.library.toxin_bloom", "Токсинотроф"),
    ("lab.library.dawn_spore", "Рассветная Спора"),
    ("wizard.workshop", "Редактор миров"),
    ("wizard.library", "Мои сценарии"),
    ("lab.library.night_keeper", "Ночник"),
    ("lab.library.night_blind", "Слепец"),
    ("lab.library.resting_fin", "Тихий плавник"),
    ("lab.library.restless_fin", "Непоседа"),
    ("lab.library.patcher", "Латальщик"),
    ("lab.library.brittle", "Хрупкий"),
    ("lab.library.reclaim_sail", "Бережливый Парусник"),
    ("lab.library.g26_corona", "Солнечная корона"),
    ("lab.library.g27_mantle", "Живая корона"),
    ("lab.library.g28_suture", "Регенерация короны"),
    ("lab.library.g29_pulse", "Пульс короны"),
    ("lab.library.reef_scout", "Разведчик рифов · правила 10"),
    ("lab.library.pathfinder", "Следопыт"),
    ("lab.library.wake_follower", "Попутчик"),
    (
        "scenario.open_lagoon.desc",
        "512×512. Четыре группы по 32 клетки. Охотники отдыхают до голода и обходят родню. Парусники образуют колонии, Сборщики доедают остатки.",
    ),
    (
        "tool.ecosystem_mechanics",
        "Экосистемный режим / трофические механики",
    ),
    (
        "unavailable.capabilities",
        "Недоступно: ответ GetCapabilities от подключённого хоста отсутствует или невалиден.",
    ),
    (
        "unavailable.trace_capability",
        "Недоступно: GetCapabilities сообщает, что хост не поддерживает трассу или breakpoints.",
    ),
    (
        "unavailable.v2_host",
        "Недоступно: этот источник не реализует v2-интервенции/запросы.",
    ),
    (
        "unavailable.scenario_launch",
        "Недоступно: в каталоге нет валидированного сценария для локального запуска.",
    ),
    (
        "unavailable.mode_policy",
        "Недоступно: политика активного игрового режима не разрешает этот инструмент.",
    ),
    (
        "palette.action.edit_environment",
        "Изменить среду в Interventions…",
    ),
    (
        "palette.action.inject_genome",
        "Внедрить геном через Genome Lab или Interventions…",
    ),
    (
        "palette.action.save_checkpoint",
        "Сохранить checkpoint / создать ветку…",
    ),
    (
        "palette.action.apply_genome",
        "Применить черновик генома в Genome Lab…",
    ),
    (
        "palette.action.analytics",
        "Открыть аналитику / линию происхождения…",
    ),
    // VIT-142: Leaderboard / Hall of Fame overlay and candidate actions.
    ("leaderboard.title", "РЕЙТИНГ · ЗАЛ СЛАВЫ"),
    (
        "leaderboard.subtitle",
        "Рейтинг карьер клеток, геномов и линий только для чтения по снимку",
    ),
    (
        "leaderboard.hint",
        "Tab и стрелки остаются внутри панели · Enter открывает детали · Esc закрывает",
    ),
    (
        "leaderboard.unexpected_reply",
        "Неожиданный ответ запроса рейтинга",
    ),
    (
        "leaderboard.query_error",
        "Запрос рейтинга не выполнен ({}): {}",
    ),
    (
        "leaderboard.notice.follow_unavailable",
        "◇ Клетки #{} нет в текущем кадре; следование не включено.",
    ),
    (
        "leaderboard.notice.timeline_cell_missing",
        "◇ Открыт Timeline; клетки #{} нет в текущем кадре.",
    ),
    (
        "leaderboard.notice.lineage_missing",
        "◇ Открыт World Browser; линии #{} нет на загруженной странице линии.",
    ),
    (
        "palette.action.open_leaderboard",
        "Открыть рейтинг / Зал славы",
    ),
    (
        "palette.action.open_leaderboard_detail",
        "Клетки, геномы и линии в рейтинге по сохранённым карьерным записям снимка",
    ),
    (
        "help.shortcut.leaderboard",
        "Открыть или закрыть рейтинг / Зал славы",
    ),
];

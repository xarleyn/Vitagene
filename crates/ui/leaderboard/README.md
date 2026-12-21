# vitagene-ui-leaderboard

**Слой:** L5 (GPUI presentation) · **Статус:** standalone Leaderboard / Hall of Fame
UI + headless controller (VIT-142), интегрирован в `apps/desktop`

Отдельный `vitagene-ui-*` крейт для рейтинга клеток, геномов и линий поверх
snapshot-bound DTO `vitagene-protocol` v2.2 (VIT-138/139/140) и портретов
`vitagene-render`/`vitagene-ui-phenotype` (VIT-141). Крейт read-only: не
обращается к симуляции, не меняет мир, RNG или `state_hash`, не зависит от
`apps/desktop` и `crates/vitagene-ui-editor`. Интеграция в `apps/desktop`
выполнена через типизированный публичный API (см. «Интеграция в desktop»);
`crates/vitagene-ui-editor/**` не изменялся.

## Публичный API

- **`LeaderboardModel`** — headless-контроллер:
  - вкладки `RankingGroup::{Cells, Genomes, Lineages}` (все три группы
    поддержаны протокольным `GetGenomeLeaderboard`; если хост вернёт
    `Unavailable`, UI покажет честное `Unavailable`, данные не выдумываются);
  - фильтры `LifeFilter::{All, Alive, Dead}`, окно `[from_tick, to_tick]`,
    `genome`, `lineage`, `min_age`, `min_observations`, локальный `search`
    (фильтрует только загруженные строки — в протоколе нет free-text поля);
  - сортировка по колонкам `Lifespan`, `Efficiency`, `Offspring`,
    `EnergyRate`, `MatterRate`, `Actions`, `Mutations` и произвольному
    `RankingMetric`; запросы строятся как `LeaderboardQueryV1` с
    `GetGenomeLeaderboard` (`0x400C`), Pareto-осями по умолчанию
    `Efficiency`/`Reproduction` и валидацией `LeaderboardQueryV1::validate`;
  - пагинация по opaque-курсорам протокола: `load_next_page()` запрашивает
    `next_cursor` и **добавляет** страницы в таблицу (до 10k+ строк для
    виртуализации), `next_cursor`, `loaded_pages`, `total`, `evicted`;
    смена фильтра/сортировки/вкладки сбрасывает курсор и начинает page-1;
  - проекция top-3/таблицы (VIT-170): `podium_rows()` — первые 3 видимых
    кандидата (`LEADERBOARD_PODIUM_ROWS = 3`), `table_len() = visible_len - 3`,
    `table_visible_index(table_index) = table_index + 3`, `table_row(index)`;
    протокольный `page_size` не меняется (полная страница показывает
    `page_size - 3` строк таблицы), а selection/detail/compare продолжают
    работать по полным видимым индексам без сдвига;
  - `LeaderboardRequest` (`request_id`, `generation`, `snapshot`, `append`,
    `query`) — `payload()` возвращает готовый `SimV2QueryPayloadV1`,
    `query_id()` — `GetGenomeLeaderboard`, `cursor()`/`offset()` — курсор;
    исходящие запросы забираются `take_request()`/`drain_requests()`;
  - ответы: `accept_page(request_id, LeaderboardPageV1)`,
    `accept_result(request_id, &SimV2QueryResultV1)`,
    `accept_error(request_id, message)`,
    `accept_unavailable(request_id, reason)`,
    `accept_transient_stale(request_id)` → `LeaderboardResponseOutcome`
    (`Applied { rows_added }`, `Stale`, `Error`, `Unavailable`);
    `accept_transient_stale` для повторяемых отказов хоста
    (`StaleSnapshot`/`Busy` и т.п.) считает ответ stale и планирует
    throttled-повтор в Live, не вводя терминальный `Error`;
  - snapshot binding: `update_live_snapshot(snapshot, now_ms)`,
    `poll(now_ms)`, `set_snapshot_mode(Live|Frozen)`, `set_frozen`,
    `toggle_snapshot_mode`; `LeaderboardThrottle { min_interval_ms,
    min_tick_delta }` (по умолчанию 500 ms / 30 тиков, `disabled()` для
    пауз/тестов). Заморозка сохраняет снимок внутри текущей ветки и эпохи.
    При смене ветки или эпохи `reset_world_context()` снимает заморозку,
    очищает строки, сравнение, фильтры и отложенные действия. Нумерация
    запросов продолжается, поэтому старый ответ не заменит новые данные;
  - stale-ignore: ответ с чужим `request_id`, устаревшей `generation` или
    snapshot (включая ошибки) игнорируется, увеличивает `stale_responses()` и
    не перетирает актуальные данные/ошибки;
  - состояния `LeaderboardStatus::{Unavailable, Loading, Empty, Error, Ready}`
    (`Unavailable` — нет снимка или хост отметил `mark_unavailable`),
    плюс `parent`/`child` пустого мира и локального «ничего не найдено»;
  - выбор строки, detail (`selected_detail() -> DetailView`), compare
    (`toggle_compare_selected`, лимит 3, `compare_model() -> CompareModel`),
    typed-действия `LeaderboardDetailAction::{OpenGenomeLab, ShowOnTimeline,
    ShowInLineage, FollowCell, ToggleCompare, Close}` → очередь
    `LeaderboardAction` (`take_actions()`); `FollowCell` доступен только для
    живой (right-censored) представительной клетки;
  - клавиатура headless: `handle_key(LeaderboardKey)` — `Tab`/`Shift+Tab`
    между зонами `Tabs → Search → Filters → Headers → Table → Detail`
    (Detail только при открытом drawer), стрелки/Home/End/PageUp/PageDown,
    `Enter` (сортировка/открытие detail/действие/редактирование фильтра),
    `Space` (compare), `Escape` (снять поиск/закрыть detail/`Close`), ввод
    цифр и `isa:hex` для фильтров.
- **`LeaderboardPanel`** — GPUI-сущность (`Render`, `Focusable`,
  `EventEmitter<LeaderboardAction>`, `EventEmitter<LeaderboardRequestsQueued>`):
  - размеры ниже указаны для 100% (VIT-200). При 150% высота строки
    становится 45 пикселей, портрет в таблице — 36 пикселей, в карточке —
    96 пикселей. Масштаб задаёт окно GPUI через `rem`. На узком экране
    сохраняются семь столбцов, подробности открываются под списком, а
    «Продолжительность жизни» сокращается до «Срок жизни». Полные названия
    столбцов, подписи тройки лидеров и сокращённые значения доступны по
    наведению и в дереве доступности. Переключатель «Автообновление»
    закрепляет текущий снимок или возобновляет получение новых данных.
    Строка внизу показывает число загруженных записей и страниц.
    Тест `gpui_scale_keeps_visible_columns_controls_and_the_first_row_inside_the_panel`
    проверяет обе локали, окна 1024×576 и 1680×1000, масштабы 100, 125 и 150%,
    открытие карточки, доступность сравнения и полную подсказку лидера.
  - компактная однорядная шапка (VIT-168, `LEADERBOARD_HEADER_HEIGHT_PX = 40`,
    высота до фильтров <= 48 px на ширине 900–1440 px): локализованный
    заголовок `Hall of Fame` (`HeaderTitle`) с inline-подзаголовком на широких
    окнах, вкладки `Cells`/`Genomes`/`Lineages` (`TabList`/`Tab` с
    `aria_selected`) в той же строке, компактный статус-чип (`Role::Status`,
    без рамки/фона поля ввода; при `Loading` — анимированный спиннер, иначе
    глиф и, если хватает места, короткий текст), затем переключатель
    автообновления, обновление вручную и закрытие;
    snapshot (epoch/tick/revision) вынесен в hover-тултип (`Role::Tooltip`) и
    `aria_description` статуса — отдельного блока `Loading leaderboard…` в теле
    нет;
  - компактный однорядный тулбар фильтров (VIT-169, высота <= 40 px на ширине
    883–1440 px): inline поиск (`leaderboard-search`), сегмент
    `All`/`Alive`/`Dead` и кнопка `Filters (N)` (`aria_expanded`), открывающая
    `vitagene_ui_kit::FilterDropdown`/`Popover` с шестью вторичными фильтрами
    (`FromTick`, `ToTick`, `MinAge`, `MinObservations`, `Genome`, `Lineage`),
    inline-редактированием и `Reset` внутри поповера; `N` — число активных
    не-дефолтных фильтров, включая `Life != All` и исключая локальный поиск
    (`LeaderboardFilters::active_filter_count`, подсветка счётчика при `N > 0`);
    поповер закрывается повторным кликом, `Esc` и кликом вне, подсказки
    показываются только для focused/editing контрола (постоянной строки
    подсказки нет);
  - компактная полоса top-3 (VIT-170, `LEADERBOARD_PODIUM_STRIP_HEIGHT_PX =
    56`, на узкой панели 46 px, три плашки по 42 px): глиф/ранг, реальное превью 24 px из
    `PhenotypePreviewModel` (строка 24 px; detail 64 px), ярлык кандидата,
    активная метрика сортировки и `Offspring`; клик открывает detail drawer по
    видимому индексу 0..2 (`Role::Button`/aria), выделение подсвечивается;
  - main table исключает top-3: рендерит visible index 3..N (rank 4..N из
    `score.rank`) и показывает `page_size - 3` строк на полной странице;
    виртуализированная таблица на `uniform_list` (фиксированная высота,
    строится только видимый диапазон; тест на 10 000 строк проверяет
    ограниченный `last_built_range()` и число `Role::Row` в a11y-дереве); при
    1–3 видимых строках таблица показывает `leaderboard-top-three-only`
    (`TableTopThreeOnly`) без дублирования кандидатов;
  - читаемая таблица (VIT-171): 7 видимых колонок — merged `Candidate`
    (ранг + превью 24 px + `#id` + короткие genome/lineage), `Status`,
    `Lifespan`, `Efficiency`, `Offspring`, `Actions`, `Compare`; числовые
    ячейки и их заголовки выровнены вправо и используют моноширинный шрифт из
    `Theme::typography.mono_family`; вторичные метрики (`EnergyRate`,
    `MatterRate`, `Mutations`) скрыты из дефолтной таблицы, остаются в detail
    drawer и сортируются через `Metrics` menu (`Popover`, EN/RU,
    `LeaderboardColumn::ALL`); зебра `panel`/`panel_alt`, hover
    `selection.opacity(0.45)`, selected `selection`; ширины колонок
    адаптивные (у кандидата минимум 200 px в широкой таблице и 140 px в
    компактной). Описание строки для экранного диктора перечисляет все семь метрик;
  - визуальная иерархия и контраст (VIT-172): `muted` проходит AA на `panel`
    (5.53:1), `panel_alt` (5.46:1) и `viewport` (5.69:1), но на `selection`
    даёт 3.21:1 — поэтому вторичный текст выбранных строк/плашек использует
    `theme.text` (9.86:1 на `selection`), а `muted` на selection не
    применяется; акценты `cyan`/`teal`/`amber` на `selection` дают 7.77/7.10/
    7.41:1, `magenta` (4.21:1) остаётся только рамкой/глифом ≥3:1, а текст
    compared-кнопки на выбранной строке — `text`; hover-смесь
    `selection.opacity(0.45)` поверх `panel`/`panel_alt` сохраняет ≥4.5:1 для
    всех текстовых оттенков; типографика — meta ≥11 px (`TEXT_META_PX`),
    body 12 px (`TEXT_BODY_PX`), title 13 px (`TEXT_TITLE_PX`), текста <11 px
    нет; декоративные 1 px рамки сняты с кнопок/чипов/табов/полей/поиска/
    меню/карточек, остались только focus ring, активные таб/сегмент/метрика,
    выбранная плашка, compared-checkbox, разделители шапки/таблицы/правой
    колонки и статусные акценты;
  - в карточке кандидата видны портрет и таблица
    `Метрика | Формат | Целое число | Значение | Единицы`. Потоки энергии и
    вещества имеют формат Q48.16, доли и длительность в секундах — Q16.16.
    В обоих форматах значение получается делением целого числа на 65 536.
    Для потока на пределе `u64` панель показывает знак «≥». В строке видны
    четыре дробных знака, при наведении — точная десятичная запись,
    формат и исходное целое. Все 41 счётчик карьеры и десять статей расходов
    подписаны на языке интерфейса. Название поля протокола доступно
    по наведению. События показаны в штуках, энергия — в долях E/65536,
    вещество — в долях q/65536, урон — в долях 1/65536 единицы урона.
    Показания счётчиков совпадают с исходными целыми числами.
    Например, 256 делений энергии равны 1 u, а 65 536 делений вещества — 1 q.
    В карточке также есть разбор эффективности (`useful/consumed`,
    `built/converted`, доли расходов `spent_raw` по категориям), отметки
    о неполных наблюдениях, причина и тик смерти, переход к линии.
  - compare до 3 кандидатов side-by-side с честными caveat-чипами
    `Censored`/`Partial`/`DifferentGroup`/`MissingData`/`Incomparable` и
    явной строкой «No automatic verdict» — без вердикта «лучше/хуже»;
  - не-цветовые подсказки (глифы + текст), `aria_label`/`aria_description`,
    focus ring (2 px cyan token на root/активной зоне/контроле), клавиатурная
    навигация и `Detail`-actions;
  - `take_requests()` для исходящих запросов и `take_actions()`/события для
    действий наружу; `LeaderboardRequestsQueued` эмитится из `flush_events`,
    когда очередь запросов непуста; `accept_transient_stale(request_id, cx)` и
    `model_mut()` + `flush_events(cx)` для ручной интеграции.
- **Presentation-хелперы** (`presentation.rs`): `LeaderboardRowKey`,
  `CompareKey`, `DetailView`, `LifeSummary`, `CandidateLifeState`,
  `MetricRow`, `CounterRow`, `EfficiencyBreakdown`, `SpentPart`,
  `CompareModel`/`CompareCandidate`/`CompareMetricRow`/`CompareCell`,
  `format_q16`, `format_q16_percent`, `genome_short_id`, `genome_full_id`,
  `column_value`, `column_value_text`, `ranking_metric_value_text`,
  `MAIN_COLUMNS`, `VISIBLE_METRIC_COLUMNS`, `build_detail`,
  `build_compare_model`, `virtual_window_range`.
- **Локализация** (`localization.rs`): `LeaderboardLanguage::{En, Ru}`,
  `LeaderboardTextKey::ALL` — полный EN/RU-словарь всех строк UI, меток
  метрик/единиц, причин смерти (коды 1..=7 в порядке `DeathCause`), форм/
  пигментов/паттернов превью; `describe_preview_localized` повторяет
  не-цветовые данные `describe_preview` на языке UI; parity проверяется
  тестом (каждая RU-строка непустая, содержит кириллицу и отличается от EN).
- **Команда/палитра/горячая клавиша** (`command.rs`):
  `LEADERBOARD_COMMAND_ID = "leaderboard.open"`,
  `LEADERBOARD_SHORTCUT = "ctrl-shift-h"`, `shortcut()`, `command()`,
  `LEADERBOARD_OPEN_COMMAND` (`LeaderboardCommand` с EN/RU title/description
  и keywords), `matches_shortcut("h", ctrl, shift, alt, platform)`,
  `LeaderboardAction::{OpenGenomeLab, ShowOnTimeline, ShowInLineage,
  FollowCell, Close}`. Каждое действие перехода передаёт исходный
  `SnapshotRefV1` для проверки ветки и эпохи до выбора клетки.
- **Тема/токены** (`LeaderboardTheme`): базовая палитра v0 приходит из
  `vitagene_ui_kit::theme::Theme::dark()` (`vitagene-ui-kit`, ADR-0027), а
  публичная структура `LeaderboardTheme` сохраняет прежний API и добавляет
  `PreviewTheme`; константы размеров `LEADERBOARD_ROW_HEIGHT_PX = 30`,
  `..._ROW_PREVIEW_PX = 24`, `..._PODIUM_PREVIEW_PX = 24`,
  `..._PODIUM_STRIP_HEIGHT_PX = 56`, `..._DETAIL_PREVIEW_PX = 64`,
  `..._HEADER_HEIGHT_PX = 40`. Таблица занимает всю свободную высоту.
  `..._TABLE_HEIGHT_PX = 300` осталось ориентиром для тестов.

## Интеграция в desktop (VIT-142)

- `apps/desktop/src/leaderboard_ui.rs`: `LeaderboardDesktopState` хранит
  `Entity<LeaderboardPanel>`, `pending: BTreeMap<u128, u64>` (bridge
  `request_id` → model `request_id`), очередь входящих `V2Reply`, logical
  `started_at` и GPUI-подписки на действия и `LeaderboardRequestsQueued`.
  `Overlay::Leaderboard` рисуется в общем `modal_backdrop` как
  `leaderboard-overlay` (`Role::Dialog`), desktop-ключи `leaderboard.*` дают
  заголовок/подзаголовок/notice-тексты; `set_language`/`Ctrl+Shift+L`
  синхронизируют локальный словарь панели.
- Размер окна рейтинга ограничен видимой областью и пределом 1480 × 920
  пикселей. При доступной ширине от 1394 пикселей подробности и сравнение
  открываются справа, при меньшей ширине — под таблицей. У каждой секции
  своя прокрутка. Открытие подробностей сохраняет размеры окна.
- Транспорт: `handle_v2_reply` перехватывает ответы с известным `request_id`,
  `leaderboard_drive(cx)` (из `on_animation_frame` после `poll_bridge`, а также
  при открытии/закрытии/клавиатурном fallback) подаёт committed snapshot в
  `update_live_snapshot`, применяет ответы, вызывает `poll_refresh`, забирает
  `take_requests()` и отправляет `request.payload()` через
  `SimBridge::v2_query`. `SchedulerBackend::apply_v2_query` передаёт
  `protocol_minor = payload.query_id().protocol_minor()` (minor 2 для `0x400C`)
  и проецирует `CellScorecard`/`GenomeLeaderboard`/`GenomeScorecard` в
  `V2BridgeResult::Leaderboard(Box<LeaderboardPageV1>)`.
- Ошибки: в Live `StaleSnapshot`/`StaleEpoch`/`RevisionConflict`/`Busy` →
  `accept_transient_stale`; в Frozen — `accept_error` без перепривязки снимка;
  `CheckpointUnavailable`/`UnsupportedVersion` (demo-backend) →
  `accept_unavailable`; неожиданный результат → `accept_error`
  (`leaderboard.unexpected_reply`). `leaderboard_has_pending_work()` держит
  pump, пока панель в `Loading` (включая throttled refresh) или есть in-flight
  запросы.
- Команда палитры `leaderboard.open` (`PaletteAction::OpenLeaderboard`,
  `LeaderboardCommand`/`command()`) и глобальный `Ctrl+Shift+H`
  (`matches_shortcut`, также в `HELP_SHORTCUTS`) открывают/закрывают overlay.
- Действие `OpenGenomeLab` открывает геном образца в отдельной вкладке Genome Lab.
  Редактор сверяет номер запроса и ссылку на геном. Фоновое чтение при
  выборе клетки сохраняет содержимое и путь открытого файла.
  `ShowOnTimeline` открывает шкалу времени, `ShowInLineage` — дерево линий,
  `FollowCell` включает слежение за живой клеткой, `Close` закрывает окно.
  Если узел линии или живая клетка недоступны, интерфейс показывает уведомление.
- В `apps/desktop/tests/unit/leaderboard_tests.rs` проверяются сохранность
  черновика, смена мира при замороженной таблице, размеры окна, палитра,
  сочетания клавиш, локализация и фокус. С настоящим `SimHost` проверяются
  переходы между страницами, фильтры, сравнение, портреты PHN1 и действия.
  В демонстрационном режиме ожидается `Unavailable`. Для проверки запустите
  `cargo test -p vitagene-ui-leaderboard -p vitagene-desktop --no-fail-fast`,
  `cargo fmt -p vitagene-desktop -p vitagene-ui-leaderboard -- --check`,
  `cargo clippy -p vitagene-desktop -p vitagene-ui-leaderboard --all-targets
  -- -D warnings`, `cargo check --workspace`,
  `dotnet run --file scripts/check-doc-links.cs`.

## Ограничения и честные границы

- Крейт не зависит от `apps/desktop`, `crates/vitagene-ui-editor`,
  `SimHost`/`SimBridge`: интеграция в desktop живёт в
  `apps/desktop/src/leaderboard_ui.rs` и работает только через типизированный
  публичный API (запросы, ответы, события, команда/хоткей). Demo-backend
  desktop не исполняет v2-запросы и показывает честный `Unavailable`, а не
  строки.
- `Lineages` не подменяются клиентской агрегацией: используется штатная
  группа `RankingGroup::Lineages`; если хост ещё не исполняет запрос, панель
  показывает `Unavailable`/`Error`, а не выдуманные строки.
- Поиск и compare работают по загруженным строкам; для отсутствующего в
  загруженных страницах compare-кандидата показывается `CompareNotLoaded` и
  `Incomparable`/`MissingData`, без домысливания значений.
- В `ScorecardV1` нет человекочитаемого имени генома — отображается
  детерминированный content-addressed ID `g<isa>:<hex>` (короткий в таблице,
  полный доступен через хелперы), без придуманных имён.
- Score badge — это значение активной метрики сортировки, не составной балл;
  Pareto-фронт берётся из `ScorecardV1.pareto` (рассчитывается хостом),
  клиент его не пересчитывает.
- Compare не содержит вердикта «лучше/хуже» и не строит рейтинг; censored,
  partial, разные группы и отсутствующие измерения помечаются caveat-ами.
- Смерть отображается по коду `1..=7` в порядке `DeathCause` из
  `vitagene-cell::lifecycle` (UI-крейт не зависит от `vitagene-cell`);
  при изменении порядка кодов нужна синхронная правка `localization.rs`.
- Локальный словарь EN/RU независим от desktop i18n; тема — dark design
  tokens v0, `PreviewTheme::Light` поддержан для растра превью, но отдельной
  светлой палитры панели нет.
- Портреты/растры и LRU-кэш остаются в `vitagene-render`/`vitagene-ui-phenotype`;
  панель только переиспользует `PhenotypePreviewModel` и строит `Role::Image`
  с локализованными `aria_label`/`aria_description`.

## Проверки

```sh
cargo fmt -p vitagene-ui-leaderboard -- --check
cargo test -p vitagene-ui-leaderboard
cargo clippy -p vitagene-ui-leaderboard --all-targets -- -D warnings
```

Тесты в `tests/model_tests.rs`, `tests/gpui_tests.rs` и `panel.rs` проверяют
контраст по WCAG, размеры текста, чередование фона строк,
состояния `Unavailable/Loading/Empty/Error/Ready`,
фильтры/поиск/сортировки/пагинация с курсорами, throttle, frozen/live,
stale-ignore по snapshot и generation, `accept_transient_stale` без `Error`,
detail/raw/Q16.16/units/efficiency/death cause/действия, compare-лимит и
caveats без вердикта, клавиатурная навигация и редактирование фильтров, EN/RU
parity, компактная однорядная шапка (`<= 48 px` на 900/1024/1440 px, общие
границы заголовка/вкладок/статуса, тултип snapshot, отсутствие loading-блока),
тулбар `<= 40 px` (883–1440 px), открытие/закрытие поповера `Filters (N)` по
клику/`Esc`/вне, inline-редактирование `Min age` и `Genome`, счётчик активных
фильтров, `Reset` и порядок Tab-зон, top-3 strip и таблица с rank 4 без
дублирования id/кандидатов, `page_size - 3` строк и load-more, detail из
strip и таблицы, 7 видимых колонок и 7 `ColumnHeader`, `Metrics` menu и
сортировка скрытых метрик, отсутствие горизонтального переполнения на 883 px,
зебра/selected/hover, WCAG AA контраст всех текстовых пар (включая
selection/hover), отсутствие текста <11 px, реальные превью (байты PNG
совпадают с `render_preview`), PHN1-подиум, a11y-дерево AccessKit и
виртуализация 10 000 строк.

Спецификация: [docs/06-interface-gpui.md](../../docs/06-interface-gpui.md)
(§6.11), [docs/protocol/sim-protocol-v2-queries.md](../../docs/protocol/sim-protocol-v2-queries.md)
(§5.10), [ADR-0021](../../docs/adr/0021-cell-careers-and-leaderboards.md),
VIT-142.

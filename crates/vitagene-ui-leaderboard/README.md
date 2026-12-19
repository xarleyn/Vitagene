# vitagene-ui-leaderboard

**Слой:** L5 (GPUI presentation) · **Статус:** standalone Leaderboard / Hall of Fame
UI + headless controller (VIT-142, интеграция в desktop — отдельная фаза)

Отдельный `vitagene-ui-*` крейт для рейтинга клеток, геномов и линий поверх
snapshot-bound DTO `vitagene-protocol` v2.2 (VIT-138/139/140) и портретов
`vitagene-render`/`vitagene-ui-phenotype` (VIT-141). Крейт read-only: не
обращается к симуляции, не меняет мир, RNG или `state_hash`, не зависит от
`apps/desktop` и `crates/vitagene-ui-editor`. `apps/desktop/**` и
`crates/vitagene-ui-editor/**` в этой фазе не изменялись.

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
  - `LeaderboardRequest` (`request_id`, `generation`, `snapshot`, `append`,
    `query`) — `payload()` возвращает готовый `SimV2QueryPayloadV1`,
    `query_id()` — `GetGenomeLeaderboard`, `cursor()`/`offset()` — курсор;
    исходящие запросы забираются `take_request()`/`drain_requests()`;
  - ответы: `accept_page(request_id, LeaderboardPageV1)`,
    `accept_result(request_id, &SimV2QueryResultV1)`,
    `accept_error(request_id, message)`,
    `accept_unavailable(request_id, reason)` → `LeaderboardResponseOutcome`
    (`Applied { rows_added }`, `Stale`, `Error`, `Unavailable`);
  - snapshot binding: `update_live_snapshot(snapshot, now_ms)`,
    `poll(now_ms)`, `set_snapshot_mode(Live|Frozen)`, `set_frozen`,
    `toggle_snapshot_mode`; `LeaderboardThrottle { min_interval_ms,
    min_tick_delta }` (по умолчанию 500 ms / 30 тиков, `disabled()` для
    пауз/тестов); live-обновления ограничиваются throttling, frozen
    игнорирует live и держит `frozen_snapshot`;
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
  `EventEmitter<LeaderboardAction>`):
  - header: статус (`Role::Status`), live/frozen toggle, refresh, close;
  - вкладки (`TabList`/`Tab` с `aria_selected`), фильтры и поиск;
  - подиум top-3 с реальными превью из `PhenotypePreviewModel`
    (`vitagene-ui-phenotype`, 40 px; строка 24 px; detail 64 px), ID генома
    (`g<isa>:<short hex>`), ключевыми метриками и score badge = значением
    активной метрики сортировки (никакого взвешенного composite score);
  - виртуализированная таблица на `uniform_list` (фиксированная высота,
    строится только видимый диапазон; тест на 10 000 строк проверяет
    ограниченный `last_built_range()` и число `Role::Row` в a11y-дереве);
  - detail drawer: большой портрет, полная таблица метрик с колонками
    `Metric | Raw | Q16.16 | Value | Units`, все raw-счётчики карьеры,
    efficiency breakdown (`useful/consumed`, `built/converted`, разбор
    `spent_raw` по категориям с Q16.16-долей), censoring/partial-оговорки,
    причина и тик смерти, lineage link, typed-действия;
  - compare до 3 кандидатов side-by-side с честными caveat-чипами
    `Censored`/`Partial`/`DifferentGroup`/`MissingData`/`Incomparable` и
    явной строкой «No automatic verdict» — без вердикта «лучше/хуже»;
  - не-цветовые подсказки (глифы + текст), `aria_label`/`aria_description`,
    focus ring (2 px cyan token на root/активной зоне/контроле), клавиатурная
    навигация и `Detail`-actions;
  - `take_requests()` для исходящих запросов и `take_actions()`/события для
    действий наружу; `model_mut()` + `flush_events(cx)` для ручной интеграции.
- **Presentation-хелперы** (`presentation.rs`): `LeaderboardRowKey`,
  `CompareKey`, `DetailView`, `LifeSummary`, `CandidateLifeState`,
  `MetricRow`, `CounterRow`, `EfficiencyBreakdown`, `SpentPart`,
  `CompareModel`/`CompareCandidate`/`CompareMetricRow`/`CompareCell`,
  `format_q16`, `format_q16_percent`, `genome_short_id`, `genome_full_id`,
  `column_value`, `column_value_text`, `ranking_metric_value_text`,
  `build_detail`, `build_compare_model`, `virtual_window_range`.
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
  FollowCell, Close}` с `GenomeRefV1`/`cell_id`/`lineage_id`.
- **Тема/токены** (`LeaderboardTheme`): цвета design tokens v0 (BG/PANEL/
  PANEL_ALT/LINE/CYAN/TEAL/AMBER/MAGENTA/TEXT/MUTED, selection, focus ring) и
  `PreviewTheme`; константы размеров `LEADERBOARD_ROW_HEIGHT_PX = 30`,
  `..._ROW_PREVIEW_PX = 24`, `..._PODIUM_PREVIEW_PX = 40`,
  `..._DETAIL_PREVIEW_PX = 64`, `..._TABLE_HEIGHT_PX = 300`.

## Интеграция в desktop (будущая фаза, вне этого PR)

1. В обработчике committed snapshot/frame вызывать
   `panel.update_live_snapshot(snapshot, now_ms, cx)` (или
   `model.update_live_snapshot`); периодически `panel.poll_refresh(now_ms, cx)`.
2. Забирать `panel.take_requests()` (или `model.drain_requests()`), оборачивать
   `request.payload()` в `SimV2QueryRequest` (протокол minor 2 для
   `0x400C`), сохраняя соответствие `request.request_id: u64` ↔ gateway
   `request_id: u128`; на ответ вызывать `accept_result`, `accept_page`,
   `accept_error` или `accept_unavailable`.
3. Подписаться на `LeaderboardAction` (`cx.subscribe`) или опрашивать
   `take_actions()`: `OpenGenomeLab` → Genome Lab, `ShowOnTimeline` →
   Timeline, `ShowInLineage` → Lineage Explorer, `FollowCell` → follow
   selection (действие приходит только для живой клетки), `Close` → закрыть
   overlay.
4. Команда палитры: `LEADERBOARD_OPEN_COMMAND`/`command()`, глобальный
   хоткей `ctrl-shift-h` через `matches_shortcut`; в desktop shell на момент
   VIT-142 `Ctrl+Shift+H` не занят (`Ctrl+Shift+L` — переключение языка).

## Ограничения и честные границы

- В этой фазе нет проводки в `apps/desktop`, `crates/vitagene-ui-editor`,
  `SimHost`/`SimBridge`: крейт предоставляет модель, запросы, DTO-обработку,
  метаданные и GPUI-панель; исполнение `GetGenomeLeaderboard` на хосте и
  открытие overlay — отдельная интеграционная задача.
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

Тесты (`tests/model_tests.rs` — 16 headless-тестов, `tests/gpui_tests.rs` — 6
GPUI `test-support` тестов): состояния `Unavailable/Loading/Empty/Error/Ready`,
фильтры/поиск/сортировки/пагинация с курсорами, throttle, frozen/live,
stale-ignore по snapshot и generation, detail/raw/Q16.16/units/efficiency/
death cause/действия, compare-лимит и caveats без вердикта, клавиатурная
навигация и редактирование фильтров, EN/RU parity, реальные превью (байты
PNG совпадают с `render_preview`), PHN1-подиум, a11y-дерево AccessKit и
виртуализация 10 000 строк.

Спецификация: [docs/06-interface-gpui.md](../../docs/06-interface-gpui.md)
(§6.11), [docs/protocol/sim-protocol-v2-queries.md](../../docs/protocol/sim-protocol-v2-queries.md)
(§5.10), [ADR-0021](../../docs/adr/0021-cell-careers-and-leaderboards.md),
VIT-142.

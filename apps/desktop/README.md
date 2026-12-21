# vitagene-desktop

**Новый мир → [Редактор миров](../../docs/20-world-workshop.md)** открывает
карту старта, настройку среды, состав основателей и три опыта с парами геномов.
Повторные запуски доступны через **Новый мир → Мои сценарии**.

Десктопная визуальная оболочка Vitagene на **GPUI 0.3** (`gpui` + `gpui_platform`).

- Единственное место в workspace, где разрешены зависимости от `gpui` и `gpui_platform`.
- Отвечает за окно, раскладку, панели, инспектор и `WorldViewport`.
- Не владеет состоянием симуляции и не импортирует внутренности мира/клеток/VM: только
  DTO `vitagene_protocol::sim` и `vitagene_render::ViewFrame`.
- Мир приходит через **SimBridge** (`src/sim_bridge.rs`): рабочий поток владеет
  `FrameSource`, UI отправляет типизированные команды/запросы через ограниченную
  очередь `std::sync::mpsc::sync_channel`, а кадры забирает из слота последнего полного
  `SimFrameV1` (`Arc`). Непрочитанные кадры коалесцируются, разрывы считаются и
  показываются как `FrameGap`.

## Источник кадров

При запуске `SimBridge::spawn_living_scenario()` открывает
[«Живые проливы»](../../assets/scenarios/living_straits.json) на локальном
`SimHost`. В мире 768×768 стартуют четыре группы по 32 клетки. После запуска
приложение отправляет команду `Play`. В режиме «Активность» кнопки «Охота»
и «Падаль» позволяют следить за последними укусами и переработкой органики.
Клавиша `Home` возвращает обзор популяции. В инспекторе можно вывести
свет и яд, в хронологии открыть «Летопись» и проследить судьбу потомков.
Кромки островов отмечены светлым контуром, бирюзовые стрелки показывают
местные течения. «Питание и сигналы» в инспекторе показывает, где
собирается корм и как клетки передают сигнал. Приливный архипелаг
по-прежнему доступен через `--tidal-archipelago`.
«Большая Лагуна» доступна через `--open-lagoon`, обе прежние Лагуны
есть в мастере. Параметр `--start-paused` останавливает время на нулевом такте.

**[Пульс короны](../../assets/scenarios/README.md#pulse_coronajson)** показывает
кровообращение. В демонстрации `--pulse-demo` поток ресурсов хорошо виден
у нижнего разрыва в режиме «Активность». На 150-м тике к ране по нескольким цепочкам
идут жёлтые молнии энергии, зелёные квадраты биомассы и розовые кольца
материала мембраны. Оранжевый зигзаг несёт топливо. Кнопка «Передача»
переносит камеру к отправителям. В мастере или с `--pulse-corona`
организм начинает с целой ткани.

**[Регенерация короны](../../assets/scenarios/README.md#mending_coronajson)**
показывает, как зарастает рана размером 3×3. Запуск `--mending-demo`
открывает мир на паузе на тике 120 сразу после потери девяти клеток.
В режиме «Активность» кнопка «У разрыва» переносит камеру к краю раны.
«Передача» показывает все отправки по связям, включая снабжение краёв.
«Замена» выделяет новые клетки. На тике 506 к ткани присоединяется
последняя клетка в центре. Целая корона доступна в мастере миров
и при запуске с параметрами `--mending-corona --start-paused`.

**[Живая корона](../../assets/scenarios/README.md#living_coronajson)** есть в
мастере миров. Параметры `--living-corona --start-paused` открывают мир на паузе.
В режиме «Активность» видна реакция клеток на нападение. В начале два хищника атакуют
снизу и слева. «Тревога» выделяет отправителей сигнала, «Защита» показывает
вклад соседей. На тике 2676 кнопка «У разрыва» показывает место повреждения,
а на тике 2782 «Замена» выделяет новую клетку.
Ещё через два тика у новой клетки появится связь.

**[Солнечная корона](../../assets/scenarios/README.md#solar_coronajson)** доступна
в мастере миров. В лаборатории геномов её программа называется «G26 Солнечная
корона». В режиме «Активность» кнопка «Крупнейшая» находит организм,
а «Передача» показывает клетки, которые отправляли
вещество по связям. В центре идёт фотосинтез, на краю видны охота и переработка
останков. Первая ночь начинается на тике 240.

Вблизи видна общая бирюзовая оболочка. На 20-м тике
она объединяет все 25 клеток Короны. Четыре чужака остаются снаружи.
Переключатель **«Активность → Оболочка»** скрывает или возвращает контур
во всех режимах окраски. На общем плане остаются обычные связи.

```sh
cargo run --release -p vitagene-desktop -- --solar-corona --start-paused
```

**Дышащая Лагуна** открывается отдельно в мастере. Команда из корня проекта
открывает мир на паузе. Так видна начальная расстановка до первого укуса.

```sh
cargo run --release -p vitagene-desktop -- --breathing-lagoon --start-paused
```

Без `--start-paused` время идёт с запуска. В инспекторе есть режим
«На карте только O₂ и CO₂». [Карта первых суток](../../docs/research/breathing-lagoon-genomes.md)
поможет найти заросль после укуса и участок, где ночью заканчивается O₂.

[Замеры частоты кадров и отрисовки](../../qa/benchmarks/desktop-2026-12-20.md)

Если реальный scheduler-host не стартует, используется **явный синтетический fallback**
`SimBridge::spawn_demo(1)` (`DemoFrameBackend`, `src/demo_world.rs`): детерминированные
Full-кадры с протокольным конвертом, явно помеченные `◇ SYNTHETIC DEMO · NOT SIM CORE`
и пунктирной рамкой. Fallback не подделывает реальный мир и включается только при
ошибке старта хоста. `DemoFrameBackend` поддерживает `Play`/`Pause`/`Step`/
`SetSpeed`/`RequestKeyframe`, но **не поддерживает read-only запросы** (`GetCell`
возвращает типизированную ошибку `InvalidState`, non-retryable).

Оба источника проходят через один конвейер `SimBridge`: `SimHost`/`DemoWorld` →
рабочий поток → валидация `SimFrameV1` → слот последнего кадра → UI.

## Конвейер кадра

1. `FrameSource` (за рабочим потоком `SimBridge`) выдаёт `SimFrameV1` Full;
   команды и запросы типизированы DTO протокола (`SimCommandV1`, `SimQueryV1`).
2. Работник проверяет кадр (`SimFrameV1::validate`, `world_id`/`branch_id`/
   `world_epoch`, монотонность `frame_id`/`revision`/`tick`), отбрасывает
   устаревшие/невалидные кадры с явным уведомлением и запросом keyframe,
   кладёт последний валидный кадр в слот и ведёт счётчики `FrameGap`/коалесинга.
3. UI на анимационном кадре забирает последний кадр, конвертирует его в
   `WorldSnapshot` (`RenderCell`/`RenderBond`), хранит предыдущий/текущий кадры
   и `alpha`; `vitagene-render` строит `ViewFrame` (камера, LOD Near/Mid/Far,
   picking-индекс, интерполяция позиции/радиуса/энергии, fade-in новых клеток,
   удаление пропавших).
4. `alpha` принудительно сбрасывается в `1.0` на паузе, шаге, смене выделения,
   смене epoch/ветки, `FrameGap` и ресинхронизации. В паузе анимационный цикл не
   запрашивает кадры (перерисовка только по вводу/команде).

## Выделение, `GetCell` и инспектор

- Выделение — контекстная `SelectionRef { world_id, branch_id, world_epoch, tick,
  revision, cell_id }` плюс снимок клетки из кадра, в котором сделан выбор.
  При смене epoch/ветки/мира выбор сбрасывается; при расхождении tick/revision
  инспектор показывает данные снимка и помечает их `STALE SNAPSHOT`; если
  клетки нет в текущем кадре — `DEAD / NOT IN CURRENT FRAME`. Кольцо выделения
  следует за выбранным `cell_id` в текущем `ViewFrame`.
- При выборе клетки UI отправляет `GetCell` через `SimBridge` для точного
  `SnapshotRefV1` (`world_epoch`, `branch_id`, `tick`, `revision`, `cell_id`).
  Ответ коррелируется по `request_id`; устаревшие/чужие ответы игнорируются и
  не могут изменить выбор или кэш.
- **Политика повторов `GetCell`**: только для `retryable` ошибок и только для
  того же ключа `(tick, revision, cell_id)`; максимум 3 попытки
  (`MAX_CELL_QUERY_ATTEMPTS`), линейная задержка `120 ms × номер неудавшейся
  попытки` (`CELL_QUERY_RETRY_BASE_MS`). Повтор не сбрасывает выделение и не
  стирает уже полученные данные; при исчерпании лимита или non-retryable
  ошибке запрос останавливается, а инспектор явно показывает `⚠ GETCELL ERROR`
  и причину. Смена выделения, смена контекста мира/ветки/epoch, сброс выбора
  или переход на новый committed-кадр сбрасывают состояние повторов и
  запускают новый запрос для актуального снимка. Если кадр ушёл вперёд, а
  выбранная клетка осталась, кэшированные `CellDetailsV1` помечаются как
  `cached snapshot ... (frame advanced)`, но не выдаются за live.
- Inspector по `SimFrameV1` (`FrameCellV1`): id, kind, позиция (decimal + raw),
  радиус, энергия в `E`/`u`/raw (`1u = 256 raw`, `1E = 65536 raw`), скорость
  (Q16.16, decimal + raw), `visual_flags`, `phenotype_color_index`, `render_id`,
  число связей в снимке, LOD/видимость.
- Блок `GETCELL · CELLDETAILSV1`: ссылка на геном (`isa_version` + digest),
  `integrity_q16_16`, `age_ticks`, `birth_depth`, `orientation_q16_16`,
  `phenotype_q16_16`, `bond_ids`, статус запроса/ошибки.
- Недоступные в v1 данные (VM/регистры/трасса, Resources, Sensors,
  Organism) показаны как `Unavailable` с причиной, а не нулями.
- Picking — CPU-индекс `ViewFrame` (`frame.pick`, детерминированный tie-break:
  ближайшая клетка, затем меньший id).

## Управление

- **ЛКМ клик** — выбрать клетку (клик по пустому месту — снять выбор);
  **Ctrl+ЛКМ по выбранной клетке** — снять выбор (multi-select/Shift-добавление —
  будущее, пока одно выделение).
- **Перетаскивание СКМ** или **Space+drag (ЛКМ)** — панорама. Короткое нажатие
  Space (без перетаскивания) переключает Play/Pause на отпускании; во время
  Space+drag переключение подавляется. Клавиши обрабатываются только при фокусе
  корневого окна лаборатории, поэтому будущий текстовый ввод/редактор генома не
  перехватывается; модификаторы `Ctrl`/`Alt`/`Win` для корневых горячих клавиш
  игнорируются.
- **Колесо** — zoom к курсору; **Ctrl+колесо** — точный (fine) zoom с шагом
  `0.25×` от обычного; pinch сохранён.
- **F** — центрировать/сфокусировать выбранную клетку (поднимает zoom минимум
  до `FOCUS_MIN_ZOOM = 2.0`); **Home** — вписать содержимое текущего кадра;
  **0** — сбросить zoom к `1×`; **Esc** — снять выделение и очистить состояние
  `GetCell` (повторный Esc — безопасный no-op); **стрелки** — панорама
  (Shift — быстрее).
- Таймлайн: **Play/Pause [Space]**, **Step +1** (только в паузе), пресеты
  скорости `1/8× … 32×` (`SetSpeed`, меняет только планирование реального
  времени).
- График таймлайна — UI-заглушка по `SimFrameV1.summary` (cells/bonds/field
  tiles) без analytics-запроса; при `FrameGap`/устаревшем кадре показывается
  баннер с кнопкой `RESYNC KEYFRAME`.

## Статусные индикаторы без опоры на цвет

Состояние, источник и статус выделения дублируются **глифом, текстом и стилем
рамки**, поэтому различимы без цвета (требование `docs/06-interface-gpui.md`):

| Статус | Глиф | Текст / рамка |
| --- | --- | --- |
| Pending (`STARTING…`/`PAUSING…` и т.п.) | `…` | label + пунктирная рамка |
| Paused | `‖` | `STATE · PAUSED` |
| Running | `▶` | `STATE · RUNNING` |
| Stepping | `»` | `STATE · STEPPING` |
| Restoring | `↻` | `STATE · RESTORING`, пунктир |
| Error | `⚠` | `STATE · ERROR`, пунктир |
| Живой источник | `◆` | `VITAGENE SCHEDULER · HEADLESS CORE · LIVE` |
| Синтетический fallback | `◇` | `SYNTHETIC DEMO · NOT SIM CORE`, пунктир |
| Выделение live | `✓` | `LIVE · current frame` |
| Выделение stale | `◐` | `STALE SNAPSHOT · showing selection data`, пунктир |
| Выделение dead | `✖` | `DEAD / NOT IN CURRENT FRAME`, пунктир |

## Пустые и ошибочные состояния

- **Нет кадра**: инспектор `EMPTY · NO FRAME YET`; вьюпорт `WAITING FOR FIRST
  SimFrameV1 FULL FRAME…`, строка picking `NO FRAME · PICKING UNAVAILABLE`.
- **Кадр с 0 клеток**: инспектор `EMPTY WORLD · 0 CELLS`, вьюпорт-плашка
  `◇ EMPTY FRAME · SimFrameV1 has 0 cells · nothing to pick or inspect`, строка
  picking `EMPTY FRAME · 0 CELLS · NOTHING TO PICK`; picking недоступен.
- **Кадр с клетками, но без выбора**: инспектор `No selection` с подсказкой,
  что показать данные можно кликом по клетке.
- **Ошибка моста/источника** (`status.last_error`): плашка
  `⚠ ERROR · <ErrorCode> · <detail> · retryable|non-retryable`; при
  остановленном worker — `⚠ NO CONNECTION · SimBridge worker stopped · last
  valid frame stays visible`; в состоянии `Error` без детали — `⚠ ERROR ·
  simulation entered error state · last valid frame stays visible`. Последний
  валидный кадр при этом не стирается.
- **Ошибка `GetCell`**: в инспекторе отображается `⚠ GETCELL RETRY · <code> ·
  attempt N/3 in X ms · detail` либо `⚠ GETCELL ERROR · <code> · retry limit
  reached after 3 attempts · detail` / `non-retryable · detail`; кадровые
  данные остаются доступны, выделение не сбрасывается.
- **FrameGap / устаревший / невалидный кадр**: баннер с причиной и кнопкой
  `RESYNC KEYFRAME`.

## Статусная строка

Показывает источник и состояние с глифом/текстом, рациональную скорость, тик,
`frame_id`, целевые 30 Гц, UI FPS, счётчики `GAPS`/`COALESCED`/`STALE`/`FRAMES`,
cells/visible/bonds, LOD Near/Mid/Far и CPU-время вьюпорта. В консоль каждые
90 кадров пишется строка `[vitagene-desktop] simbridge ...` с метриками.

## Событийные VFX клеток (VIT-164, VIT-165, VIT-166, ADR-0025, docs/18)

- **Доставка событий.** `SimBridge` держит отдельную ограниченную очередь
  наблюдательных VFX-событий (`MAX_VFX_EVENTS = 1024`) независимо от
  debugger-кольца на 256 событий. `SourceOutput::Event` / `Record_event`
  кладёт в неё `CellAttack`/`CellDamage`/`CellDied`/`CellTransfer` и
  `Transmission*`/`SignalEmit`; переполнение отбрасывает старые события с
  точным `lost_events`-счётчиком. UI забирает батч через
  `SimBridge::take_vfx_events()` (`VfxEventBatch { events, lost_events,
  reset_generation }`). `FrameGap`, потери, `Restore`/`Fork` и смена
  epoch/branch очищают очередь и увеличивают `reset_generation`; `SimBridge`
  также сбрасывает её при обнаружении gap в `take_latest`.
- **`VfxPlayer` (`src/vfx_ui.rs`).** Конвертирует `SimEventV1` в
  `vitagene_render::fx::FxEvent` (attack PUNCTURE/DIGEST, damage
  Contact/Toxin/Photo/Thermal/Other, death с 1-based `cause_code` →
  `FxDeathCause`; transfer/transmission/signal конвертируются и рисуются,
  VIT-165), ведёт `FxTimeline`/`FxClock`, дедупликацию по `FxEventId`,
  коалесценцию и кэш последних `FrameCellV1` (текущий + предыдущий кадр) для
  ghost-позы смерти. Нет позы — `CellDied` попадает в `Unavailable`/лог без
  burst. `reduced_motion`, `paused`/tick и `selected_cell` передаются в
  `FxUpdateOptions`; при паузе прогресс замораживается, `reduced_motion` даёт
  статичные дескрипторы. Сброс на gap/потерях — с сохранением dedup-памяти,
  полный reset на restore/fork/epoch/новом мире.
- **Отрисовка (`world_viewport.rs`).** Слой VFX рисуется после клеток (и
  fallback-колец `visual_flags`) до selection/hover:
  - attack/damage/death (VIT-164): клинья PUNCTURE/DIGEST, ударные
    кольца/насечки, обратные пакеты `B/M/F` DIGEST, двухслойный урон
    (внешняя mitigated-дуга + внутренняя applied-дуга/лучи/капли/волна/крест),
    осколки/сжатие/крест/`×` четырёх групп смерти, ghost-силуэт и подписи
    `DEAD / NOT IN CURRENT FRAME` + причина;
  - `TRANSFER` по bond (VIT-165): только при наличии `FxDescriptor::Transfer`,
    тихая базовая линия, до 3 пакетов формы `FxSubstanceShape`
    (`N` ромб, `F` зигзаг, `B` квадрат, `M` дуга, `D` гранула, `X` крест) с
    буквенным глифом и геометрическим шевроном по `source -> target`, короткое
    кольцо прибытия у ресивера. Коалесценция `(bond, substance, direction)`
    выполняется в `FxTimeline`, painter рисует один поток; при
    `bond_id=Some` с отсутствующей/чужой связью или без якоря клетки эффект
    `Unavailable` без выдуманной линии (`bond_id=None` — только документированный
    fallback по видимой паре клеток из docs/18 §3.1);
  - нейронные сигналы (VIT-165): `TransmissionImpulse` — один дискретный
    заполненный маркер+`+` (возбуждение) или полый+`−` (торможение),
    движущийся по `due_tick`-прогрессу через `FxClock`/tick (пауза
    замораживает); при late arrival/`due_tick` в прошлом — только короткое
    кольцо у цели без пути. `TransmissionFire` — кольцо + пунктирное
    threshold-кольцо + `+`/`−`. `TransmissionPlasticity` — `↑`/`↓` и короткий
    штрих веса у середины bond (однократное затухание, без пульсации).
    `SignalEmit` — расходящиеся кольца в поле от эмиттера, не по bond и не
    смешиваются с потоками массы;
  - DIGEST остаётся отдельным обратным потоком `цель -> атакующий` с
    `extraction=true`, `B/M/F` и собственным двойным контуром; TRANSFER и
    DIGEST не коалесцируются и визуально не совпадают.
  - **Точные raw/units и вещества.** Глифы пакетов/маркеров видны всегда;
    в малой сцене (≤24 активных эффектов, Near) дополнительно выводится
    компактная строка вида `F (fuel) 20000 raw`; у выбранной/наведённой
    клетки (`fx_detail_text`) — полный `short_description` с точным
    `amount_raw`/`raw units`, интенсивностью, `amplitude`, порогом/потенциалом
    fire или весами пластичности. `F` подписывается как `F (fuel)` и нигде не
    называется `energy_raw`. В больших 10k-сценах видимые подписи остаются
    компактными (глифы + detail только для selected/hover), чтобы не
    перегружать кадр.
  - Toroidal wrap контакта учитывается через `FxWorldSize` (256×256 для
    живого desktop-мира); LOD берётся из `ViewFrame`/`FxLodTier` (Far отсекает
    transient-эффекты и потоки, Mid оставляет один пакет/кольцо), бюджет и
    early cull — в `FxTimeline`. Reduced motion даёт статичные шевроны/глифы
    без fade/движения; pause замораживает; `FrameGap`/потеря/restore/fork
    очищают активные потоки и сигналы. Ghost выбранной умершей клетки остаётся
    статичным dashed-кольцом + `×` до смены selection и не участвует в
    picking/follow (`ViewFrame`/`picking` не меняются). Активные событийные
    эффекты подавляют дублирующие статичные кольца `STRIKE`/`DAMAGED` только
    для своих клеток.
  - **Ограничения этапа:** толщина/вес bond в `ViewFrame` по-прежнему
    авторитетно приходит из снапшота; VFX пластичности показывает лишь
    одноразовый штрих и текстовый вес, не переписывая `BondInstance`.
    Полный текст эффекта в 10k-сцене доступен через selected/hover, а не для
    каждого видимого потока одновременно.
  - **QA/polish VIT-166:** `VfxPlayer` передаёт `max_flashes_per_cell_per_second`
    (по умолчанию 3/с на клетку, скользящее окно 1000 мс; одинаковый UI-мс —
    один burst) в `FxTimeline`; превышение возвращает
    `FxIngestStatus::SuppressedFlash`, сохраняет dedup и учитывается в
    `stats.flashes_suppressed`/`TimelineCounters`, а `clear_active`/gap/loss
    сбрасывает историю вспышек. Reduced motion статичен для всех видов
    (глифы/направления/`+`/`−`/`×` сохраняются), палитра v1 проходит WCAG AA
    на тёмном фоне. Golden дескрипторов и perf/PHN1-smoke — на стороне
    `vitagene-render` (`tests/fx_goldens.rs`, `fx_accessibility.rs`,
    `fx_performance.rs`, `fx_phenotype_smoke.rs`); desktop QA-тесты
    `vfx_tests.rs` дополнительно проверяют лимит вспышек, 10k-пик (`active=384`,
    `culled=384`, `emitted<=384`), сброс истории на gap/reset и отрисовку VFX
    поверх default + PHN1 phenotype таблицы (`PhenotypeNatural`).
  - **Зум-LOD, подписи и скорость симуляции (post-feedback):** `ViewFrame`
    LOD-уровни (`Lod0`→`Far`, `Lod1/2`→`Mid`, `Lod3/4`→`Near`) передаются в
    `vitagene_render::fx::FxLodTier::from_lod_level`; при отдалении анимации
    упрощаются до стрелок/колец и подавляются на `Far`. Текстовые подписи VFX
    (включая `TRANSFER`/signal detail) показываются только при screen radius
    клетки ≥ 12 px (`FX_LABEL_MIN_SCREEN_RADIUS_PX`); на обычном зуме
    transfer/energy — чисто стрелки/пакеты без подписей. `VfxPlayer`
    масштабирует эффективное время анимации на `speed_numerator /
    speed_denominator` из `BridgeStatus` (0.5× замедляет, 2× ускоряет,
    пауза замораживает, первый кадр после паузы не списывает паузу);
    `TransmissionImpulse` с `due_tick` следует тикам симуляции.

## Тесты и проверка

Тесты используют `gpui` feature `test-support` (`TestApp`/`TestAppWindow`,
offscreen без реального окна/GPU) и детерминированные швы
`VitageneDesktop::from_bridge` / `#[cfg(test)] new_for_test`, инъекцию
`FrameDelivery` и прямой вызов `handle_query_reply` вместо ожидания реального
времени.

Покрытие (`apps/desktop/src/desktop_tests.rs` + модульные тесты):

- window smoke: создание offscreen-окна с `VitageneDesktop`, проверка фокуса,
  источника, состояния и отрисовка (`WorldViewport::prepaint`);
- клавиатура и фокус: Space (toggle на отпускании) vs Space+drag (панорама без
  toggle), `F`, `Home`, `0`, `Esc` и повторный `Esc`, игнорирование
  Ctrl-модифицированных клавиш и горячих клавиш без фокуса корня;
- мышь: hover/click picking по отрендеренному `ViewFrame`, Ctrl+LMB deselection,
  панорама СКМ, wheel zoom и `Ctrl+wheel` (коэффициент шага `0.25`);
- не-цветовые индикаторы состояния/источника/выделения, три пустых состояния
  инспектора, empty-world notice, hover-подсказки, тексты ошибок моста;
- `GetCell`: bounded retry (3 попытки, backoff, отсутствие дублей до срока),
  сохранность выделения на всех этапах, игнорирование устаревшего ответа,
  успешное кэширование и переход в `live committed snapshot`, non-retryable
  ошибка как терминальная до смены кадра/выделения;
- модульные тесты `demo_world` и `sim_bridge`: детерминизм демо-кадров,
  переходы команд, валидация/коалесинг/уведомления, реальный `SimHost` через
  `SchedulerBackend` включая `GetCell`.

Команды (Rust закреплён в `rust-toolchain.toml` — 1.100.1):

```sh
cargo fmt -p vitagene-desktop -p vitagene-render -- --check
cargo check -p vitagene-desktop -p vitagene-render
cargo test -p vitagene-desktop
cargo test -p vitagene-desktop vfx_tests
cargo test -p vitagene-render
cargo test -p vitagene-render --test fx_goldens
cargo test -p vitagene-render --test fx_accessibility
cargo test -p vitagene-render --test fx_performance -- --nocapture
cargo test -p vitagene-render --test fx_phenotype_smoke
UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens
cargo clippy -p vitagene-desktop -p vitagene-render --all-targets -- -D warnings
cargo run -p vitagene-desktop
```

Для запуска на Windows нужны MSVC Build Tools и Windows SDK; release-сборка
GPUI дополнительно требует `fxc.exe` (debug-сборка и тесты `test-support`
обходятся без него).

## Отсоединяемое окно Genome Editor (VIT-134, ADR-0016)

Genome Lab можно открыть в отдельном окне `GenomeEditorWindow`:

- **Pop out** — кнопка `POP OUT` в заголовке Genome Lab, команда палитры
  «Open Genome Editor in a separate window» или `Ctrl+Shift+E`. Overlay в
  главном окне скрывается; в главном окне остаётся компактный баннер
  `Genome Editor is open in a separate window` с кнопками
  `FOCUS EDITOR WINDOW` и `ATTACH TO MAIN WINDOW`.
- **Один экземпляр в процессе.** Повторный вызов команды фокусирует уже
  открытое окно (`activate_window()`), второе не создаётся; если редактор уже
  отсоединён, `Ctrl+Shift+G`/палитра «Open Genome Lab…» активируют его, а не
  открывают overlay.
- **Общее владение сессией.** `DesktopRuntime` — единственный владелец
  `SimBridge`/worker/`FrameSource`, `FramePipeline`, кэша `GetCell`/генома,
  состояния Genome Lab (draft/validation/compare/sandbox/apply) и `UiSession`
  на процесс; сильная ссылка хранится в `App` global
  `DesktopRuntimeGlobal(Entity<DesktopRuntime>)`. Оба окна наблюдают один
  entity (`Context::observe`), поэтому правки, ревизии, валидация,
  compare/sandbox и единый in-flight safe-apply видны в обоих окнах. Второй
  `SimBridge`/`SimHost` не создаётся; validate/compare/sandbox локальны и
  работают при остановленном/недоступном мосте, apply идёт только через
  существующий protocol v2 flow/approval.
- **Жизненный цикл окон.** Закрытие главного окна при открытом редакторе
  сохраняет runtime/мост/черновик: редактор показывает баннер
  `Main window closed · session active` и кнопку `REOPEN MAIN WINDOW`
  (главное окно переоткрывается поверх того же runtime). Reattach (кнопка
  `ATTACH TO MAIN WINDOW` или закрытие редактора при открытом главном окне)
  возвращает overlay с сохранёнными вкладкой, курсором/выделением и
  scroll-offset; при закрытом главном окне reattach сначала переоткрывает его.
  При закрытии последнего окна приложение предлагает сохранить текущий мир.
  «Сохранить» ставит симуляцию на паузу и ждёт подтверждения записи на диск.
  Если запись не удалась, можно повторить попытку или отменить выход.
  Несохранённые правки генома требуют отдельного решения. Пока хост
  применяет геном, выход заблокирован.
- **Настройки → Автосохранение мира.** Доступны интервалы 1, 5, 10 и 15 минут или «Выкл.».
  По умолчанию мир сохраняется через 5 минут работы или 10 000 тиков,
  что наступит раньше. Порог тиков можно отключить отдельно.
  Снимки доступны в разделе «Чекпоинты».
- **Подсказка под кодом.** Высота меняется при перетаскивании верхней
  границы. Двойной щелчок возвращает исходный размер. Длинный текст можно
  прокручивать колёсиком прямо в панели.
- **`WindowOptions`.** Заголовок `VITAGENE · GENOME EDITOR`, `app_id = "vitagene"`,
  минимальный размер 900×600, resizable/minimizable, focus/show, `WindowKind::Normal`;
  bounds восстанавливаются из `UiSession` и зажимаются в `visible_bounds()`
  первичного дисплея, по умолчанию — центрированные 1280×900.
- **`UiSession` (аддитивные ключи `version=1`).** `genome_editor_detached`,
  `genome_editor_tab`, `genome_editor_bounds=<x>,<y>,<w>,<h>`,
  `genome_editor_bounds_state=windowed|maximized|fullscreen`,
  `genome_editor_active_document=<id>`, `genome_editor_recent_count=<n>` и
  `genome_editor_recent_<i>=<path>` (не более 8 путей). Неизвестные ключи
  игнорируются; повреждённые/выходящие за экран bounds дают безопасный дефолт.
  При старте с `genome_editor_detached=true` открывается detached-окно с
  сохранённой вкладкой; черновик в `UiSession` не персистится, поэтому окно
  честно открывается с «No draft loaded» (draft живёт только в памяти сессии).
  При ошибке открытия окна overlay остаётся/возвращается как fallback с явной
  ошибкой.

Ограничения GPUI 0.3 и текущей реализации:

- `TestAppWindow::title()` в GPUI 0.3 возвращает `None` (TODO в исходнике
  крейта), поэтому заголовок/`WindowOptions` проверяются через хелпер
  `genome_editor_window_options` и `Window::window_bounds()`/`observe_window_bounds`.
- В GPUI 0.3 нет межпроцессного single-instance/focus-forwarding API; гарантия
  «одно окно редактора» действует только внутри процесса. Второй процесс — это
  отдельная сессия (выносится в задачу упаковки/запуска).
- Нет нативного confirm-диалога: close-prompt — обычный in-window modal;
  `App::quit()`/ОС-завершение может обойти `on_window_should_close`, поэтому
  `ui_session.txt` пишется синхронно/атомарно при изменениях и в `on_app_quit`.
- `TestAppWindow::simulate_close`/`VisualTestContext::simulate_close` вызывает
  handler без удаления окна; фактическое удаление в тестах — `Window::remove_window()`.
- Главное окно и runtime делят один entity `DesktopRuntime` (главный root-view
  одновременно является runtime-сущностью); detached-редактор — отдельный
  тонкий root-view. В v1 одновременно показывается одна поверхность Genome Lab
  (overlay или окно), поэтому cursor/tab/scroll переносятся через
  `GenomeEditorViewState` при detach/reattach.

## Как устроено окно Genome Lab (VIT-174–179)

В главном и отдельном окнах одна раскладка. При масштабе 100 % навигация
слева занимает 240 px, инспектор справа 310 px. Центральная область с кодом
занимает оставшееся место по ширине и высоте. У каждой панели своя прокрутка.
При ширине рабочей области меньше 1000 px с учётом масштаба «Навигация»
и «Инспектор» открываются по очереди. Открытая панель занимает до 40 %
доступной высоты, чтобы оставались видны код и кнопки отладки.

Верхняя строка объединяет вкладки, выбор режима и меню «Файл» (`Alt+F`).
В меню можно открыть образец, импортировать геном из клетки или выбрать
недавний файл. `Ctrl+S` сохраняет файл, «В черновик» фиксирует ревизию
для проверки. `Alt+1`…`Alt+5` переключают режимы. В нижней строке высотой
24 px при 100 % видны состояние проверки, число инструкций, короткий
отпечаток, состояние файла и последнее сообщение. Щелчок или `Alt+I`
открывает пояснения и список проблем с переходом к строке.

В песочнице (`Alt+4`) шаг исполняет до одной инструкции в изолированной
GeneVM. Код и список генов подсвечивают последнюю исполненную команду
актуальной ревизии. Справа видны причина остановки, топливо, флаги,
регистры, память и трасса. Для живого мира шаг по-прежнему измеряется
тиками. Подробнее в [контракте отладчика](../../docs/13-debugger-contract.md).

Навигация левой панели (VIT-175) использует `OutlinePanelModel` и
`OPCODE_DESCRIPTORS`: секция `GENES` показывает вертикальный список блоков
`GENE` с именем/индексом, `PRIORITY`, `COST`, числом инструкций/слов,
фильтром и подсветкой гена последнего шага текущего sandbox; клик/Enter
переводит редактор на строку гена. Секция `OPCODES` фильтрует 45 ISA-опкодов
по мнемонике/операндам/описанию/категории EN/RU, показывает номер, категорию
и подсказку с операндами/кодированием; клик/Enter вставляет шаблон из
`opcode_instruction_template` в курсор одной undo-транзакцией (без
документа/во время apply — disabled). Эталонные геномы G0…G22 остаются
компактной вертикальной секцией без горизонтального wrap-ряда; `Ctrl+Shift+O`
Outline сохранён, узкие drawers показывают те же секции.

Правая колонка инспектора Genome Lab (VIT-176) использует компактный
`phenotype_inspector_compact` вместо растянутого `metric_row`: 64 px превью
клетки (цвет, форма мембраны `Round/Wavy/Lobed/Rod/Polygon`, толщина стенки
из `wall_thickness_ratio()`, нейтральный default без PHN1), swatch + RGB,
глиф/класс формы, key-value карточки с фиксированным ключом 112 px,
`ProgressBar` толщины, короткий 8-символьный digest с кнопкой Copy (в
буфер копируется полный 64-символьный digest, полное значение в
tooltip/aria), и раскрываемый Details (`InspectorSection`) с cassette hex,
raw Q16.16 полями, архетипом, default notice и caveats. Общий
`phenotype_block` HUD Inspector не изменён.

## Документы и файлы Genome Editor (VIT-130)

Genome Lab (и overlay, и detached-окно) работает как многодокументный
workspace с общим для обоих окон состоянием в `DesktopRuntime`:

- **Вкладки документов.** Модель `GenomeLabWorkspace`/`GenomeTab` в
  `genome_lab/tabs.rs` хранит на вкладку `DocumentTabId`, заголовок, путь,
  происхождение (`DocumentOrigin`), сохранённый baseline, независимый
  `GenomeLabState` (draft FSM/ревизия/буфер/validation/compare/sandbox/apply)
  и per-tab `selection`/`scroll` (курсор живёт в документе). Активная вкладка
  общая для overlay и detached-окна; `Ctrl+Tab`/`Ctrl+Shift+Tab`, клик по
  вкладке и кнопка `✕` переключают/закрывают вкладки. Новый документ/файл
  открывается новой вкладкой и не уничтожает буфер других вкладок.
- **Dirty-статус и guard.** Глиф + текст (`● unsaved`/`○ saved`, строка
  `⚠ unsaved changes`/`✓ saved`), а также заголовок detached-окна
  (`VITAGENE · GENOME EDITOR · <title> ● — <path>`). Закрытие dirty-вкладки
  показывает in-window prompt `Cancel / Discard and close / Save and close`;
  `Save and close` сохраняет файл (или просит путь через Save As), ошибки не
  теряют данные. Dirty-вкладка (включая фоновые) также учитывается при
  закрытии последнего окна. Закрытие overlay данные не теряет — вкладки живут
  в runtime до выхода/закрытия вкладки. При открытом/выполняющемся safe-apply
  переключение/закрытие/новые документы блокируются честным статусом.
- **Шаблоны.** `Templates` в тулбаре (`New from template`) открывает выбор
  встроенных детерминированных шаблонов `minimal` (`GENE Idle / HALT / END`)
  и `phototroph` (embedded `assets/genomes/reference/g0_phototroph.asm`); новый tab
  создаётся как draft с немедленной официальной валидацией, EN/RU-подписи.
- **Open/Save/Save As `.asm`.** Диалоги — реальные GPUI 0.3
  `App::prompt_for_paths` / `prompt_for_new_path` (oneshot receiver ждётся в
  `cx.spawn`); IO вынесен за `GenomeFileIo` (`StdFileIo` — атомарная запись
  sibling temp + rename, лимит `MAX_ASM_FILE_BYTES = 1 MiB`, строгий UTF-8,
  `std::fs`). Расширение `.asm` проверяется/добавляется кодом (в GPUI 0.3 у
  `PathPromptOptions` нет фильтра расширений — честное ограничение платформы).
  Save коммитит буфер в новую draft-ревизию и запускает валидацию
  (`expected_revision`), затем пишет файл; при ошибке записи baseline/dirty не
  сбрасываются. Save As всегда спрашивает новый путь. Recent-пути (dedup,
  лимит 8) и id активной вкладки пишутся в `UiSession` аддитивно; содержимое
  черновиков не персистится.
- **Канонический `.vgen`.** Export собирает текущий `.asm` через публичный
  `vitagene_genome::assemble_to_bytes` только при валидной ревизии; при
  ошибке/невалидном asm показывает диагностику и ничего не пишет. Import
  читает `.vgen` с лимитом `MAX_GENOME_BYTES` (128 KiB), валидирует
  `Genome::decode`/`validate`, дизассемблирует и проверяет round-trip
  `assemble(disassemble(bytes)) == bytes`; в новый tab попадает `.asm`-draft,
  canonical bytes/digest сохраняются в `BaseGenome`.
- **Импорт из клетки/библиотеки.** «Import selected cell» использует только
  read-only `GetCell`/`GetGenome`-flow выбранной клетки (импорт откладывается
  до ответа `GetGenome`; без выбранной клетки/данных — честная ошибка) и
  открывает новый tab, не меняя мир/выделение/active draft. Кнопки библиотеки
  `G0…G22` открывают эталонный геном в новой вкладке
  без автоматического apply. Импорт не мутирует мир, RNG и `state_hash`.
- **Горячие клавиши и палитра.** На активной поверхности Genome Lab (overlay
  или detached): `Ctrl+N` — новый пустой tab, `Ctrl+O` — Open `.asm`,
  `Ctrl+S` — Save (коммит+валидация; без пути — Save As prompt), `Ctrl+Shift+S`
  — Save As, `Ctrl+W` — закрыть активную вкладку (с dirty guard),
  `Ctrl+Tab`/`Ctrl+Shift+Tab` — переключение вкладок; `Ctrl+C/V/Z` и обычный
  ввод остаются редактору. В command palette добавлены Open/Save/Save As,
  New from template, Import/Export `.vgen`, Import selected cell, Close tab.
- **Тестируемость.** `GenomeFileIo` позволяет подменить IO в unit-тестах;
  GPUI-пути диалогов проверяются через `TestAppContext::simulate_path_prompt_response`
  / `simulate_new_path_selection`. Тесты документов/файлов —
  `apps/desktop/tests/unit/genome_editor_documents_tests.rs`.

## Ограничения текущего этапа

- Тесты `test-support` работают offscreen: они проверяют CPU-раскладку,
  `prepaint`/отрисовку, обработчики ввода и переходы состояния, но **не**
  проверяют реальное создание платформенного окна, GPU-композицию/шейдеры,
  доставку ОС-событий (Win32), IME/буфер обмена и фактическую плавность 30 Гц.
- `DemoFrameBackend` — только явный fallback для тестов/ошибки старта scheduler;
  он не поддерживает `GetCell` и другие read-only запросы.
- Поля читаются через `GetField`. Трассировка и точки останова относятся к
  завершённым тикам. Для отсутствующих сведений о сенсорах и результатах
  действий интерфейс показывает недоступность данных.
- Multi-select и Shift+drag рамка не реализованы; выбор одиночный.
- Поле `FrameCellV1.energy_q16_16` содержит энергию в единицах Q16.16.
  Для длины полосы инспектор делит её на ёмкость из конфигурации текущего
  мира. При неизвестной ёмкости показывается только значение.
- Задержка повторов `GetCell` привязана к `Instant` и проверяется с внедрённым
  временем; реальный тайминг рабочего потока в offscreen-тестах не измеряется.

Спецификация: [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md),
решение: [`ADR-0001`](../../docs/adr/0001-gpui-as-visual-shell.md).

## Genome Lab Editor integration (VIT-136)

Genome Lab (overlay и detached `GenomeEditorWindow`) использует общий
GPUI-viewport `EditorViewport` из `vitagene-ui-editor` поверх headless
`EditorDocument`/`EditorViewModel` из `vitagene-genome-editor`; legacy
плоский текст в `genome_lab_ui/editor.rs` заменён на реальный редактор.
Один `Entity<EditorViewport>` и integration-state (`LabEditorState` в
`genome_lab_ui/editor_surface.rs`) живут в общем `DesktopRuntime`, поэтому
правки, выделение, undo-история и вкладки синхронизированы между overlay и
detached-окном (v1 показывает одну поверхность за раз по ADR-0016).
Авторитетные draft-ревизии, validation, compare, sandbox и apply остаются в
`GenomeLabState`/`vitagene-genome-lab`; редактор только зеркалирует
`edit_buffer`/`editor_document` и коммитит через существующий
`commit_buffer`/`save_and_validate`/safe-apply flow. Мир, `SimBridge`, RNG и
`state_hash` не затрагиваются.

### Что подключено

- **Viewport/editing pipeline.** `EditorViewport` (`vitagene-ui-editor`)
  рендерит только видимые строки (canvas + shaped text), поддерживает
  click/drag/double/triple-click, колесо, focus ring и key context
  `GenomeEditor`. Ввод идёт через core `TextBuffer`/`EditorDocument`:
  символы, Backspace/Delete, Enter с auto-indent, Tab/Shift+Tab, стрелки/
  Home/End/PageUp/PageDown/Ctrl+стрелки, Shift-выделение, Ctrl+A/C/X/V через
  GPUI `ClipboardItem`/`read_from_clipboard`/`write_to_clipboard`,
  multi-line paste, Ctrl+Z/Y/Shift+Z. Реализован `EntityInputHandler`:
  `text_for_range`, `selected_text_range`, `marked_text_range`,
  `replace_text_in_range`, `replace_and_mark_text_in_range` (preedit),
  `unmark_text` (commit), cancel preedit пустым preedit, bounds/point.
  Undo/redo, auto-indent, auto-pairs `[`/`]` и skip-over идут одной
  транзакцией core. Редактор синхронизирует `GenomeLabState.edit_buffer`,
  cursor/selection/scroll и `EditorDocument` (revision/dirty/binding), а
  stale validation отклоняется через `EditorDocument::accept_validation_revision`
  без отката буфера. `Ctrl+S`/validate коммитят viewport-правки как новую
  draft-ревизию.
- **Live diagnostics и Problems.** `DiagnosticsEngine` наблюдает ревизию
  документа и валидирует по debounce (150 мс core; тики по кадрам runtime,
  `should_schedule_frame` учитывает pending, плюс явный `lab_editor_flush_diagnostics`
  для тестов/repair-действий). Снимок раскладывается в `ProblemsModel` в
  секции Problems: счётчики errors/warnings/info и отдельно structural/runtime,
  non-color глифы `✕/⚠/✎` + EN/RU подписи severity/category, пустые
  состояния `Проблем нет`/`Нет подходящих проблем`. Клик/Enter/стрелки
  выбирают диагностику и переходят к span (`reveal_in_view_model` +
  `scroll_to_diagnostic`); quick-fix picker показывает guard-verified
  `QuickFix` и применяет выбранный через `apply_quick_fix` одной
  undo-транзакцией, после чего обновляются live diagnostics, validation и
  draft (undo возвращает исходник). Structural errors и runtime warnings не
  смешиваются.
- **Find/Replace и навигация.** `FindReplaceModel` + inline-поля ввода:
  `Ctrl+F` найти, `Ctrl+H` заменить, `F3`/`Shift+F3` следующий/предыдущий,
  `Ctrl+Alt+Enter` заменить всё (одна undo-транзакция), кнопки
  prev/next/replace/replace-all/close. Go-to-line `Ctrl+G` (`N`/`N:M`,
  `N : M`, `N M`, ошибки Empty/InvalidSyntax/InvalidNumber показываются
  честно). Outline `Ctrl+Shift+O` на `OutlinePanelModel`/core outline:
  список символов с non-color маркером `›`, выбор/Enter/клик переходят к
  символу. Line ops/comment/brackets из core `navigation::power_tools`:
  `Shift+Alt+Down` duplicate line, `Ctrl+Shift+D` duplicate selection,
  `Alt+Up/Down` move line, `Ctrl+Shift+K` delete line, `Ctrl+/` toggle
  comment, `Ctrl+Shift+\` match bracket; auto-pairs на вводе `[`/`]` и
  auto-backspace пустой пары. Folding-команды (`Ctrl+Shift+[`,
  `Ctrl+K Ctrl+0`, `Ctrl+K Ctrl+J`) обновляют `FoldingModel` и показывают
  non-color статус количества свёрнутых диапазонов; отрисовка свёрнутых строк
  честно помечена как integration B.
- **Formatter.** `Shift+Alt+F` / кнопка FORMAT / пункт палитры вызывают
  `Formatter::apply_to_document` (одна undo-транзакция). Format on Save
  (`format_on_save = true`) выполняется перед коммитом/сохранением `.asm`,
  export `.vgen` и no-path Save: guard `assemble_to_bytes` проверяет
  байтовую эквивалентность; при `InvalidSource`/semantic mismatch документ не
  меняется, показывается честное EN/RU-уведомление, а сохранение продолжается
  с исходным текстом. При успехе канонический текст сохраняется/экспортируется
  без изменения bytes генома.
- **Палитра и шорткаты.** Для всех записей `POWER_TOOLS_COMMANDS` и
  дополнительного `editor.formatDocument` (`Shift+Alt+F`) добавлены
  `PaletteAction`-варианты и пункты command palette (EN/RU, поиск по обоим
  языкам, shortcut-подсказки); все исполняемы и маршрутизируются в
  `handle_lab_editor_shortcut` с открытием поверхности Genome Lab. В
  viewport-фокусе шорткаты обрабатываются до главного окна и не утекают в
  него; `Space`, `F`, `Home`, `0`, `Esc` главного окна не перехватываются,
  когда фокус в текстовом поле редактора (единое исключение — глобальный
  `Ctrl+Shift+P` палитры). `Ctrl+S/Shift+S`, `Ctrl+O/N/W`, `Ctrl+Tab` из
  редактора вызывают существующие file/tab операции. EN/RU ключи добавлены в
  `i18n/en_6.rs`/`ru_6.rs` с полным паритетом.

### Шорткаты редактора (фокус в viewport)

| Команда | Шорткат |
| --- | --- |
| Find / Replace | `Ctrl+F` / `Ctrl+H` |
| Find next / previous | `F3` / `Shift+F3` |
| Replace all | `Ctrl+Alt+Enter` |
| Go to line | `Ctrl+G` |
| Outline | `Ctrl+Shift+O` |
| Toggle fold / fold all / unfold all | `Ctrl+Shift+[` / `Ctrl+K Ctrl+0` / `Ctrl+K Ctrl+J` |
| Duplicate line / selection | `Shift+Alt+Down` / `Ctrl+Shift+D` |
| Move line up / down | `Alt+Up` / `Alt+Down` |
| Delete line | `Ctrl+Shift+K` |
| Toggle line comment | `Ctrl+/` |
| Match bracket | `Ctrl+Shift+\` |
| Format document | `Shift+Alt+F` |
| Save / Save As / Open / New tab / Close tab / cycle tabs | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+O` / `Ctrl+N` / `Ctrl+W` / `Ctrl+Tab`,`Ctrl+Shift+Tab` |
| Undo / redo / cut / copy / paste / select all | `Ctrl+Z` / `Ctrl+Y`,`Ctrl+Shift+Z` / `Ctrl+X` / `Ctrl+C` / `Ctrl+V` / `Ctrl+A` |

### Ограничения и handoff для VIT-137 (integration B)

- Folding подключён к `FoldingModel`/командам/статусу, но painter
  `EditorViewport` пока рисует все строки без скрытия свёрнутых диапазонов и
  placeholder-строк; визуальный рендер свёрток и folding-gutter — в
  integration B. Bracket highlight при caret-visual также остаётся на B
  (сейчас `matchBracket` переводит курсор к парной скобке).
- Problems-панель и quick-fix picker отрисованы в desktop поверх
  `ProblemsModel` (не встроен отдельный `ProblemsPanel` entity) ради
  интеграции с focus/jump/quick-fix применением к общему viewport; виджет
  `ProblemsPanel` остаётся доступен в `vitagene-ui-editor`.
- Find/Replace и go-to-line используют лёгкие inline-поля (`LabInput`) с
  append/Backspace/Enter/Escape/Ctrl+V; курсор-навигация внутри поля и
  IME-композиция в этих полях не реализованы (в самом viewport IME работает).
  Визуальный preedit-оверлей в viewport не рисуется (preedit хранится в core
  `Composition`, commit/cancel/undo корректны); UI-отрисовка preedit — B.
- `Format on Save` работает для валидного ассемблера; невалидный/неэквивалентный
  исходник не переписывается и только получает уведомление. Режим toggle
  format-on-save в настройках UI пока не вынесен (политика включена).
- Не реализованы IntelliSense-попапы (completion/hover/signature/goto),
  Genome Explorer, multi-cursor, горизонтальный скролл/soft-wrap и
  виртуализация Problems-списка сверх лимита `MAX_LAB_PROBLEM_ROWS = 96`.
  Это handoff для VIT-137 (integration B) и последующих карточек.
- Тесты `test-support` offscreen не проверяют реальное платформенное IME-
  окно ОС и системный clipboard вне GPUI test-support; data-level
  `EntityInputHandler`/clipboard покрыты `crates/ui/editor/tests/gpui_input.rs`
  и desktop-тестами через `TestApp`.

## VIT-137: IntelliSense, folding-рендер, bracket highlight и Genome Explorer

Вкладка/состояние IntelliSense живут в общем `Entity<EditorViewport>` из
`vitagene-ui-editor`, поэтому одинаково работают в overlay Genome Lab и в
отсоединённом `GenomeEditorWindow` (общий `DesktopRuntime`/одна поверхность по
ADR-0016). `apps/desktop` только передаёт язык (`EditorViewport::set_language`)
и маршрутизирует новые команды палитры; мир, `SimBridge`, RNG и `state_hash`
не затрагиваются.

### IntelliSense (`EditorViewport`, оба окна)

- **Completion popup.** `Ctrl+Space` (`EditorShortcut::Completion`, пункт
  палитры «Show completions») открывает `CompletionSession` через
  `CompletionProvider::start_session_with_trigger(Explicit)`. Auto-trigger
  срабатывает при вводе идентификатора/`.`/`:` (Automatic) и не открывается в
  комментариях/строках (`CompletionContext::{Comment,StringLiteral}`). Popup
  абсолютно позиционирован у курсора, зажат в границы viewport (`place_popup`),
  показывает окно из `COMPLETION_POPUP_MAX_ROWS = 8` строк с индикаторами
  `▲/▼`, non-color глифы kind, выделение `›`, detail и documentation панель
  (`current_detail`/`current_documentation`). Клавиатура:
  Up/Down/PageUp/PageDown/Home/End двигают выбор, Tab/Enter принимают, Esc
  отменяет; клик по строке принимает, клик вне/потеря фокуса/смена вкладки
  закрывают popup.
- **Фильтрация и commit_chars.** Символы продолжают вводиться в документ, а
  сессия пересоздаётся через провайдер по новому префиксу (без дублей);
  `commit_chars` выбранного элемента принимают элемент и вставляют символ.
- **Accept и сниппеты.** `CompletionAcceptance::apply` применяется одной
  undo-транзакцией; selection ставится на первый tab-stop; `Tab`/`Shift+Tab`
  переходят по tab-stop'ам сниппета. Undo возвращает исходный текст одной
  транзакцией. IME-композиция подавляет popup/hover; auto-pairs и undo/redo
  продолжают синхронизировать draft mirror.
- **Hover.** Движение мыши над токеном (дедупликация по offset без спама)
  вызывает `HoverProvider::hover_info`; tooltip показывает non-color глиф и
  локализованный kind + plain/markdown-секции, не перехватывает клики и
  скрывается при движении на пустое/уходе мыши (`.on_mouse_exit`)/Esc/скролле/
  drag/редактировании.
- **Signature help.** При движении курсора/вводе в строке инструкции/директивы
  вызывается `HoverProvider::signature_help`; компактная панель внизу viewport
  показывает label, параметры с non-color маркером `▸`, подчёркиванием и
  явной подписью `active` + `active_hint`/required/optional; в комментарии/
  пустой строке панель скрывается.
- **Go-to-definition / references.** `F12` и `Ctrl+Click` вызывают
  `definitions` (0 — честное уведомление `No definition found`; 1 — переход
  selection+scroll; несколько/ambiguous — mini-picker выбора). `Shift+F12`
  вызывает `references` и открывает picker со строкой `line:column`, kind и
  preview; Up/Down/Home/End/Enter/клик переходят, Esc закрывает. Уведомления
  и подписи EN/RU через `EditorAssistantStrings`; переход к скрытой fold-строке
  разворачивает её.

### Folding-рендер и bracket highlight

- `FoldingModel` встроен в `EditorViewModel`/`EditorStateCore`:
  `visible_display_rows`, `display_row_for_line`, `fold_toggle_line_at`,
  `fold_all/unfold_all/toggle_fold_at_line/offset`; folding-preserving rebuild
  сохраняет свёрнутые `GENE`/comment-блоки при правках. `EditorViewport`
  рисует только видимые display-rows: у свёрнутого заголовка показывается
  placeholder-summary (`… N lines · GENE Name …`), в gutter — non-color
  `▾`/`▸` (клик по индикатору переключает fold). Hit-testing, scroll,
  ensure/goto скрытой строки разворачивают диапазон; диагностики/gutter
  остаются на видимых строках. `Ctrl+Shift+[`, `Ctrl+K Ctrl+0`,
  `Ctrl+K Ctrl+J` реально меняют видимые строки и зеркалируют
  `lab_editor.folding`.
- Bracket matching подсвечивает пару `[`/`]` (`bracket_highlight_spans` в
  модели, `bracket_highlight_for_offset`) фоном и сплошным underline в painter,
  игнорируя комментарии; `Ctrl+Shift+\` по-прежнему переводит курсор к паре.

### Вкладка Genome Explorer (overlay + detached)

- `GenomeLabTab::Explorer` добавлена в `GenomeLabTab::ALL` и рендерится в
  overlay и `GenomeEditorWindow` через общий `genome_lab_explorer_tab`;
  `UiSession` сохраняет вкладку `explorer`.
- `Entity<ExplorerPanel>` (`ExplorerModel`) живёт в общем
  `LabEditorState`/`DesktopRuntime`; `sync_lab_editor`/`pull_lab_editor_document`
  перестраивают модель из текущего `edit_buffer` при правках, загрузке и
  смене вкладок. Доступны три представления (Assembly / Raw words /
  Bit-fields), `uniform_list`-виртуализация, EN/RU строки, hex/dec/bin
  (`NumberFormat`), non-color предупреждение unknown opcode, descriptor
  summary и inline-правка слова/поля (opcode/rd/ra/rb/imm14, signed imm14).
- **Синхронизация выделения.** Клик по строке/слову/полю эмитит
  `ExplorerPanelEvent::SelectionChanged`; desktop ставит caret/scroll в общем
  viewport (с guard `suppress_explorer_sync` без циклов). Движение курсора в
  редакторе вызывает `select_source(offset)` и обновляет Explorer, не сбрасывая
  выбранное слово/поле, пока caret остаётся в его span.
- **Патч слова.** Inline-edit создаёт `PatchResult`; `ExplorerPanelEvent::
  EditCommitted` применяет edits к общему `EditorDocument` одной
  undo-транзакцией (`PatchResult::apply_to_document`), затем
  `pull_lab_editor_document` зеркалирует `edit_buffer`/draft, очищает stale
  validation/compare/sandbox/apply (`invalidate_derived_after_buffer_patch`),
  прогоняет diagnostics и пересобирает Explorer. Unknown opcode сохраняется
  как `.word 0xXXXXXXXX` с предупреждением в статусе/уведомлении; undo/redo
  возвращают буфер и Explorer в согласованное состояние. Для revision guard
  сохранён и покрыт тестом `GenomeLabState::patch_word(expected_revision, gene,
  pc, expected_word, new_word)` (`StaleRevision`/`StaleWord`).

### Команды палитры и тесты

- В `POWER_TOOLS_COMMANDS`/палитру добавлены `editor.completion` (`Ctrl+Space`),
  `editor.gotoDefinition` (`F12`), `editor.findReferences` (`Shift+F12`) и
  `settings.genome_explorer_tab`; EN/RU ключи в `i18n/en_6.rs`/`ru_6.rs`.
- Тесты: `crates/ui/editor/tests/assistant_folding.rs` (folding
  rows/placeholder/hit-test/gutter click, bracket spans/paint, completion
  open/filter/nav/accept/commit_chars/snippet tab-stops/cancel/comment
  suppression, hover/signature/F12/Ctrl+Click/Shift+F12, ambiguous picker) и
  desktop `genome_editor_integration_tests.rs` (folding-шорткаты, IntelliSense
  overlay↔detached, Explorer views/selection sync/unknown-opcode patch/undo/
  guards, новые пункты палитры). Полный workspace-gate выполняет
  оркестратор; целевые команды:
  `cargo fmt -p vitagene-desktop -- --check`, `cargo check -p vitagene-desktop`,
  `cargo test -p vitagene-desktop`, `cargo test -p vitagene-ui-editor`,
  `cargo clippy -p vitagene-ui-editor --all-targets -- -D warnings`,
  `cargo clippy -p vitagene-desktop --all-targets --no-deps -- -D warnings`.

Ограничения VIT-137: hover срабатывает при смене токена под курсором (без
отдельного таймера debounce); tooltip рисует упрощённый markdown (заголовки/
строки, без вложенной разметки); completion popup и picker показывают окно из
8 строк (прокрутка стрелками/кликом, без wheel-скролла внутри popup);
signature-панель закреплена внизу viewport, а не следует за курсором;
Explorer bit-fields показывает поля выбранного слова (не таблицу всех слов);
inline-редактор Explorer не поддерживает IME/перемещение каретки; горизонтальный
скролл/soft-wrap и визуальный preedit-оверлей остаются вне объёма.

### Доступность (VIT-118)

GPUI 0.3 встроенный AccessKit подключён к реальному дереву окна:
`src/a11y_ui.rs` ведёт стабильные focus-handle, детерминированный tab-order
(top bar → rail → timeline → inspector → onboarding → viewport) и модальную
ловушку (фоновые контролы не tab-stop; `Tab`/`Shift+Tab` ходят по контролам,
`Enter`/`Space` активируют через встроенный keyboard-click GPUI). Все
интерактивные контролы имеют роль/имя/состояния и focus-ring 2 px cyan;
overlay-карточки — `Role::Dialog`, live-регион `Role::Status` (`Polite`,
`LiveAtomic`) анонсирует Running/Paused/Error, FrameGap, TraceDropped,
Intervention и breakpoint; `disabled`/`live`/`modal` добавляются прозрачной
Element-обёрткой (fluent API `Div` в GPUI 0.3 их не отдаёт). Headless-тесты
`tests/unit/accessibility_tests.rs` читают `debug_a11y_tree_json` и проверяют
дерево, состояния, порядок фокуса, ловушку, keyboard-only Settings/Wizard/
Palette/overlays, CVD/контраст. Ограничения: это не сертификация WCAG/
экранных дикторов; отладочный JSON не сериализует `disabled`/`live`/`modal`
(зеркало флагов проверяется отдельно); legacy `line` (#183042) имеет контраст
1.48:1 к фону вьюпорта; `minimap-map` — указательный контрол с клавиатурной
альтернативой во вьюпорте; отсоединённое окно Genome Editor использует
авто-focusable кнопки, но не модальную ловушку (отдельное окно ОС).

## Левый рельс: иконки и тултипы справа (VIT-194)

- В `src/shell/chrome_top.rs` `RailAction::ALL` перечисляет шесть реальных
  кнопок rail в прежнем порядке (`rail-genome-lab`, `rail-checkpoints`,
  `rail-timeline`, `rail-world-browser`, `rail-interventions`,
  `rail-ai-activity`). Внутри квадратной кнопки (`metrics.rail_button_size()`,
  ≥24 px) рендерится только компактный глиф `vitagene_ui_kit::Glyph`; полное
  локализованное имя (`rail.*` в EN/RU) находится в `aria_label` и tooltip,
  поэтому длинный «Genome Lab» больше не обрезается в кнопке.
- Декоративные заглушки `W`/`L`/`S` удалены; каждая кнопка открывает свой
  overlay, сохраняет `aria_toggled`, focus-ring 2 px cyan, `Click`/`Focus`
  действия и прежний tab-порядок.
- Rail-tooltip — не pointer-anchored tooltip GPUI, а временный `anchored`
  слой справа от панели (`anchored().position_mode(Local)`,
  `Anchor::LeftCenter`, `snap_to_window_with_margin`), который показывается
  на hover или keyboard focus и скрывается при уходе/открытии overlay. Слой
  не участвует в раскладке и проверен на 1024×576 при масштабе UI 100/125/150%
  (bounds справа от `left-rail` и внутри окна).
- Тесты: `accessibility_tests` (имена, `aria_toggled`, hit-area, hover/focus
  bounds), `tooltips_tests` (EN/RU полные имена и уникальные компактные
  глифы), `game_ux_tests` (каталог `RailAction`, отсутствие мёртвых `W`/`L`/`S`).

## Leaderboard / Hall of Fame overlay (VIT-142)

Read-only рейтинг клеток, геномов и линий из `vitagene-ui-leaderboard` встроен
в desktop overlay без изменения мира, RNG, `revision` и `state_hash`.

- **Overlay и фокус.** `Overlay::Leaderboard` (`src/leaderboard_ui.rs`) живёт в
  общем `modal_backdrop`: карточка `leaderboard-overlay` (`Role::Dialog`,
  `aria_label`/`aria_description` из `leaderboard.title`/`leaderboard.subtitle`)
  содержит `Entity<LeaderboardPanel>`. `sync_a11y_overlay_focus` ставит
  начальный фокус на панель, поэтому `Tab`/стрелки/`Enter`/`Space`/`Escape`
  работают внутри неё; `Escape` закрывает overlay и возвращает фокус на
  `vitagene-root`. Язык панели синхронизируется при открытии, `set_language` и
  `Ctrl+Shift+L`.
- **Транспорт v2.** `LeaderboardDesktopState` хранит `Entity<LeaderboardPanel>`,
  `pending: BTreeMap<u128, u64>` (bridge `request_id` → model `request_id`),
  входящие ответы и подписки. `handle_v2_reply` перехватывает ответы с
  известным `request_id` и складывает их в очередь; `leaderboard_drive(cx)`
  вызывается из `on_animation_frame` после `poll_bridge` (а также при
  открытии/закрытии и из keyboard-fallback): подаёт committed snapshot в
  `update_live_snapshot`, применяет ответы, вызывает `poll_refresh`, забирает
  `take_requests()` и отправляет `payload` через `SimBridge::v2_query`.
  `SchedulerBackend::apply_v2_query` использует
  `payload.query_id().protocol_minor()` (minor 2 для `GetGenomeLeaderboard`) и
  проецирует `CellScorecard`/`GenomeLeaderboard`/`GenomeScorecard` в
  `V2BridgeResult::Leaderboard(Box<LeaderboardPageV1>)`. Событие
  `LeaderboardRequestsQueued` выставляет `poll_requested`; пока панель в
  `Loading` (включая throttled refresh) или есть in-flight запросы,
  `leaderboard_has_pending_work()` участвует в `should_schedule_frame`.
- **Ошибки и устаревание.** В Live `StaleSnapshot`/`StaleEpoch`/
  `RevisionConflict`/`Busy` → `accept_transient_stale` (без терминального
  `Error`, повтор с throttling); в Frozen — `Error` (без перепривязки снимка).
  `CheckpointUnavailable`/`UnsupportedVersion` (включая demo bridge) →
  `Unavailable` с причиной; неожиданный вариант результата → `accept_error` с
  `leaderboard.unexpected_reply`; строки не выдумываются.
- **Палитра и хоткей.** Пункт `leaderboard.open` (`PaletteAction::OpenLeaderboard`,
  группа Action, доступность Available, EN/RU title/detail и поиск по обоим
  языкам) и глобальный `Ctrl+Shift+H` (`matches_shortcut`, включая фокус внутри
  панели/полей) открывают или закрывают overlay; хоткей добавлен в
  `HELP_SHORTCUTS` (`help.shortcut.leaderboard`).
- **Действия.** `LeaderboardAction::Close` закрывает overlay. `OpenGenomeLab`
  выбирает живую клетку из кадра (если есть), запрашивает геном
  (`request_genome_view`) и открывает Genome Lab. `ShowOnTimeline` выбирает и
  центрирует живую клетку либо показывает notice
  `leaderboard.notice.timeline_cell_missing`, затем открывает Timeline.
  `ShowInLineage` открывает World Browser на вкладке Lineage и вызывает
  `world_browser_select_node_action`; если линия уже загружена и узла нет —
  notice `leaderboard.notice.lineage_missing`. `FollowCell` для живой клетки
  выбирает её и включает follow (или центрирует, если follow уже активен),
  иначе показывает `leaderboard.notice.follow_unavailable`. Все действия меняют
  только UI-навигацию, не симуляцию.
- **Тесты и проверки.** `tests/unit/leaderboard_tests.rs` (4 теста): каталог
  EN/RU, палитра/хоткей/help, overlay + a11y-дерево/focus trap/язык, реальный
  `SimBridge::spawn_scheduler_with_config` (frozen/live, пагинация, сортировка,
  фильтры, compare/detail, PHN1-превью, действия), demo-backend →
  `Unavailable`. Полный набор desktop-тестов — 199. Команды:
  `cargo fmt -p vitagene-desktop -p vitagene-ui-leaderboard -- --check`,
  `cargo test -p vitagene-ui-leaderboard -p vitagene-desktop --no-fail-fast`,
  `cargo clippy -p vitagene-desktop -p vitagene-ui-leaderboard --all-targets
  -- -D warnings`, `cargo check --workspace`,
  `dotnet run --file scripts/check-doc-links.cs`.
- **Ограничения.** Demo-backend не исполняет v2-запросы и честно показывает
  `Unavailable`; desktop показывает только committed-снимок и не подменяет
  ответы хоста локальной агрегацией (Lineages/Genomes идут штатным
  `GetGenomeLeaderboard`); compare без вердикта, censored/partial помечаются
  caveat-ами; поиск локален по загруженным страницам; `OpenGenomeLab` для
  мёртвой клетки не меняет selection, а только открывает геном; frozen-ошибка
  требует ручного Refresh или переключения в Live.

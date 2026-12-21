# ADR-0016: Отсоединяемое окно Genome Editor и владение общей desktop-сессией

- **Статус:** Accepted
- **Дата:** 2026-12-19
- **Связанные документы:** [06-interface-gpui.md](../06-interface-gpui.md) (§6.10),
  [13-debugger-contract.md](../13-debugger-contract.md) (§13.14),
  [02-architecture.md](../02-architecture.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [persistence-spec.md](../persistence-spec.md),
  [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [ADR-0001](0001-gpui-as-visual-shell.md),
  [ADR-0002](0002-headless-deterministic-simulation.md),
  [ADR-0008](0008-simulation-gateway-v1.md),
  [ADR-0010](0010-distribution-ready-invariants.md),
  [ADR-0011](0011-synapse-agent-access-and-skills.md),
  [ADR-0012](0012-external-interventions-and-provenance.md),
  [ADR-0015](0015-genome-editor-core-crates.md)
- **Связанные карточки:** VIT-133 (этот ADR), VIT-134 (реализация detachable
  Genome Editor window), VIT-123/VIT-124/VIT-125/VIT-126 (editor core/UI —
  границы, не затрагиваемые этим ADR).

## Контекст

На 2026-12-19 Genome Lab — это модальный overlay внутри единственного окна
`VitageneDesktop` (`apps/desktop/src/main.rs`):

- `main()` открывает одно окно через `cx.open_window(WindowOptions { ... }, |window, cx| cx.new(|cx| VitageneDesktop::new(window, cx)))`
  с `QuitMode::LastWindowClosed` и bounds `1680×1000`.
- `VitageneDesktop` (root `Entity`) владеет `SimBridge` (`bridge: SimBridge`),
  `FramePipeline`, кэшем выбранной клетки/генома, debugger-состояниями,
  `GenomeLabState`, `ReferenceLibrary`, `PendingLabApply` и `UiSession`
  (`apps/desktop/src/main.rs`, `shell/construct.rs`).
- Genome Lab включается `Overlay::GenomeLab` (`UiSession::open_overlay`) и
  рисуется как дочерний overlay-элемент в `shell/render.rs` → `overlay_view` →
  `shell/overlays_wizard.rs` → `genome_lab_ui/overlay.rs`. Карточка ограничена
  `w(relative(0.9))`, `max_w(scaled_rem(1320.0))`, `max_h(scaled_rem(920.0))`
  и `overflow_y_scroll()`: редактор, Compare, Sandbox и Safe Apply делят одно
  тесное полотно, а подложка/фокус принадлежат главному окну.
- `GenomeLabState` (`apps/desktop/src/genome_lab/state.rs`) хранит локальный
  `GenomeLab` (content-addressed drafts с `DraftId`/монотонным `DraftRevision`),
  `base`/`draft_id`/`committed_source`/`edit_buffer`/`cursor`, compiled/line
  map, `DraftValidation`, `CompareState`, `SandboxState` (изолированный
  VM-only `Sandbox` из `vitagene-genome-lab`) и `ApplyState`. `ReferenceLibrary`
  паркует состояния G0…G15. Всё это — чистые UI-данные; мир не мутируется.
- Safe Apply — двухфазный protocol v2 state machine (`genome_lab/apply.rs`,
  `genome_lab_ui/actions.rs`): `Propose` → host `ProposalReceipt` → trusted
  local UI `v2_trusted_approve` → `Execute` → `InterventionApplied`. Запросы
  уходят через `SimBridge::v2_request`/`v2_trusted_approve`, корреляция — по
  `PendingLabApply { request_id, operation }`; ответы разбираются в
  `VitageneDesktop::handle_genome_lab_v2_reply` (pump в
  `shell/genome_debugger.rs`/render loop). Контекст apply
  (`ApplyWorldContext`) строится из последнего принятого `SimFrameV1`
  (`world_id`, `branch_id`, `world_epoch`, `tick`, `revision`) и выбранной
  клетки/`CellDetailsV1`.
- `SimBridge` (`sim_bridge/worker.rs`, `sim_bridge/bridge.rs`) — единственный
  владелец фонового worker-thread с `FrameSource` (`SchedulerBackend` над
  `SimHost` или явный demo fallback) и bounded `sync_channel` команд.
  `SimBridge` не `Clone`; его `Drop` (`sim_bridge/bridge_v2.rs`) отправляет
  `BridgeCommand::Shutdown`, дожидается `worker.join()` и помечает
  `worker_stopped = true`. Значит, закрытие единственного окна/владельца
  `VitageneDesktop` уничтожает мост и живой мир в памяти процесса.
- `UiSession` (`apps/desktop/src/ui_session/`) персистится одним файлом
  `ui_session.txt` (Windows: `%LOCALAPPDATA%/Vitagene/ui_session.txt`,
  атомарная запись `save_session_file`), формат — `version=1`, `key=value`;
  неизвестные ключи игнорируются и в строгом, и в tolerant-парсере. Сейчас
  файл пишет `VitageneDesktop::sync_ui_session_file()` во время render.

Задача VIT-133 — зафиксировать архитектуру отсоединяемых панелей (первая —
Genome Editor), устранив тесноту overlay без нарушения инвариантов AGENTS.md:
UI не управляет миром напрямую, ядро остаётся headless, `state_hash`/RNG не
затрагиваются, наблюдение не мутирует мир, все вмешательства идут только
через протокол/approval/checkpoint.

## Решение

### 1. Один владелец сессии: `DesktopRuntime` на уровне приложения

Вводится **один на процесс** `Entity<DesktopRuntime>` (имя может быть
уточнено при реализации; важна роль — общий desktop-сервис), создаваемый в
`application().run` до открытия окон и хранящийся в типизированном `App`
global (`struct DesktopRuntimeGlobal(Entity<DesktopRuntime>); impl Global`).
Каждый root-view окна получает клон `Entity<DesktopRuntime>` и `observe`-ит
его; глоб сам держит сильную ссылку, поэтому закрытие любого окна не
уничтожает сервис, пока процесс жив.

`DesktopRuntime` — **единственный владелец**:

- `SimBridge` (worker-thread + `SimHost`/источник кадров; второго
  `SimBridge`/`SimHost` в процессе не создаётся ни редактором, ни повторно
  открытым главным окном);
- приёма кадров/ответов/событий и pump-цикла (`FramePipeline` или его
  выделенная часть, latest committed frame context для UI);
- общей селекции/кэша `GetCell`/`GetGenome`/`Disassembly`, нужных для
  `ApplyWorldContext` и инспектора;
- общей сессии Genome Lab: drafts (`draft_id`/`revision`), `committed_source`,
  `edit_buffer`, validation, compare, sandbox, apply state machine,
  `ReferenceLibrary`, `PendingLabApply` (не более одного in-flight apply);
- `UiSession` (язык, visual prefs, main layout, onboarding, палитра, detachable
  state) и единственной записи `ui_session.txt`;
- реестра отсоединённых окон (`DetachedPanels`), `AnyWindowHandle`/`WindowId`,
  подписки `App::on_window_closed`;
- pending close/prompt-флагов и in-flight операций, требующих ответа хоста.

`VitageneDesktop` (главное окно) и `GenomeEditorWindow` (отсоединённое окно) —
**тонкие root-view**, которые читают `DesktopRuntime` и вызывают его методы.
Ни один из них не хранит собственный `SimBridge`, не создаёт свой
`SimHost`, не дублирует draft/apply FSM и не пишет `ui_session.txt` напрямую.
Методы runtime выполняются в GPUI main thread и сериализуют все изменения
состояния; это устраняет гонки между окнами без новых потоков/локов.

Причина разделения root-view: в GPUI 0.3.0 `Window::root`/`open_window`
связывают один root-`Entity` с окном, а `FocusHandle`, `on_key_down`,
`on_next_frame`, размеры и фокус — per-window. Общий `Entity<DesktopRuntime>`
не рендерится как root и не привязан к окну; он лишь обновляется из
обработчиков окон и уведомляет наблюдателей (`Context::observe` +
`cx.notify()`), а GPUI инвалидирует окна, которые отслеживают
соответствующий view-entity (`App::notify` в `gpui-0.3.0/src/app.rs`).

### 2. Что живёт в общем состоянии, а что — per-window

| Данные | Где живёт | Обоснование/поведение |
| --- | --- | --- |
| `SimBridge`, worker, `FrameSource`/`SimHost` | `DesktopRuntime` (единственный экземпляр) | Единый авторитетный владелец мира и протокола (ADR-0011/0012); редактор не создаёт второй host |
| Последний принятый кадр/`FrameContext`, `BridgeStatus`, notices | `DesktopRuntime` | Один источник `SnapshotRef`-контекста; редактор и главное окно видят одинаковые epoch/branch/tick/revision |
| Выбранная клетка, `CellDetailsV1`/`GenomeViewerState` кэши | `DesktopRuntime` | Apply-контекст и инспектор согласованы между окнами; смена selection/epoch сбрасывает apply-прогресс |
| Draft FSM: `draft_id`, `revision`, `committed_source`, `base`, compiled/line map | `DesktopRuntime` | Один авторитетный черновик; монотонная ревизия и `expected_revision` защищают от stale-записи из любого окна |
| `edit_buffer` (рабочий текст до commit) | `DesktopRuntime` | Единый источник истины для ревизий; правки из любого окна сериализуются на main thread, commit проверяет `expected_revision` |
| `ValidationReport`, `CompareReport`, `Sandbox`/`SandboxState` | `DesktopRuntime` | Результаты привязаны к `revision`/digest; при смене ревизии инвалидируются; доступны обоим окнам |
| `ApplyState` (+ выбранная цель `ReplaceSelectedCell`/`InjectFounder`, `SelectionOrigin`, preview, proposal, approval, applied) и `PendingLabApply` | `DesktopRuntime` | Один in-flight apply; approval/идемпотентность не дублируются; ответ хоста обрабатывается ровно один раз |
| `ReferenceLibrary` (G0…G15) | `DesktopRuntime` | Переключение библиотеки — общая операция над текущим черновиком |
| `UiSession`: язык, visual prefs, onboarding, main layout, main overlay, palette, detachable-состояние | `DesktopRuntime` | Одна персистентная сессия и один писатель файла; общие настройки сразу видны во всех окнах |
| `active_tab` Genome Editor | Per-window `GenomeEditorViewState`; активная вкладка сохраняется в `UiSession` для восстановления | UI-локально; переключение вкладки не является ревизией черновика |
| Курсор/выделение текста, scroll offsets, hover/focus, локальные transient-сообщения редактора | Per-window `GenomeEditorViewState` | Чисто view-состояние; не влияет на draft/мир и не разделяется между окнами |
| `FocusHandle`, key context, геометрия/размер окна, `on_next_frame`-подписка | Per-window root-view | GPUI-фокус, ввод и кадры привязаны к `Window` |
| `pending_close_prompt` (несохранённые изменения) | Общий DesktopRuntime | Диалог выхода рисуется в последнем открытом окне |

В v1 одновременно показывается не более одной поверхности Genome Lab:
overlay в главном окне **или** отсоединённое окно. Если редактор уже
отсоединён, команда открытия Genome Lab в главном окне активирует
существующее окно редактора, а не открывает второй overlay/второе окно.
Per-window `active_tab`/курсор сохраняются и переживают reattach/pop-out
(через `GenomeEditorViewState`, переносимый между root-view при
переходе).

### 3. Архитектура отсоединяемых панелей

Реестр `DetachedPanels` в `DesktopRuntime` хранит слоты по `PanelId`-подобному
ключу. Для v1 реализуется один слот — `GenomeEditor`:

```text
DetachedPanelSlot {
  opening: bool,                    // идёт App::open_window Task
  window_id: Option<WindowId>,      // после открытия
  handle: Option<AnyWindowHandle>,  // для activate/close
  bounds: Option<WindowBoundsSnapshot>,
  active_tab: GenomeLabTab,         // дублируется в UiSession
}
```

`GenomeEditorWindow` — отдельный тип root-view (`impl Render`), который
держит `Entity<DesktopRuntime>` и `GenomeEditorViewState`. Он переиспользует
существующие view-функции Genome Lab (`genome_lab_ui/editor.rs`, `compare.rs`,
`sandbox.rs`, `apply_ui.rs`, `overlay.rs`), но без `modal_backdrop` и без
`max_w(1320)/max_h(920)`: корневой контейнер занимает всё окно
(`size_full()`), скроллится по секциям, использует те же токены v0, а в
заголовке имеет кнопки **Reattach** и закрытия. Ввод клавиатуры идёт через
собственный `FocusHandle`/key-context окна; логика `Ctrl+S` (commit draft),
`Esc` (закрыть apply-dialog/вернуть фокус) и текстовые ключи применяется к
`GenomeEditorViewState` + методам runtime, а не к полям главного окна.

Правила:

- `open_detached_genome_editor` (команда из overlay/палитры/горячей
  клавиши) сначала проверяет слот: если окно уже открыто — активирует его
  (`AnyWindowHandle::update(cx, |_, window, _| window.activate_window())`) и
  закрывает overlay в главном окне; если `opening` — no-op; иначе открывает
  новое окно и скрывает overlay (`UiSession::overlay = Overlay::None`).
- После успешного открытия слот получает `WindowId`/`AnyWindowHandle`
  (через `Window::window_handle()` в конструкторе root-view или из
  разрешившегося `Task<Result<WindowHandle<GenomeEditorWindow>>>`), а
  `UiSession` помечает `genome_editor_detached = true`.
- Ошибка открытия окна (например, `open_window` вернул `Err`) снимает
  `opening`, оставляет overlay открытым и показывает ошибку в существующем
  error/banner-механизме; черновик не теряется, так как живёт в runtime.
- Новые отсоединяемые панели в будущем добавляются как новые слоты/типы
  root-view по тем же правилам (общий runtime, per-window view-state, один
  экземпляр на слот); generic-фреймворк панелей сейчас не вводится.

### 4. Жизненный цикл окон

**Pop-out (отсоединение).** Overlay закрывается, открывается
`GenomeEditorWindow`; draft/validation/sandbox/apply переезжают не копированием,
а тем, что они уже находятся в `DesktopRuntime`; overlay и detached-окно
смотрят на одни и те же данные. Открытие/закрытие окна — наблюдение и UI-локальная
операция: оно не отправляет команды симуляции, не меняет RNG и `state_hash`.

**Закрытие главного окна при открытом редакторе.** Закрытие main-окна
освобождает только `Entity<VitageneDesktop>`; `DesktopRuntime` удерживается
global-ссылкой и `GenomeEditorWindow`, поэтому `SimBridge`/worker/живой мир и
черновик продолжают существовать. `App::on_window_closed` уведомляет runtime:
`main_window_open = false`; редактор показывает баннер «Main window closed ·
session active» и кнопку **Reopen main window**, которая открывает новое
окно `VitageneDesktop`, привязанное к тому же runtime (overlay Genome Lab при
этом закрыт, потому что редактор уже отсоединён). Симуляция в worker-thread
продолжает идти независимо от наличия окон (наблюдатель не управляет
временем — ADR-0010 NXS-012); редактор продолжает pump-цикл runtime, чтобы
`ApplyWorldContext`/статус моста оставались актуальными.

**Reattach (возврат в главное окно).** Явная кнопка **Reattach** (в
редакторе) или команда палитры в главном окне: runtime переносит
`GenomeEditorViewState` (tab/cursor/scroll) в overlay-состояние, выставляет
`UiSession.overlay = Overlay::GenomeLab` (если главное окно открыто; если
закрыто — сначала открывает/активирует главное окно), снимает
`genome_editor_detached`, затем закрывает detached-окно через
`window.remove_window()` (после снятия флага, чтобы `on_window_closed` не
запустил повторную логику). Состояние черновика/apply не меняется.

**Закрытие отсоединённого окна (X).** Если главное окно открыто, закрытие
редактора трактуется как reattach: панель возвращается в overlay главного
окна, черновик и незавершённый apply-диалог сохраняются. Если главное окно
закрыто, закрытие редактора — это закрытие последнего окна (см. ниже).

**Закрытие последнего окна / выход.** В `main()` остаётся
`QuitMode::LastWindowClosed`: GPUI автоматически вызывает `cx.quit()`, когда
последнее окно удалено (`gpui-0.3.0/src/app.rs`, `update_window_erased` →
`trail`, `quit_on_empty && cx.windows.is_empty()`). Перед фактическим
закрытием окно проверяет несохранённые изменения:

- Dirty-состояние Genome Lab: `edit_buffer != committed_source` (несохранённый
  текст) или наличие не применённого/изменённого черновика, который ещё не
  был применён (в v1 — любой непустой незакоммиченный buffer или
  закоммиченная ревизия, отличная от исходной; точный предикат фиксируется в
  одном helper `runtime.genome_lab_has_unsaved_changes()`); черновики в
  `ui_session.txt` не сохраняются, поэтому потеря при выходе —
  предупреждать.
- Если есть dirty-изменения и закрывается последнее окно (или редактор при
  закрытом главном окне): нативный close перехватывается
  `Window::on_window_should_close(cx, handler)`; handler возвращает `false`,
  открывает диалог черновика. Отказ от черновика переводит к вопросу о мире.
  До фактического выхода отмена сохраняет черновик в редакторе.
  GPUI 0.3 не имеет нативного confirm-диалога (в
  `gpui-0.3.0/src/window/prompts.rs` есть только path/system prompt), поэтому
  prompt — обычный overlay внутри окна, а не системное окно.
- Если есть in-flight apply (`PendingLabApply != None`), закрытие последнего
  окна блокируется с явным busy-статусом до получения ответа/ошибки (чтобы
  не оборвать мутирующий запрос посередине); закрытие главного окна при
  открытом редакторе не блокируется — pump продолжается в редакторе.
- Перед закрытием последнего окна с реальным миром предлагаются **Сохранить**,
  **Не сохранять** и **Отмена**. После выбора сохранения приложение ставит
  симуляцию на паузу и ждёт подтверждения записи закреплённого ручного
  снимка (`Committed`). Ошибка оставляет окно открытым. Настройка
  автосохранения общая для обоих окон, действует через тот же протокол
  и не заменяет явный выбор при выходе.
- Программное закрытие (`remove_window()` из кнопок/действий) не вызывает
  `on_window_should_close`; оно обязано идти через тот же helper
  `request_close_window(window_id, cx)`, который проверяет dirty/pending и
  либо открывает prompt, либо удаляет окно.
- Приложение может быть завершено и без `should_close` (например,
  `App::quit()`/меню ОС); документация GPUI прямо указывает, что
  `App::on_app_quit` не отменяет выход. Поэтому session-файл пишется
  синхронно/атомарно при изменениях и дополнительно flush-ится в
  `on_app_quit`; принудительный выход может обойти prompt — это честное
  ограничение GPUI 0.3.
- После закрытия всех окон и `cx.quit()` App уничтожает global/runtime;
  `Drop for SimBridge` отправляет `Shutdown` и дожидается worker-thread
  (`bridge_v2.rs:461-471`) — мир в памяти завершается штатно. Если
  потребуется автозапуск сохранения мира при выходе — это отдельная карточка,
  не часть VIT-133.

**Single-instance/focus.** Внутри процесса гарантируется ровно один
`DesktopRuntime` (global создаётся один раз в `application().run`) и ровно одно
detached-окно Genome Editor (повторная команда фокусирует существующее через
`Window::activate_window()`/`App::activate(true)`). GPUI 0.3 не предоставляет
API межпроцессного single-instance и передачи фокуса существующему процессу
(проверено по `gpui-0.3.0`/`gpui_platform-0.3.0`). Поэтому в VIT-134
межпроцессный guard не реализуется: он выносится в задачу упаковки/запуска
(платформенный примитив вне GPUI, например named mutex/локальный IPC для
активации существующего окна), а до тех пор второй процесс — отдельная
сессия и не должен запускаться с тем же каталогом репозитория. Это
зафиксировано как риск/открытый вопрос ниже и не маскируется под
реализованную гарантию.

### 5. `WindowOptions` и персистентность в `UiSession`

Отсоединённое окно создаётся вызовом
`App::open_window(WindowOptions, |window, cx| cx.new(|cx| GenomeEditorWindow::new(...)))`.
Проверенные поля `WindowOptions` в GPUI 0.3.0 (`src/platform.rs`):

- `titlebar: Some(TitlebarOptions { title: Some("VITAGENE · GENOME EDITOR".into()), ..Default::default() })`
  (заголовок может обновляться `Window::set_window_title`);
- `window_bounds: Some(WindowBounds)` — сохранённые bounds или
  `WindowBounds::centered(None, size(px(1280.0), px(900.0)), cx)` по
  умолчанию; поддерживаются `Windowed`, `Maximized`, `Fullscreen`;
- `window_min_size: Some(size(px(900.0), px(600.0)))` — минимальный размер
  (логические px; при UI scale пересчитывается/остаётся разумным минимумом,
  чтобы панели Compare/Apply не ломались);
- `is_resizable: true`, `is_minimizable: true`, `focus: true`, `show: true`;
- `kind: WindowKind::Normal`;
- `app_id: Some("vitagene".into())` — идентификатор группировки окна (по
  документации GPUI поле `app_id` используется desktop-средами; на Windows
  может не влиять на группировку/иконку);
- `icon: None` — `WindowOptions::icon` документирован как X11-only
  (`Option<Arc<image::RgbaImage>>`); иконка приложения/окна задаётся
  платформенной упаковкой, а не выдумывается в VIT-134.

В GPUI 0.3.0 нет полей owner/parent/transient окна, нет `window_max_size` и
нет API автозакрытия дочернего окна при закрытии родителя; поэтому связь
окон реализуется логикой `DesktopRuntime` (см. §4), а не платформенными
свойствами. `Window::window_bounds()` возвращает текущие `WindowBounds`;
`Context::observe_window_bounds(window, callback)` вызывается на
`bounds_changed` (обновление `viewport_size`/scale factor) — это точка
обновления сохранённых bounds.

Хранение в `UiSession` (аддитивные ключи `key=value`, формат остаётся
`version=1`, потому что текущий парсер игнорирует неизвестные ключи и в
строгом, и в tolerant-режиме; старые сборки корректно игнорируют новые
ключи):

- `genome_editor_detached=true|false` — было ли окно отсоединено;
- `genome_editor_tab=editor|compare|sandbox|apply` — активная вкладка
  (использует существующий `GenomeLabTab::id()`);
- `genome_editor_bounds=<x>,<y>,<w>,<h>` — логические пиксели
  `WindowBounds::Windowed` (восстановительный размер для maximized/fullscreen);
  опционально `genome_editor_bounds_state=windowed|maximized|fullscreen`;
- значения валидируются: конечные числа, `w/h` в разумных пределах
  (мин. 900×600; при отсутствии — дефолт 1280×900), bounds при восстановлении
  зажимаются в `visible_bounds()` видимого дисплея (`App::displays()` /
  `PlatformDisplay::visible_bounds()`), чтобы окно не открылось за пределами
  экрана; повреждённые/отсутствующие ключи дают дефолт без паники.
- Запись файла — только через runtime (`sync_ui_session_file()`, атомарный
  `save_session_file`), с dedupe по `last_persisted_ui`. Bounds во время
  перетаскивания не пишутся на каждый кадр: обновляется in-memory snapshot по
  `observe_window_bounds`, а flush выполняется на tab/detach/reattach/закрытии
  окна и `on_app_quit` (debounce допустим, но не обязателен для v1).
- При старте: если `genome_editor_detached=true`, после главного окна
  открывается detached-окно с восстановленными bounds/tab; draft-содержимое
  в `UiSession` не персистится (в v1 черновик живёт только в памяти сессии),
  поэтому окно открывается с пустым/честным «No draft loaded» состоянием.
  Если открыть detached-окно не удалось — fallback: overlay в главном окне,
  `detached=false` в сессии, явная ошибка.

### 6. Bridge-safe операции и синхронизация редактора

1. **Локальные операции** — редактирование буфера, commit ревизии,
   validation (`DraftValidation`), Compare (`compare_bytes`/позиционное
   сравнение), VM-only Sandbox (`Sandbox::from_source`, шаги, reset,
   снапшоты) — выполняются в процессе UI через `vitagene-genome-lab` и не
   обращаются к `SimBridge`. Они не отправляют команды хосту, не меняют мир,
   `state_hash`, RNG и не являются интервенцией. Результаты привязаны к
   `DraftRevision`/digest: ответ/результат для старой ревизии отклоняется
   (`StaleRevision`/инвалидируется при commit); sandbox/compare для
   несовпадающей ревизии пересчитываются или помечаются stale.
2. **Синхронизация между окнами** — все мутации идут через методы
   `DesktopRuntime` в main thread; после изменения runtime вызывает
   `cx.notify()` (общий `Context` runtime), наблюдатели (`Context::observe`)
   в каждом root-view обновляют свой `cx.notify()`. `draft_id`/`revision`
   общие; `expected_revision` проверяется на каждом commit/patch; при
   успешном commit новая ревизия сразу видна в обоих окнах, validation/
   compare/sandbox инвалидируются, `Apply` блокируется до валидности текущей
   ревизии. Клик Apply в любом окне использует один и тот же `ApplyState`/
   `PendingLabApply`: пока запрос in-flight, кнопки Propose/Approve/Execute
   заблокированы во всех окнах; ответ обрабатывается один раз в pump-runtime
   и отражается в обоих окнах. Повторное открытие/активация окон не создаёт
   второй draft/apply.
3. **Apply** — только существующий двухшаговый protocol v2 flow:
   `ProposeIntervention` (через `SimBridge::v2_request`) → host
   `ProposalReceipt` → trusted local UI
   `v2_trusted_approve`/`ApproveProposal` → `Execute` (`v2_request`) →
   `InterventionApplied`; ошибки — типизированные `ApplyBlock`/`V2BridgeError`.
   Окно редактора не получает прямого доступа к миру/ECS/CAS/SQLite и не
   меняет trust boundary: approval остаётся доверенным локальным UI, actor/
   provenance/checkpoint-before/after/idempotency/single-use/expiry
   обеспечиваются хостом (ADR-0012). `ApplyWorldContext` берётся из runtime
   (последний committed frame + выбранная клетка), а не из локального
   мнения окна; при смене selection/epoch/branch или `reset_genome_view`
   apply-прогресс сбрасывается в runtime и это видят все окна.
4. **Pump кадров/ответов.** В `DesktopRuntime` живут `FramePipeline` и
   единая функция pump (приём `poll_frame`/`take_*_results`, обновление
   shared state, уведомление наблюдателей). Рендер любого окна проверяет
   `runtime.needs_pump()` и, если нужно, планирует
   `cx.on_next_frame(window, ...)`; callback вызывает
   `runtime.update(cx, |rt, cx| rt.pump(cx))`. Pump идемпотентен: очереди
   ответов вычитываются один раз, повторный вызов в том же кадре — no-op.
   Поэтому закрытие главного окна не «останавливает» pump: оставшееся окно
   редактора планирует следующий кадр само; закрытие одного из двух окон не
   оставляет залипшего флага. Сама симуляция всегда исполняется в
   worker-thread `SimBridge` и не блокируется рендером/окнами.
5. **Отключение/ошибки моста.** При `BridgeStatus::worker_stopped`,
   `SourceError`/`last_error` runtime показывает честный статус в обоих окнах;
   редактор остаётся открытым, локальные validate/compare/sandbox работают,
   но Apply/Propose/Approve/Execute недоступны с причиной (`Unavailable`/
   `TransportUnavailable`/`Bridge stopped`). Runtime не создаёт второй
   `SimBridge`/`SimHost` и не делает вид, что соединение восстановлено;
   повторный запуск/восстановление мира — существующий путь через
   `Restore`/перезапуск приложения. Ошибки/устаревшие ответы не заменяют
   актуальное состояние и показываются как ошибки, а не как успех.

### 7. Проверенные факты GPUI 0.3.0 (по исходникам крейта)

Проверено по `gpui-0.3.0/src/{app.rs, app/context.rs, app/test_app.rs,
app/test_context.rs, window.rs, platform.rs, global.rs, entity_map.rs,
executor.rs, window/prompts.rs}`; версия закреплена `=0.3.0`.

- `App::open_window<V: Render>(&mut self, WindowOptions, impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static) -> Task<anyhow::Result<WindowHandle<V>>>`:
  асинхронный запрос через foreground executor; **нельзя ронять pending
  `Task`** (dropping cancels request); в `main.rs` уже используется
  `.detach_and_log_err(cx)`. `open_window_sync` — `pub(crate)` (используется
  тестовым `TestAppContext::open_window`).
- `Window::window_handle() -> AnyWindowHandle`; `AnyWindowHandle` — `Copy`,
  имеет `window_id()`, `downcast::<T>()`, `update(cx, |_, window, cx| ...)`;
  `WindowHandle<V>` — `Copy`, `update/read/entity` (и `root` под
  `test-support`); `App::windows() -> Vec<AnyWindowHandle>`,
  `App::active_window()`, `App::window_stack()` (see source).
- `Window::remove_window(&mut self)` только помечает окно удалённым; удаление
  и вызов `App::on_window_closed(cb(&mut App, WindowId))` происходят в
  `update_window_erased::trail`; там же при `QuitMode::LastWindowClosed` и
  пустом списке окон вызывается `cx.quit()`. `App::on_window_closed`
  вызывается, когда окно уже недоступно.
- `Window::on_window_should_close(&self, cx: &App, f: impl Fn(&mut Window, &mut App) -> bool + 'static)`:
  `false` отменяет закрытие (перехват нативного close); `App::on_app_quit`
  не отменяется и вызывается перед выходом. Нативного confirm-диалога нет;
  `window/prompts.rs` — path/system prompt.
- `Window::activate_window()`, `App::activate(true)`, `App::active_window()`
  позволяют активировать/фокусировать окно внутри процесса; API
  single-instance/межпроцессного focus-forwarding в `gpui`/`gpui_platform`
  отсутствует.
- `WindowOptions` содержит `window_bounds`, `titlebar`, `focus`, `show`,
  `kind`, `is_movable`, `app_owns_titlebar_drag`, `inactive_frame_interval`,
  `low_power_frame_interval`, `thermal_frame_interval`, `is_resizable`,
  `is_minimizable`, `display_id`, `window_background`, `app_id`,
  `window_min_size`, `window_decorations`, `icon`, `tabbing_identifier`,
  `use_display_p3`. Нет owner/parent/transient и `window_max_size`; `icon`
  документирован как X11-only. `TitlebarOptions` содержит `title:
  Option<SharedString>`.
- `WindowBounds::{Windowed, Maximized, Fullscreen}` + `get_bounds()`;
  `Window::window_bounds() -> WindowBounds`; `Window::resize(Size<Pixels>)`;
  `Context::observe_window_bounds(window, cb)` и
  `Window::bounds_changed` вызывают наблюдателей при изменении размера/scale;
  `App::displays() -> Vec<Rc<dyn PlatformDisplay>>`, `PlatformDisplay` имеет
  `bounds()` и `visible_bounds()`.
- `Global` (`global.rs`) — маркер-трейт для app-level значений; доступ
  `App::{set_global, global, try_global, global_mut, has_global,
  update_global}`; глоб живёт до `App::quit`. `Entity<T>`/`WeakEntity<T>`
  (`entity_map.rs`) не привязаны к окну: `Entity::update` принимает
  `&mut C: AppContext`, `WeakEntity::update` возвращает `Result` и безопасно
  игнорирует released entity; `Context::observe(&entity, ...)` подписывает
  view на изменения другой entity. `App::notify` инвалидирует окна,
  отслеживающие entity (`window_invalidators_by_entity`/`tracked_entities`),
  поэтому общий runtime может уведомлять оба окна.
- `Context::spawn_in(window, ...)`/`App::spawn`/`background_spawn` — для
  асинхронных операций; `Task` имеет `detach_and_log_err(cx)` (executor.rs).
- Тестовые API `test-support`: `gpui::{TestApp, TestAppWindow}`
  (`app/test_app.rs`) — `TestApp::{new, update, read, set_global,
  read_global, windows, open_window, open_window_with_options}`,
  `TestAppWindow::{handle, root, update, read, draw, simulate_resize,
  simulate_keystroke, ...}`; `TestAppWindow::title()` в 0.3.0 возвращает
  `None` (TODO в исходнике). `TestAppContext`/`VisualTestContext`
  (`app/test_context.rs`) дополнительно дают `open_window`, `add_window`,
  `windows`, `simulate_resize`, `simulate_close` (только вызывает
  `should_close_handler` и возвращает `bool`, окно не удаляет),
  `window_title`, `deactivate_window`. Фактическое закрытие в тесте —
  `window.remove_window()` через `update_window`/`WindowHandle::update`.
  Тестовый `open_window_sync` открывает окно синхронно, в отличие от
  production `App::open_window`.

### 8. Тестовый план (GPUI test-support)

Все тесты — на существующем harness `TestApp`/`TestAppWindow` (или
`TestAppContext` там, где нужен `simulate_close`), с `SimBridge::spawn_demo`
/инъекцией кадров и без реального ожидания worker-thread; детерминизм
проверяется сравнением `state_hash`/hash генома/счётчиков команд.

1. **Pop-out и окна:** из открытого overlay вызвать detach; проверить
   `app.windows().len() == 2`, `Overlay::None` в главном окне, наличие
   `GenomeEditorWindow` (downcast по `AnyWindowHandle::downcast`), что
   `UiSession.genome_editor_detached == true`, а `SimBridge`/`BridgeStatus`
   и количество отправленных команд не изменились; повторный detach не
   создаёт третье окно и фокусирует существующее.
2. **Shared draft/validation:** commit/validate в редакторе меняет
   `draft_id`/`revision` в runtime; главное окно (после reattach) видит ту же
   ревизию и валидацию; результат validate/compare для старой ревизии
   отклоняется/инвалидируется; cursor/tab/scroll в `GenomeEditorViewState`
   не меняют черновик.
3. **Apply из любого окна:** с fake/демо-транспортом (как в существующих
   `genome_lab_tests`) Propose/Approve/Execute из editor-окна обновляет
   общий `ApplyState`; пока `PendingLabApply` in-flight, кнопки во втором
   окне заблокированы; повторный Execute не отправляется; ответ применяется
   один раз; смена `world_epoch`/selection сбрасывает apply-прогресс в обоих
   окнах; world/`state_hash` не меняются от validate/compare/sandbox.
4. **Reattach:** закрыть/нажать Reattach → `app.windows().len() == 1`,
   `Overlay::GenomeLab` в главном окне, `draft_id`/`revision` и
   `GenomeEditorViewState` (tab/cursor) сохранены, `UiSession` отражает
   `detached=false`.
5. **Закрытие главного окна при открытом редакторе:** закрыть main через
   `remove_window`/`simulate_close`; редактор остаётся, runtime/`SimBridge`
   жив (`status().worker_stopped == false`), редактор продолжает pump
   (ответы v2/queries доставляются); **Reopen main window** открывает новое
   `VitageneDesktop` над тем же runtime без второго `SimBridge` и с тем же
   черновиком/выделением.
6. **Закрытие последнего окна и prompt:** с dirty draft
   `should_close`-handler возвращает `false`, prompt видим; Cancel оставляет
   окно; Discard → `window.remove_window()` → `app.windows().is_empty()`;
   clean-состояние закрывается без prompt; in-flight apply блокирует закрытие
   последнего окна с busy-статусом.
7. **Окно/персистентность:** `WindowOptions` (title/min size/app_id/focus)
   проверяются на конструкторе/через `window.window_bounds()` и
   `observe_window_bounds`; `simulate_resize` обновляет in-memory bounds;
   запись/чтение `ui_session.txt` round-trip для `detached`/`tab`/`bounds`;
   повреждённые/за пределами экрана bounds дают безопасный дефолт; повторный
   запуск с `detached=true` открывает detached-окно с восстановленным tab
   (пустой draft — честно); ошибка открытия → fallback overlay.
8. **Детерминизм/наблюдение:** одинаковые seed/config/журнал внешних входов
   + открытие/закрытие/reattach/validate/compare/sandbox → одинаковый
   `state_hash`/RNG/порядок команд; только apply порождает protocol v2
   запросы и проходит host approval/checkpoint.

### 9. Риски, fallback и открытые вопросы

- **GPUI 0.3 — pre-1.0 API.** `open_window` асинхронен и отменяется при
  drop `Task`; ошибки открытия окна возможны (платформа/лимиты). Fallback:
  overlay остаётся рабочим и открытым, ошибка показывается явно; черновик не
  теряется (он в runtime).
- **Prompt только для нативного close.** `on_window_should_close` действует
  на нативный close; `App::quit()`/ОС-завершение не отменяются; программы
  должны закрывать окна через `request_close_window`. Принудительный выход
  может обойти prompt — задокументировано.
- **Межпроцессный single-instance** не реализован (GPUI 0.3 не даёт API);
  нужна отдельная платформенная задача. До неё два процесса с одним
  каталогом репозитория не поддерживаются.
- **Черновик не персистится в `UiSession`.** После рестарта detached-окно
  может открыться пустым; сохранение draft-файлов/сессий — отдельная карточка,
  требующая отдельного решения по формату/безопасности.
- **Гонки редактирования.** В v1 показывается одна поверхность редактора;
  даже если оба окна существуют (главное переоткрыто при detached), commit
  защищён `expected_revision`; при необходимости одновременного показа
  overlay и detached-окна (не в v1) потребуется явная блокировка/ownership
  документа.
- **Pump при закрытом главном окне** должен покрываться тестом (п.5), иначе
  возможен залипший `frame_scheduled`/необработанные `v2`-ответы; pump
  спроектирован идемпотентным без единого per-window флага.
- **UI-тесты:** `TestAppWindow::title()` в 0.3.0 — TODO (`None`);
  `simulate_close` в `VisualTestContext` не удаляет окно; это учтено в
  тестовом плане. Для production-пути открытия нужен отдельный smoke-тест
  (реальный `App::open_window` + `run_until_parked`/`windows()`), так как
  `TestAppContext::open_window` использует sync-путь.
- **Дизайн/UX:** узкая ширина редактора в отдельном окне снимает ограничение
  1320×920, но требует перепроверки минимального размера (900×600) для
  Compare/Apply, i18n-строк новых кнопок (Reattach/Close/Pop out/prompt),
  доступности фокуса и reduced motion. Новые строки добавляются в оба
  каталога (EN/RU), ID/мнемоники не переводятся.

### 10. Альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Оставить Genome Lab только overlay и увеличить лимиты | Не решает тесноту на малых/обычных экранах; модальный overlay блокирует обзор мира и вьюпорт |
| Создать второй `SimBridge`/`SimHost` в окне редактора | Нарушает единственного владельца мира (ADR-0011/0012), дублирует worker/каталог репозитория и состояние мира |
| Переместить `SimBridge` в detached-окно | Закрытие редактора убивает мир; главное окно теряет доступ к протоколу; ownership мира зависит от UI-окна |
| Один общий root-view `Entity` для двух окон | В GPUI фокус/ввод/кадры/размеры привязаны к `Window`; общий view не разделяет per-window состояние и усложняет закрытие/фокус |
| Хранить draft/apply в каждом окне и «синхронизировать» копиями | Дублирование state machine, конфликтующие ревизии/approval, риск двойного apply; противоречит единому источнику истины |
| Сделать редактор отдельным процессом/приложением | Второй владелец мира/репозитория и лишний IPC; выходит за рамки desktop-сессии и не требуется для UI-задачи |
| Межпроцессный single-instance в этом ADR/карточке | Нет API в GPUI 0.3; требует платформенного кода и отдельного планирования/тестирования |

### 11. Последствия и follow-up

- VIT-134 реализует: `DesktopRuntime` + global + перенос `SimBridge`/
  frame pump/Genome Lab state/UiSession persistence; `GenomeEditorWindow`
  root-view и `DetachedPanels` слот; detach/reattach/close prompt/reopen
  main; `observe_window_bounds` + ключи `UiSession`; общие методы runtime
  для validate/compare/sandbox/apply и pump; i18n-строки; тесты §8.
- `docs/06-interface-gpui.md` §6.10 и `docs/13-debugger-contract.md` §13.14
  обновлены этим ADR и задают UX/архитектуру без догадок для VIT-134.
- Не меняются: `crates/**`, ядро/`SimHost`/протоколы v1/v2, `state_hash`,
  RNG, `ManifestV1`/`ObjectKind`, save-форматы, trust boundary approval,
  `docs/adr/0015-genome-editor-core-crates.md` и editor-core контракт
  VIT-123. Draft не становится частью мира/checkpoint.
- Открытые follow-up: межпроцессный single-instance/focus guard; сохранение
  черновиков между запусками (если понадобится); перенос других панелей
  (Timeline/World Browser/Inspector) на тот же слот; автоматическое
  сохранение мира при выходе; оптимизация pump при закрытом главном окне.

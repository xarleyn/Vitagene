# 06. Интерфейс на GPUI и рендеринг мира

Визуальная основа Vitagene — **GPUI 0.3** (`gpui` + `gpui_platform`), нативный
Rust UI-фреймворк с GPU-ускорением. GPUI отвечает за окно, раскладку, панели,
ввод, фокус, доступность и отрисовку; ядро симуляции остаётся headless и ничего
не знает про GPUI.

Связанные документы: [ADR-0001](adr/0001-gpui-as-visual-shell.md),
[ADR-0004](adr/0004-viewport-rendering-strategy.md),
[02-architecture.md](02-architecture.md),
[13-debugger-contract.md](13-debugger-contract.md),
[protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md),
[persistence-spec.md](persistence-spec.md), [01-vision.md](01-vision.md),
[07-evolution-analytics.md](07-evolution-analytics.md).

## 6.1. Почему GPUI и что важно знать о версии 0.3.0

| Критерий | GPUI 0.3 |
| --- | --- |
| Язык | Rust — один стек с ядром и GeneVM |
| Модель | Декларативные `Entity`/`View` + `Context::notify()`; без виртуального DOM |
| Стили | Flexbox-раскладка и Tailwind-подобные методы (`flex()`, `p()`, `bg()`) |
| Графика | GPU-рендерер: D3D11 на Windows, Metal на macOS, `wgpu` на Linux/Web |
| Ввод | Actions, keybindings, focus, мышь, IME, буфер обмена |
| Доступность | AccessKit (Windows UI Automation, macOS NSAccessibility и др.) |
| Зрелость | До 1.0: API может меняться, версии закреплены (`=0.3.0`) |

- **GPUI живёт только в `apps/desktop` и UI-крейтах `vitagene-ui-*`** (см.
  `AGENTS.md`, ADR-0001): ядро, протокол и `vitagene-render` не импортируют
  `gpui`, это гарантирует Headless First.
- **GPUI 0.3.0 не даёт публичного API для пользовательских шейдеров, инстансных
  GPU-примитивов или внешних GPU-текстур в сцене.** Сцена — фиксированный набор
  примитивов (`Quad`, `Path`, `Shadow`, спрайты, изображения, `NativeView`).
- **Windows + release:** для шейдеров нужен `fxc.exe` из Windows SDK; debug
  обходится без него. **Toolchain:** `rust-toolchain.toml` → Rust 1.100.1.

## 6.2. Граница «UI ↔ ядро» и слои данных

Правила:

1. `apps/desktop` не импортирует внутренние типы мира/клеток/VM; только DTO из
   `vitagene-protocol` и `ViewFrame` из `vitagene-render`.
2. **Никакого прямого доступа к миру, ECS, CAS или SQLite из UI.** Команды и
   запросы идут через `SimBridge`/Simulation Gateway; UI не блокируется на тике.
3. Состояние мира принадлежит sim-потоку. UI хранит последний валидный кадр,
   UI-локальное состояние (камера, выделение, панели, раскладка) и производные
   структуры для отрисовки.
4. Долгие операции (save/restore/fork, импорт `.vgs`, загрузка геномов) идут в
   фоне; прогресс и ошибки — из протокола, без блокировки тика.
5. `ViewFrame` не содержит типов GPUI; `apps/desktop` только упаковывает его в
   вызовы отрисовки. Камера, LOD, culling, picking, hover и selection — слой
   UI/`vitagene-render`, не состояние мира.
6. **Sandbox** (будущее) — отдельный изолированный экземпляр движка, а не
   «тихий» режим живой клетки; в v1 wire-команд песочницы нет.

Три слоя данных не смешиваются:

| Слой | Владелец / назначение | Хранение и версии | В v1 |
| --- | --- | --- | --- |
| `WorldSnapshot` | Ядро; авторитетное состояние для checkpoint-ов | CAS `.vgo`/`.vgs`, входит в `state_hash` | Да |
| `SimFrameV1` | Sim worker → SimBridge; производный кадр для наблюдателей | Не хранится, не входит в `state_hash`/`ObjectKind`, камеро-независим (нет `selected_entities`/`view_bounds`) | Только `Full`; `Delta` отклоняется |
| `ViewFrame` | `vitagene-render` + `apps/desktop` | Никогда не сохраняется; экранные примитивы, picking-индекс, LOD | Да |

Привязка и устаревание: данные привязаны к `(world_epoch, branch_id, tick,
revision)` или `SnapshotRefV1 { world_epoch, branch_id, tick, revision,
snapshot_token? }`. Ответ с чужим/старым epoch, веткой, тиком или revision
игнорируется; `selection_generation` — UI-локальный счётчик смены выбора, не
wire-поле. Одна панель/инспектор читает данные из одного `SnapshotRefV1`.

## 6.3. Архитектура desktop-приложения

| Компонент | Тип | Ответственность |
| --- | --- | --- |
| `Workspace` | корневой `Entity` | Раскладка, панели, вкладки, глобальные actions и горячие клавиши |
| `ViewportView` | `Entity` + кастомный `Element` | Камера, pan/zoom/selection, отрисовка `ViewFrame`, picking |
| `InspectorView` | `Entity` | Выбранная клетка: Overview/Resources/VM/Trace, Q16.16, заглушки `Unavailable` |
| `TimelineView` | `Entity` | Графики/метрики, управление временем и скоростью (данные — по мере появления query) |
| `GenomeDebuggerView` | `Entity` | Genome Explorer/Editor, Live Debugger, трасса, breakpoints, Compare, Sandbox |
| `WorldBrowserView` | `Entity` | Миры, checkpoints, ветки, save/restore/fork, экспорт/импорт `.vgs`, verify/GC |
| `SimBridge` | сервис (не View) | Каналы к sim-потоку, latest-frame slot, подписки, состояние команд, ответы/события |

Общие design tokens v0 и базовые GPUI-примитивы (кнопки, modal, popover,
таблицы и т. п.) поставляет библиотечный крейт `crates/vitagene-ui-kit`
(`vitagene-ui-kit`, см. [ADR-0027](adr/0027-shared-gpui-ui-kit.md)).
`apps/desktop` и UI-крейты `vitagene-ui-*` потребляют его; доменные экраны,
состояние мира/сессии и интеграция с `SimBridge` остаются в потребителях.

Механики GPUI: `cx.new(...)` и `Context::notify()`; `actions!` + `KeyBinding`;
`FocusHandle` для вьюпорта и полей ввода; `background_spawn` для фоновой работы;
`window.on_next_frame`/`request_animation_frame` для коалесценции; `gpui::canvas`
или собственный `impl Element` (`request_layout` → `prepaint` → `paint`).

**Единый источник телеметрии (VIT-191):** канонический блок состояния
(`STATE` глиф+текст, `TICK`, `CELLS`, `FPS/HZ`, опционально `BONDS`) живёт
только в нижнем статус-баре; верхняя шапка содержит бренд/мир/epoch,
активный режим и глобальные действия, без state/source-чипов и tick; оверлеи
вьюпорта в Game View — только zoom, hover/selection и критичные баннеры;
`Play/Pause/Step/Speed` остаются только в нижнем timeline-панели; a11y
live-регион объявляет состояние и события без per-frame телеметрии.

## 6.4. UX-инварианты

1. **Наблюдение не изменяет мир.** Открытие панелей, камера, hover, выбор,
   переключение слоёв и чтение запросов не потребляют RNG и не меняют состояние.
2. **Частота кадров независима от частоты симуляции.** Медленный UI не
   блокирует тик; кадры коалесцируются, пропуски явны.
3. **UI никогда не редактирует мир или геном напрямую.** Только команды
   протокола; редактирование генома — черновик до явного apply.
4. **Любое вмешательство явно и журналируется** как внешний вход; UI показывает
   его статус и последствия, не маскируя под наблюдение.
5. **Данные привязаны к `(world_epoch, branch_id, tick, revision)` или
   `SnapshotRefV1`.** Устаревшие ответы не заменяют актуальные; смена epoch
   сбрасывает подписки и ссылки на сущности.
6. **Отсутствие данных ≠ ноль.** Показывать `Unavailable`/`Unknown`/«нет данных»
   с причиной; не подставлять 0, не интерполировать пропуски.
7. **Интерполяция только визуальная.** Инспектор, трасса, сравнение и графики
   читают committed state; на паузе/смене epoch и в отладчике `alpha = 1`.
8. **Аналитические ярлыки — не роли движка.** Нет `Predator`/`Worker`/`Queen`;
   только наблюдаемые описания поведения; «first evolved» запрещено при
   `Unassessed`.
9. **Раскладка, камера и выбор — UI-локальные.** Они не входят в мир,
   checkpoint, `state_hash` или `SimFrame`; layout не персистится в мире.
10. **UI не изобретает физических/биологических правил.** Контрол либо
    отображает реальную команду/запрос/метрику с единицами, либо недоступен с
    причиной.
11. **Каждое измерение имеет контекст:** тик/снимок, единицы, источник; raw
    Q16.16 доступен для копирования. Исторический просмотр не меняет текущий мир.
12. **Детерминизм важнее удобства:** трасса, точки останова и панели не меняют
    семантику исполнения; открытие отладчика не двигает мир.
13. **Game View по умолчанию, Dev Mode по запросу (VIT-192).** Основной UI
    использует человекочитаемые подписи (`Population`, `World`, `Live`,
    `Demo mode`, `Selected cell`, `Natural appearance`) и не показывает имена
    протокола/версии/технические метрики (`SimFrameV1`, `SimBridge`, `GetCell`,
    `GetCellVm`, `GenomeRefV1`, `PHN1`/`palette v1`, `NO ANALYTICS QUERY IN V1`,
    `UNAVAILABLE IN V1`, `GPUI 0.3`, `LOD`, `α`, `CPU ms`). `F3`, настройка
    `Dev mode` или команда палитры включают Dev Mode с техническими деталями и
    явным бейджем `◆ DEV` (глиф+текст); `dev_mode` — UI-локальная настройка
    `UiSession` (по умолчанию `false`, старые файлы без ключа читаются как
    `false`). `GPUI 0.3` вынесен из основной шапки в Help/About.
14. **Один показатель — одно место (VIT-191).** В обычном режиме `state`,
    `tick`, `cells`, `HZ/FPS` (и опциональные `bonds`) показываются только в
    нижнем статус-баре; верхняя полоса, оверлеи вьюпорта и строка summary
    нижней панели Population их не повторяют. Статус-бар читаем на 1024×576
    (компактные группы/разделители), полные значения доступны в tooltip/a11y;
    Dev Mode сохраняет технические детали (VIT-192) в статус-баре и
    технических оверлеях.
15. **Управление не занимает вьюпорт (VIT-193).** Постоянная многострочная
    подсказка внизу вьюпорта заменена компактной кнопкой `? Controls` /
    `? Управление` с `aria_expanded`, tooltip и focus-ring; по Enter/Space/клику
    открывается непрозрачный поповер `Mouse`/`Keyboard` с кнопкой
    `Open GUIDE (F1)`. `Esc`/клик-вне закрывают его и возвращают фокус на
    кнопку; состояние поповера UI-локальное (не сериализуется в `UiSession` и
    не влияет на мир), полный список хоткеев остаётся в GUIDE/Help и
    `aria_description` вьюпорта, а в Command Palette есть пункт
    `Controls / Управление`.
16. **Левый рельс — иконки и тултипы справа (VIT-194).** Кнопки rail —
    фиксированные квадратные иконочные кнопки с компактным глифом (kit `Glyph`)
    без текстовой подписи внутри; полное локализованное имя живёт в
    `aria_label` и tooltip. Hover/focus tooltip рисуется справа от панели во
    временном `anchored`-слое в пределах окна (1024×576 при масштабе UI
    100–150%), не обрезается у левого края и не меняет раскладку вьюпорта;
    `aria_toggled` отражает активную панель, hit-area ≥24 px, focus-ring 2 px
    cyan. Декоративных кнопок-заглушек (`W`/`L`/`S`) без действия в rail нет.

## 6.5. Состояния, команды и синхронизация

### Состояние UI и доступность команд

Ядро проецирует `SimState` (`Paused`, `Running`, `Stepping`, `Restoring`,
`Error`). UI добавляет только локальные состояния `NoWorld`, `Loading` и
pending-флаги `Pausing…`/`Starting…` (ожидание ответа/`StateChanged`, блокируют
повторные команды). Полный wire-контракт — в
[protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md).

- `Restore`/`Fork` возвращают `branch_id` и новый `world_epoch`, мир стартует в
  `Paused`; подписки/breakpoints сбрасываются, клиент переподписывается.
- Неудачный `Restore` возвращает предыдущее состояние: прежний мир остаётся
  валидным (`Failed`), а не превращается в `Error` (в `Error` — только если
  валидного мира нет).
- `Save` доступен в `Running`/`Paused` (протокол также допускает `Stepping`);
  статус задания — `JobStateV1` (`Queued`/`Writing`/`Committed`/`Failed`) через
  ответ и события `CheckpointStarted/Completed/Failed`, а не локальная догадка.
- Ошибки/сбои: `SimErrorV1` с кодом и `retryable`; последний валидный кадр
  сохраняется на экране, UI не зависает.

| Состояние | Доступные действия (кроме чтения/запросов) |
| --- | --- |
| `NoWorld`/`Loading` | Только UI-навигация; команд симуляции нет |
| `Paused` | `Play`, `Step`, `SetSpeed`, `Save`, `Restore`, `Fork`, frames/trace/breakpoints; будущие интервенции — по подтверждению |
| `Running` | `Pause`, `SetSpeed`, `Save`, frames/trace/breakpoints; `Play` — no-op |
| `Stepping` | `CancelStep`, `SetSpeed`, `Save`, frames/trace/breakpoints; `Restore`/`Fork`/`Step`/`Play` недоступны |
| `Restoring` | Команды → `Busy`; показать прогресс/оверлей, не принимая ввод за новый мир |
| `Error` | `Restore`, `Fork`, `GetCapabilities`/чтение; `Play` → `RecoveryRequired`, `Save`/`Pause`/`Step` отклоняются |
| Pending `Pausing…`/`Starting…` | Целевые команды ждут подтверждения; дублирующие нажатия игнорируются |

### Интерполяция и синхронизация кадров

- В v1 подписка только на `Full` (`SubscribeFrames`/`RequestKeyframe`); `Delta`
  отсутствует. Full-кадр проверяется по `world_id`, `branch_id`, `world_epoch`,
  `revision`, `frame_id`, `tick`; **побеждает последний валидный полный кадр**.
  Невалидный/устаревший кадр отбрасывается, UI запрашивает keyframe и
  ресинхронизируется; `FrameGap` и `TraceDropped` показываются явными баннерами
  с ресинхронизацией/перечитыванием, без молчаливой «склейки» истории.
- `SimBridge` хранит два последних валидных кадра одной эпохи/ветки для
  интерполяции. Интерполируются только позиция, радиус и энергия клеток (и
  визуальные атрибуты) линейно; новые клетки появляются с fade-in. `alpha`
  сбрасывается в `1` на паузе, `Restore`, `Fork`, смене epoch, открытии
  debugger/переходе по timeline и при любом разрыве.
- Визуальная интерполяция не используется для измерений; инспектор и панели
  читают committed state. Текущий demo-viewport уже следует этой схеме.
- Полноценный стриминг 1M клеток на 30 Гц при Full-only v1 невозможен: Delta/
  streaming — отдельный ADR этапа 8.

### Скорость, события, лимиты

- `SetSpeed` меняет только планирование реального времени (не dt/частоту/RNG).
  Рациональные пресеты v1: `1/8` … `32/1`; `Max` в v1 отсутствует — не
  показывать или помечать как отложенный.
- События — наблюдательный поток сессии с gap/resync, не durable-журнал всех
  действий клеток; `AcknowledgeEvents` и durable-лог в v1 отсутствуют.
  `JournalSegmentV1` хранит только внешние недетерминированные входы. Гарантии
  «без пропусков» для milestone-событий в v1 нет.
- Пагинация запросов: `limit` default **256**, max **4096**, курсор непрозрачен
  и привязан к снимку/сортировке/epoch; устаревший курсор → `StaleSnapshot`.

## 6.6. Визуальный язык и дизайн-токены v0

Стиль — научная лаборатория/микроскоп, а не стратегия. **Свечение и размытие
допустимы только во вьюпорте мира; элементы UI плоские, контрастные, читаемые.**
Единая система — текущие токены v0 (второй дизайн-системы/палитры нет).
Единственный источник истины для design tokens v0 и базовых GPUI-примитивов —
`crates/vitagene-ui-kit` (`vitagene-ui-kit`, [ADR-0027](adr/0027-shared-gpui-ui-kit.md));
`apps/desktop` и `vitagene-ui-*` потребляют его, создавать вторую палитру
запрещено. `Theme` инициализируется через `vitagene_ui_kit::init(cx)`;
семантические токены/поверхности документируются и проходят contrast-check до
добавления. `PreviewTheme` и портреты фенотипа остаются в
`vitagene-render`/`vitagene-ui-phenotype`, синтаксическая палитра редактора —
в `vitagene-ui-editor` (производная от базовых токенов), desktop
AccessKit/CVD/contrast-тесты — в `apps/desktop`.

| Токен | Значение | Назначение |
| --- | --- | --- |
| `bg` | `#05090F` | Фон окна |
| `panel` | `#060C14` | Панели, инспектор, таймлайн |
| `panel_alt` | `#070E17` | Верхняя/нижняя полосы |
| `line` | `#183042` | Границы, разделители |
| `cyan` | `#4DE8FF` | Основной акцент, активные элементы, focus-ring |
| `teal` | `#2AE6B4` | Позитивные метрики, статус Running |
| `amber` | `#FFC857` | Предупреждения, энергия, статус Intervention |
| `magenta` | `#FF5CD6` | Редкие события, мутации, выделение, статус Replay |
| `text` | `#D7F3FF` | Основной текст |
| `muted` | `#6C8CA3` | Второстепенный текст, подписи, статус Paused |
| `radius_sm` | 4 px | Кнопки, чипы |
| `radius_md` | 8 px | Панели, карточки |
| `grid` | 8 px | Базовый шаг отступов |

Дополнения к токенам (нормативно):

- **Семантика статусов:** `Running` — `teal`, `Paused` — `muted`, `Replay`
  (исторический режим/просмотр) — `magenta`, `Intervention` — `amber`; всегда
  дублируется иконкой и текстом, не только цветом. Ошибки/faults — иконка +
  подпись + существующий акцент.
- **Focus-ring:** 2 px `cyan` (#4DE8FF) с отступом 2 px, видим на всех
  фокусируемых элементах; не скрывается для мыши.
- **Минимальная hit-area:** 24×24 px для указателя (даже если глиф меньше).
- **Типографика:** системный sans для UI (12/13/16/20 px, line-height ≥1.4),
  системный mono для чисел/кода/asm (11/12/13 px); заголовки метрик — 11 px
  uppercase с увеличенным tracking. Новые шрифты не подключаются.
- **Контраст:** текст ≥ 4.5:1 (крупный ≥ 3:1), границы/иконки/focus ≥ 3:1 к
  соседнему фону; `muted` не единственный носитель смысла.
- **Anti-examples:** никакой декоративной спирали ДНК, красных «хищников»,
  фейковой анимации/пульсации ради эффекта, человеческих эмоций у клеток.
- **Kit-примитивы инспектора (VIT-199):** `InspectorSection` (контролируемый
  аккордеон: summary, опциональная иконка `(i)` с Tooltip, глиф ▾/▸,
  `aria_expanded`, Enter/Space, focus-ring 2 px cyan, compact-режим),
  `KeyValueRow` (muted ключ и значение, `Between`/`Start`, `min_w(0)` +
  ellipsis и полный текст в tooltip, mono-вариант) и `ProgressBar` (доля
  `0..=1` с клампом, `Role::ProgressIndicator` + numeric value/min/max,
  опциональные подпись/значение) предоставляются `vitagene-ui-kit` и
  используются desktop Inspector без локальной палитры.
- **Game View / Dev Mode (VIT-192):** переключение режима не вводит вторую
  палитру: человекочитаемые подписи Game View и технические подписи Dev Mode
  используют те же токены v0; бейдж `DEV` — `amber` + глиф `◆` + текст (не
  только цвет), а `GPUI 0.3` показывается в Help/About и Dev Mode, не в
  основной шапке.

Раскладка v0 (окно по умолчанию 1320×820): верхняя полоса 46 px, левый рельс
52 px, правая панель инспектора 310 px, нижняя область таймлайна 148 px,
статусная строка 26 px; центр — `flex-1` вьюпорт. Этап 0 повторяет эту
раскладку в статике. Раскладка/камера/выделение — UI-локальные и в мир не
сохраняются.

## 6.7. WorldViewport: рендеринг, LOD и управление

Требования: 2D-мир с биолюминесцентным свечением, полупрозрачными мембранами,
видимыми связями, тепловыми картами, плавным масштабированием; цель MVP —
10 000 клеток, путь к 100 000–1 000 000 (этапы B/C по ADR-0004).

### Контракт `ViewFrame` и этапы

- `vitagene-render` (без GPUI) получает снимок/`SimFrame` + `Camera` и строит
  `ViewFrame`: видимый прямоугольник, матрица мир → экран, LOD-уровень,
  отсортированные примитивы клеток/связей/полей, picking-индекс (стабильные ID →
  экранные bounds), флаг интерполяции.
- **Этап A (MVP, GPUI-native):** поля — низкоразрешённые слои (например,
  256×256) как `RenderImage` с билинейным растяжением; клетки — `paint_quad`/
  `paint_path` + спрайты гало из атласа; связи — `paint_path`; CPU picking без
  GPU readback. Цель — ≥60 FPS при 10 000 клеток (release), замеры обязательны.
- **Этап B (этап 8):** offscreen `wgpu` + презентация в GPUI (расширение GPUI
  внешней текстурой/инстансным примитивом, readback в `RenderImage` или
  гибрид); нельзя предполагать общий `wgpu::Device` с GPUI (D3D11 на Windows).
- **Этап C:** `vitagene-gpu` ускоряет поля; авторитетное состояние остаётся в
  CPU-ядре, GPU-результаты сверяются с эталоном или помечаются неточными.

### LOD

- **Текущий этап A (3 уровня):** `Far` (<1.6 px) — плоский quad, минимум
  0.8 px, без свечения; `Mid` (1.6–4.5 px) — свечение ×0.45 и связи; `Near`
  (≥4.5 px) — полная отрисовка. Связи, у которых оба конца `Far`, пропускаются;
  бюджет спрайтов 2400.
- **Целевой (будущее):** 5 уровней с порогами 1.5/4/12/32 px и гистерезисом
  ±10%, агрегированный `LOD0` (требует агрегированных данных).

### Окраска клеток, поля, связи

- Текущая окраска по kind/energy в demo — только демонстрация. Целевое:
  явный color mode + `palette_version`; цвет по хешу генома детерминирован и
  не использует RNG симуляции; энергия показывается как raw/capacity без
  скрытой нормализации; отсутствующие метрики скрыты/`Unavailable`; damage ≠
  mutation; никаких ролей `Worker`/`Soldier`/`Queen`/`Predator` — только
  наблюдаемые описания поведения.
- **Естественный фенотип (VIT-84):** режим `CellColorMode::PhenotypeNatural`
  берёт цвет из микса пигментов `PHN1` (`warm/cool/dark/sat`, палитра
  `PHENOTYPE_PALETTE_VERSION = 1`), `GenomeHash` остаётся диагностическим.
  В `Near`/`Mid` LOD мембрана рисуется ломаной (`PathBuilder::fill`) по
  форме `Round/Wavy/Lobed/Rod/Polygon` и внутренней обводкой стенки
  (`PathBuilder::stroke`); толщина и форма скрываются ниже
  `LOD_MIN_SHAPE_PX = 4 px`, в `Far` — плоский цвет. В desktop
  `GetPhenotypeTable` запрашивается только в этом режиме; `GetPhenotype`
  питает блок `PHENOTYPE · PHN1` в Inspector/Genome Lab (swatch, пигменты,
  толщина, форма, волнистость, cassette hex, digest, честный default при
  отсутствии кассеты). В HUD показываются palette version и легенда; форма и
  толщина в v1 косметические и не меняют радиуса коллизии. `Damage`/selection/
  hover-паттерны рисуются поверх и сохраняют приоритет.
- **Портреты и превью фенотипа (VIT-141):** `vitagene-render::preview` строит
  детерминированный (целочисленный Q16.16, без RNG/`state_hash`) RGBA-портрет
  из фактических `PhenotypeVisual`-полей для размеров 16/24/40/64+ px с LOD
  `Compact`/`Standard`/`Detailed`, тёмной/светлой темой, нейтральным default
  для отсутствующей/битой/усечённой `PHN1`, не-цветовыми паттернами пигментов
  и контрастной мембраной, а также `aria_label`/`alt_text`. `PreviewCache` /
  `PreviewAtlas` — LRU-кэш миниатюр по ключу
  `(phenotype_digest, palette_version, shape, size, theme)` с `Arc`/borrow
  хитами без рендера и аллокаций; `PreviewLayout` задаёт раскладку строки
  лидерборда (24 px) и Inspector (64 px). GPUI-виджет `Role::Image` с
  видимой подписью формы — в отдельном `vitagene-ui-phenotype`; golden PNG и
  manifest лежат в `crates/vitagene-render/tests/goldens/preview/`.
- **Компактный phenotype-инспектор Genome Lab (VIT-176):** правая колонка
  310 px использует `phenotype_inspector_compact`: превью клетки 64 px
  (`PreviewLayout::inspector`; заливка цветом фенотипа, геометрия мембраны
  `Round/Wavy/Lobed/Rod/Polygon` и внутренняя стенка пропорционально
  `wall_thickness_ratio()`, нейтральный default без `PHN1`), key-value
  карточки с фиксированной колонкой ключа 112 px (`KeyValueRow`
  `justify_start`), `ProgressBar` толщины, короткий 8-символьный digest с
  кнопкой Copy (в clipboard попадает полный 64-символьный digest, полное
  значение остаётся в tooltip/aria label) и раскрываемый `InspectorSection`
  Details (cassette hex, raw Q16.16 поля, архетип, default notice, caveats и
  legend). HUD Inspector сохраняет прежний `phenotype_block`/`metric_row`.
- Метаданные слоя поля: `field_id`, `layer`, channel/units, raw range, scale
  (`Absolute` по умолчанию; `Relative`/`Log` — будущее), derived flag, tick.
  Этап A может рисовать 1–2 низкоразрешённых слоя через CPU `RenderImage` с
  легендой; значения хранятся в исходном снимке, `ViewFrame` ссылается на
  дескриптор/индекс. Отдельный `GetField` в v1 отсутствует (см. 6.9).
- Связи: концы — в фактических точках прикрепления; сила ≠ сила/натяжение;
  при наличии данных `tension = clamp(|F| / F_break)`; никакой фейковой задержки
  транспорта. Состояния транспорта/сигналов — будущее.

### Выделение, picking и слои

- Выбор — `SelectionRef { world_epoch, branch_id, tick, revision, stable entity
  ref }`, а не «голый» `u64`; при смене epoch/мира ссылка сбрасывается.
- Picking: сначала ближайший по расстоянию (экранный радиус + slop), при
  равенстве — меньший стабильный ID; цикл кандидатов/Alt-список, multi-select
  и лимит 256 — будущее (в v1 клик/сброс и следование за выбранной клеткой).
- Левая панель слоёв — только визуализация (цветовой режим, слой поля, связи);
  переключение не меняет мир и не сохраняется в checkpoint.
- Гибель выбранной клетки: показывать `Dead` и последнее известное состояние,
  ID не переиспользуется; геном/линия доступны при наличии данных.

### Камера и управление (целевая схема)

- Координаты: мир — **y вверх**, экран — **y вниз** (как в текущем
  `vitagene-render`). Zoom — пикселей на единицу мира, zoom-to-cursor, clamp
  **0.02…64**.
- Целевые привязки: pan — средняя кнопка/Space+drag; LMB клик — выбрать,
  Shift+LMB — добавить, Ctrl+LMB — убрать, Shift+drag — рамка; колесо — zoom,
  Ctrl+колесо — точный zoom; `Space` — Play/Pause (подавляется при вводе
  текста и во время Space+drag); `F` — центрировать/фокус на выбранном (в v1
  «focus selection»), `Home` — вписать весь мир, `0` — сбросить zoom, `Esc` —
  снять выбор/остановить следование, стрелки — pan.
- **Текущее расхождение demo (задача миграции):** сейчас ЛКМ-перетаскивание —
  pan, `F` — вписать мир (Fit View), `Space` — Play/Pause, `Esc` — снять выбор.
- **Оверлеи вьюпорта (VIT-191):** в Game View поверх вьюпорта остаются только
  контекст камеры (zoom), hover/selection, follow/minimap и критичные баннеры
  (gap/resync/empty/error); заголовок `WORLD`, source-line, `cells/bonds/Hz/α`,
  LOD/visible, palette/field/phenotype-легенды скрыты до Dev Mode (`F3`), где
  технические детали возвращаются. Верхняя шапка не дублирует state/source/tick.
- **Кнопка Controls и поповер (VIT-193):** в левом нижнем углу вьюпорта —
  компактная кнопка `? Controls` / `? Управление` (`vitagene-ui-kit::Popover`,
  hit-area ≥24 px, focus-ring 2 px cyan, tooltip, `aria_label`/`aria_expanded`,
  шеврон как нецветовой индикатор открытия). Поповер показывает компактные
  группы `Mouse` и `Keyboard`, полный текст продублирован в `aria_description`
  и во вьюпорте, а кнопка `Open GUIDE (F1)` закрывает поповер и открывает
  Help/Guide. `Esc` и клик-вне закрывают поповер с возвратом фокуса на кнопку;
  состояние поповера transient (UI-локальное, не в `UiSession`/мире), а
  вьюпорт-хуки (`Space`/`F`/`Home`/`0`) не перехватываются, пока открыт
  поповер. Команда палитры `Controls / Управление` открывает GUIDE.
- **Навигация (реализовано, VIT-120):** в правом верхнем углу вьюпорта —
  детерминированный CPU-миникарта (`48×32` бинов по текущему committed-кадру без
  мутации мира и RNG): границы мира, прямоугольник камеры, маркер выбранной
  клетки/следования; клик/перетаскивание перецентрирует камеру с сохранением
  zoom; масштабируется под UI scale/DPR/compact-окно; при reduced motion —
  статичный маркер без анимаций; подписи и легенда не только цветом. Видимость
  миникарты (`minimap_visible`) переключается клавишей `M` (алиас
  `Ctrl+Shift+M`, кнопка в Inspector и палитра) и сохраняется в `UiSession`
  вместе с режимом следования (`follow_selection`); v1-файлы обратно
  совместимы. Нижняя панель frame summary — компактная (по умолчанию 96 px,
  минимум 76 px): без прежней диаграммы-баров, строка скорости и summary
  вынесены в отдельные строки, чтобы все пресеты скорости помещались в узком
  окне.
  - **Jump-to-cell:** палитра (`Go to cell…`, `Ctrl+Shift+F`) или кнопка в
    Inspector → Camera открывает prompt; принимаются decimal (`42`, `#42`),
    `0x`-hex и bare-hex с буквами (`2a`); найденная клетка выбирается и
    центрируется, отсутствующая/погибшая — честное уведомление без
    переиспользования ID.
  - **Follow selection:** переключатель в палитре/Inspector (`Ctrl+Shift+O`)
    следует за выбранной клеткой в том же контексте world/branch/epoch;
    авто-остановка с уведомлением при гибели/отсутствии клетки или смене
    контекста (Restore/Fork), `Esc` останавливает следование, сохраняя выбор;
    выбор другой клетки сбрасывает режим.
- Фокус-приоритет: modal → текстовый ввод/asm-редактор → popup/autocomplete →
  debugger-панель → панель workspace → viewport → глобальные shortcuts; ввод
  букв в редакторе не открывает панели, `Space` в поле не запускает симуляцию,
  `Ctrl+S` в редакторе сохраняет draft, а не checkpoint; конфликты
  переназначаемы. В Live Debugger `F11` не меняет живую VM.

## 6.8. Инспектор, Genome Lab и инструменты исследователя

### Inspector MVP (клетка)

- **Два состояния (VIT-196…198).** Пока клетка не выбрана, инспектор
  показывает сводку мира, окраску, слои полей, связи и камеру. Число
  клеток и связей приходит с кадром, базовая частота мира берётся из
  конфигурации его ветки и эпохи. При выборе наверху остаются паспорт,
  положение и действия «В фокус», «Следить», «Снять выбор». Остальное
  прокручивается отдельно. Снятие выбора возвращает разделы мира. При
  смене мира выбор и привязка старых данных сбрасываются.
- В меню окраски выбирается один режим. Семь слоёв в сетке из двух
  столбцов позволяют включить одновременно до двух полей. Пояснения
  к шкалам и режимам доступны по значку информации. Палитра общая,
  диапазон каждого поля свой. Стрелки перемещают выбор, Enter подтверждает,
  Esc закрывает меню. Недоступные и скрытые секции пропускаются при
  переходах с клавиатуры.
- **Показатели клетки.** Доля энергии равна текущему запасу, делённому
  на ёмкость по `WorldConfigV2` той же ветки и эпохи. При неизвестной
  ёмкости остаётся числовое значение без полосы. Для целостности единица
  равна 65 536 в исходном формате. Возраст, целостность, глубина рождения
  и перечень связей требуют ответа `GetCell`. До ответа выводится состояние
  запроса. Число активных сигналов из количества связей не выводится.
  Имя библиотечного образца появляется при единственном совпадении
  полного генома с учётом ISA. Короткая подпись оставляет полный
  идентификатор в подсказке. Геном выбранной клетки можно открыть
  в отдельной вкладке лаборатории.
- Источник: `GetCell` (0x1002) / `GetCells` (0x1003, фильтр `CellBoundsV1` +
  `PageRequestV1`) с `SnapshotRefV1`. Доступные поля `CellDetailsV1`: `genome`
  (`GenomeRefV1`), `x/y/vx/vy`, `orientation_q16_16`, `radius_q16_16`,
  `energy_q16_16`, `integrity_q16_16`, `phenotype_q16_16`, `age_ticks`,
  `birth_depth`, `bond_ids`. VM-состояние, сенсоры, ресурсы-реестры и
  организма в `CellDetailsV1` отсутствуют.
- Вкладки MVP (3–4 вместо 9): **Overview** (`CellDetailsV1` + геном через
  `GetGenome`/`DisassembleGenome`), **Resources** (поля, которых нет в v1, —
  `Unavailable` с пояснением), **VM** (до будущего `GetCellVm`/трассы —
  `Unavailable`), **Trace** (`SubscribeTrace`/`GetTrace` по выбранной клетке).
  Trace-панель и трактовка VM — по [13-debugger-contract.md](13-debugger-contract.md).
- Q16.16: показывать decimal, raw и hex (например, `65536` → `1.0000`,
  raw `65536`); копирование raw не идёт через округлённую строку. Единицы
  `u`/`E`/raw: `1u = 256 raw`, `1E = 65536 raw`. Различать Sim tick и VM tick.
- Один снимок на панель: все поля — из одного `SnapshotRefV1`; ответ для
  старого `revision`/epoch/тик игнорируется; `Unavailable` ≠ 0.
- **Organism Inspector** — только после появления `ComponentTracker` и
  запроса организма (`GetOrganism` в v1 отсутствует); показывать компоненту
  связности честно как недоступную, не подменять суммой клеток.
- **Режим разработчика (VIT-192, VIT-196).** По умолчанию у клетки видны
  жизненные показатели и геном, у мира — управление представлением.
  F3 добавляет сведения об источнике кадров, а для выбранной клетки
  ещё и данные протокола, VM, регуляции, трассы и полного фенотипа.
  Недоступные поля помечены явно и никогда не заполняются нулями.

### Genome Lab и Debugger (сводка)

Полный контракт — [13-debugger-contract.md](13-debugger-contract.md). Кратко:

- Genome Explorer/Editor: VGEN v1, `GenomeRefV1 { isa_version, digest }`,
  `GenomeId` ≠ hash; имена генов в VGEN v1 не уникальны, стабильных gene ID
  нет; выравнивание предполагаемое, если нет записи мутации. Черновик
  (`draft_id`/`revision`) неизменяем для мира; черновик ≠ интервенция, apply —
  после предусловий, по умолчанию checkpoint+ветка до и `UserIntervention`
  после, ошибка не меняет ветку; `SelectionOrigin` — черновик перечня (в wire
  v1 ещё не входит).
- Debugger: Live vs Sandbox; v1 — только tick-boundary, без intra-instruction
  stepping и «Next VM Cycle»; 7 cell-scoped breakpoints (`GeneEntry`, `Ip`,
  `Opcode`, `RegisterChange`, `Fault`, `IntentFormed`, `DivisionOrDeath`);
  трасса Off по умолчанию, ≤16 клеток, кольцо default 16 384 / max 262 144,
  `TraceDropped` явен; отсутствующие поля не выдумываются.
- Compare: UI-only diff + предполагаемое выравнивание, без заявлений о
  приспособленности. Sandbox: изолированный движок, сначала `VM-only`, без
  влияния на живой мир. Отклонены `regulatory_bias`, 41-op ISA, стабильные
  gene ID.
- `InjectGenome`/`EditGenome`/`EditEnvironment`/`ReplaceGenome` в v1 только
  зарезервированы (бэклог); UI не показывает их как доступные.
- **Phenotype inspector (VIT-176):** в 3-зонном Genome Lab (§6.10) правая
  колонка рендерит компактный `phenotype_inspector_compact` (превью 64 px,
  key-value карточки 112 px, 8-символьный digest + Copy полного digest,
  Details accordion); общий `phenotype_block` и `metric_row` Inspector HUD
  не изменены.

### Остальные инструменты (контрактные рамки)

- **Timeline:** preview ≠ `Restore`; исторический тик доступен только при
  совместимом checkpoint/replay; время брать из manifest/config
  (`sim_time_q32_32`, настраиваемая база), не хардкодить 60 Гц; перемотка не
  мутирует текущий мир. Нижняя панель называется коротко `Population` /
  `Популяция` (без `FRAME SUMMARY`/`SimFrameV1`), её summary в Game View — лишь
  подсказка про Timeline и не повторяет tick/cells/state из статус-бара;
  Play/Pause/Step/Speed остаются единственными контролами времени в этой
  панели (VIT-191).
- **World Browser:** разделять статус задания (`JobStateV1`: Queued/Writing/
  Committed/Failed), статус каталога (Committed/Pruned) и health verify — не
  сливать в один badge. Импорт `.vgs` — поэтапный (staged): проверка,
  сводка, без перезаписи; коллизии разрешаются явной политикой (skip/rename/
  reject), не молча.
- **Lineage Explorer:** отдельные графы клеток, геномов, HGT, видов и
  организмов; HGT — пунктирное ребро и не увеличивает вертикальную глубину
  рождения; «неизвестно» ≠ основатель; кластеры вида — эвристика на тик и не
  влияют на симуляцию.
- **Analytics/Milestones:** график обязан иметь единицы, окно/тики, source
  query, формулу, агрегацию, пометку пропусков и доступ к точному значению;
  агрегация UI (first/min/max/last) не скрывает raw; экспорт — Raw или
  Displayed. Показывать `SelectionOrigin`/происхождение; текущие milestone-
  детекторы упрощены (provisional) и не называются «first evolved», пока
  `Unassessed`; карточка milestone ссылается на доказательство/запрос.
- **Command Palette** (`Ctrl+Shift+P`): поиск по командам, ISA-мнемоникам и
  панелям; недоступные действия показываются с причиной; это не произвольная
  консоль.

### Режимы и сценарии

Единственный источник истины по 9 игровым режимам — [01-vision.md](01-vision.md)
(Genesis, God Mode, Evolution Lab, Survival, Arena, Directed Evolution,
Ecosystem, Observer, Multiverse). `Mode` (степень вмешательства/цель) отделён
от `Scenario`/`WorldConfig` (стартовые данные, seed, конфиг). Пять режимов и
«уровни L0–L4» из черновика `08-ux-ui...` не приняты; «уровни раскрытия UI» —
не более чем необязательная ненормативная эвристика. Полная настройка режимов —
этап 9.

После VIT-115 desktop использует единый с CLI парсер/валидатор сценариев
(`scenario_shared`, schema v1/v2, `deny_unknown_fields`-эквивалент и те же
ошибки). Каталог мастера читает все `scenarios/*.json` через общий
`AssetResolver`; отсутствующий/невалидный сценарий показывается как честный
`Unavailable`, а черновик `WorldConfig` строится из валидированного файла.
Кнопка подтверждения в Review запускает новый локальный `SimHost` в фоне из
`ScenarioFile` + `WorldConfigDraft`: живой мир не мутируется, wire v1 не
меняется, новый хост стартует `Paused` с новым `world_epoch`, а selection,
подписки, трассы и breakpoints сбрасываются только после успешного старта;
ошибка валидации/запуска оставляет текущую сессию нетронутой. Выбранный режим
показывается в верхней полосе и является UI-политикой сессии (не входит в
`state_hash`/checkpoint). Доступность инструментов режима и палитры выводится
из реального ответа `GetCapabilities` (`supports_trace`/`supports_breakpoints`,
protocol readiness) и фактических возможностей источника/репозитория
(v2-хост, checkpoint-репозиторий, локальный запуск сценариев), а не из
устаревших статических статусов.

## 6.9. Доступность, i18n, протокол, тестирование и текущее состояние

### Соответствие экранов и v1 API

| Экран / действие | v1 команды/запросы | Пробелы v1 (бэклог) |
| --- | --- | --- |
| Верхняя полоса, статус, скорость | `GetWorldSummary` (0x1001), `GetCapabilities` (0x1009), `Play`/`Pause`/`Step`/`CancelStep`/`SetSpeed` (0x0001–0x0005), события `StateChanged`/`SimulationError` | — |
| Viewport | `SubscribeFrames` (0x0009), `RequestKeyframe` (0x000A), `SimFrameV1` (Full), локальный picking | `GetField`, Delta-кадры (отдельный ADR этапа 8) |
| Inspector клетки | `GetCell` (0x1002), `GetCells` (0x1003), `GetGenome` (0x1004), `DisassembleGenome` (0x1005) | `GetCellVm`, `Sensors`, `ActionResolution`, `GetOrganism`, ресурсы клетки |
| Debugger / трасса | `SubscribeTrace` (0x000B), `UnsubscribeTrace` (0x000C), `GetTrace` (0x100A), `SetBreakpoint` (0x000D), `RemoveBreakpoint` (0x000E), события `BreakpointHit`/`TraceDropped` | `GetCellVm`, поля трассы из 13.4, песочница |
| Genome Lab | `GetGenome`, `DisassembleGenome`; v2 `ProposeIntervention`/`ApproveProposal`/`ExecuteIntervention` (`InjectGenome`/`ReplaceGenomeResetVm`) | `InstructionDescriptor` (core API); песочница/сравнение/apply реализованы (VIT-56/70), EditGenome не является v2-примитивом |
| Timeline / Analytics | v2.1 `GetAnalytics`, `GetMilestones`, `GetLineage` (при v2-хосте) | provenance/evidence поля milestone DTO, replay UI |
| World Browser | `Save` (0x0006), `Restore` (0x0007), `Fork` (0x0008), `GetCheckpoints` (0x1006), `GetCheckpoint` (0x1007), `GetJob` (0x1008) | `.vgs` staged import/export preview, retention/GC UI |
| Lineage / Organism | v2.1 `GetLineage`, `GetOrganism` | поля provenance/вида |
| Интервенции | v2 `ProposeIntervention`/`ApproveProposal`/`ExecuteIntervention` (`InjectGenome`, `ReplaceGenomeResetVm`, `EditEnvironment`) с policy/approval/idempotency/provenance | выделенные selection/removal команды, batch runner |

### Доступность, i18n, производительность

- Клавиатурная доступность всех ключевых действий, видимый фокус, статусы не
  только цветом, reduced motion (отключает необязательную анимацию/пульсацию),
  масштаб UI 75–200%, подписи к иконкам; AccessKit-роли — спайк и проверка
  (`test-support`).
- **VIT-118 (реализовано в desktop-оболочке):** GPUI 0.3 встроенный AccessKit
  подключён к реальному дереву окна (`vitagene-desktop/src/a11y_ui.rs`):
  роли/имена/описания/состояния (`aria_toggled`/`aria_selected`/
  `aria_expanded`, а также `disabled`/`live`/`live_atomic`/`modal` через
  прозрачную Element-обёртку, поскольку fluent API `Div` в GPUI 0.3 их не
  предоставляет), детерминированный порядок фокуса (top bar → rail → timeline →
  inspector → onboarding → viewport, последний элемент замыкает цикл на top
  bar), `Tab`/`Shift+Tab` по реальным контролам, модальная ловушка (фоновые
  контролы не tab-stop) и восстановление фокуса после закрытия overlay,
  активация `Enter`/`Space` через встроенный keyboard-click GPUI, focus-ring
  2 px cyan на каждом контроле, live-регион `Role::Status` (`Polite`,
  `LiveAtomic`) для Running/Paused/Error, FrameGap, TraceDropped, Intervention и
  breakpoint. Headless `test-support`-тест читает
  `Window::debug_a11y_tree_json` и проверяет именованные панели/кнопки/
  состояния/порядок фокуса/ловушку и keyboard-only сценарии Settings/Wizard/
  Palette/overlays. Границы: это не сертификация WCAG/экранных дикторов;
  отладочный JSON GPUI 0.3 не сериализует `disabled`/`live`/`modal`, поэтому их
  headless-проверка идёт через зеркало тех же флагов; `minimap-map` — указатель-
  вспомогательный элемент с клавиатурной альтернативой во вьюпорте; legacy токен `line` (#183042)
  имеет контраст 1.48:1 к фону вьюпорта и остаётся честным долгом (новые
  акценты/focus-ring проходят ≥3:1, текст ≥4.5:1, проверено тестом).
- **Command Palette (VIT-195):** заголовки строк — человекочитаемые названия
  без внутренних имён операций (`EditEnvironment`, `InjectGenome`,
  `ReplaceGenomeResetVm`) и длинных технических имён панелей (панель Population
  называется «Population»/«Популяция»); технические детали остаются в
  detail/тултипе/Dev Mode. Строка палитры обрезает label через
  `min_w(0)`/`overflow_hidden`/`text_ellipsis()`, правая колонка бейджа группы
  и шортката — `flex_none` и не перекрывается; detail показывается только у
  активной строки и не дублирует label («Play · Play» запрещён); модалка
  адаптивна и на 1024×576 имеет ширину около 620 логических px.
- **Левый рельс (VIT-194):** `RailAction::ALL` — шесть реальных переходов
  (`rail-genome-lab`, `rail-checkpoints`, `rail-timeline`,
  `rail-world-browser`, `rail-interventions`, `rail-ai-activity`) в прежнем
  порядке. Внутри кнопки — только односимвольный глиф `Glyph`; полное
  локализованное имя (EN/RU `rail.*`) задаёт `aria_label`, hover/focus tooltip
  и `Role::Tooltip`. Tooltip позиционируется справа от rail через локальный
  `anchored` слой с `snap_to_window` margin и не влияет на bounds rail/viewport.
  `aria_toggled` показывает открытый overlay; прежние декоративные `W`/`L`/`S`
  удалены. Headless-тесты проверяют 1024×576 и масштаб 100/125/150%:
  hit-area ≥24 px, фокус/hover tooltip справа и в пределах окна, EN/RU имена.
- **Game View / Dev Mode (VIT-192):** `dev_mode=false` по умолчанию; `F3`,
  Settings-переключатель `Dev mode` (доступное имя «Dev mode»/«Режим
  разработчика») и команда палитры `Toggle Dev Mode` меняют только
  `UiSession.visual.dev_mode` (ключ `dev_mode=true|false` в файле сессии;
  старые файлы без ключа → `false`, сброс сессии → `false`). Игровая копия
  EN/RU не содержит запрещённых технических имён, а Dev Mode восстанавливает
  технические детали; Help/About показывает `GPUI 0.3`. Headless-тесты
  проверяют отсутствие запрещённых токенов в Game View в обоих языках,
  появление бейджа `DEV` и технических секций в Dev Mode, сохранение/legacy и
  переключение F3/Settings/Palette.
- i18n: каталог строк, EN по умолчанию + RU; ISA-мнемоники, ID, единицы
  (`u`, `E`, `Q16.16`) не переводятся; пользовательские строки/имена геномов/
  детали ошибок санитизируются перед показом.
- Замерено на synthetic demo (release): ~120 FPS
  при 10 000 клеток, viewport CPU ~4.7 мс/кадр. Это демо, не симуляция.
  Жёсткого SLA по задержкам сверх цели ≥60 FPS при 10k нет; углублённые
  бюджеты и формулы кэшей/readback откладываются до профилирования.

### Тестирование и ручные сценарии

- UI-тесты: `gpui` `test-support` (headless-окно, ввод), golden `ViewFrame`
  для `vitagene-render`, smoke-тест открытия окна, бенчмарки вьюпорта.
- Ручной чек-лист (адаптирован; этап 3, если не указано иное):
  - **T01** наблюдение не изменяет мир (headless vs UI с камерой/инспектором/
    слоями/линиями — одинаковый hash на том же тике);
  - **T02** трасса и breakpoint не меняют результат/энергию/RNG при одинаковом
    числе завершённых тиков; **T03** breakpoint останавливает мир только на
    границе завершённого тика, продолжая — совпадает с контролем;
  - **T05** устаревший ответ инспектора игнорируется по epoch/тик/revision;
    **T06** выбранная клетка погибла → `Dead`/последнее состояние, ID не
    переиспользуется; **T07** память 64 Б/16 слов, OOB → `InvalidAddress` без
    изменения состояния; **T08** Q16.16: raw копируется без искажений;
  - **T16** фокус/клавиатура (Space в поле — пробел, Ctrl+S в редакторе —
    draft, Esc в modal — закрыть); **T17** доступность без цвета (Running/
    Paused, breakpoint/IP, warning/error, выбор, unknown vs 0);
  - **T20** неизвестный opcode: raw сохранён, предупреждение, безопасный
    fault, hash генома не меняется;
  - позже (этапы редактора/линий): **T09** устаревшая валидация draft
    отклоняется; **T10** конфликт правки/старый запрос отклоняются; **T18**
    HGT ≠ вертикальное рождение, линия ≠ вид.
- Не включены: T04 (delta-фикстура; Delta в v1 нет), T11–T15/T19 (будущие
  save/restore/timeline/overflow/renderer-сценарии).

### Текущее состояние и границы этапа 3

**Сейчас (после VIT-44, VIT-72, VIT-74, VIT-118):** headless-вертикаль
(`vitagene-scheduler` + `vitagene-headless`) работает: 60 Гц-цикл,
детерминированный state hash, G0-фототроф делится на тике 100, аудит
массы/энергии сходится, есть CLI и JSON-сценарии. `apps/desktop` подключён к
реальному `vitagene-scheduler::host::SimHost` через `SimBridge`
(`SchedulerBackend`). Доступны стартовая «Лагуна» с 64 основателями,
Play/Pause/Step/SetSpeed, `GetWorldSummary/GetCell/GetCells/GetGenome/
DisassembleGenome/GetCapabilities`, Inspector на `GetCell` с
`SnapshotRef`-корреляцией; `DemoFrameBackend` остался только явным fallback.
Подключены host-трасса и 7 cell-scoped breakpoints только на границе
завершённого тика, Genome Viewer и Live Debugger по выбранной клетке,
явные visual modes и CPU RenderImage heatmap-путь полей (при пустых
`field_tiles`/отсутствии данных — честные `Unavailable`), а также UX-оболочка:
wizard 9 режимов, onboarding, EN/RU i18n, accessibility baseline, UiSession,
Command Palette и Settings. Инспектор разбит на сворачиваемые группы с
персистентным состоянием в `UiSession` (`InspectorSectionState`), selection
идёт по identity `(world/epoch, branch, cell_id)` и перепривязывается к
каждому принятому кадру (LIVE без 30 Гц-мерцания). Пока мир Running,
`GetCell`-запросы не отправляются (хост строго требует актуальные
tick/revision, поэтому любой запрос был бы детерминированно `StaleSnapshot`);
in-flight `StaleSnapshot`/`Busy` молча отбрасываются, а точный `GetCell`
запрашивается сразу на Pause/Step; HUD показывает кэшированные детали с
пометкой «periodic refresh pauses while running / paused while running» вместо
жёлтого retry-баннера. UI-коалесцинг кадров не считается `FrameGap`, а
баннер уведомлений авто-скрывается через 5 секунд. Добавлены миникарта,
jump-to-cell и follow-selection (см. 6.7), а также:
- **Onboarding** (VIT-119): шаги завершаются только по реальным UI-событиям
  (Play/Pause/Step, `GetCell`/`GetGenome`, trace+breakpoint,
  Save→`Committed`/Fork, Genome Lab validation, field layers); Next/Back —
  только навигация; `Show me` открывает/фокусирует нужную панель; заблокированный
  шаг показывает `BLOCKED · <причина>` без побочных эффектов; состояние
  сохраняется в `UiSession`.
- **Help overlay** (`F1`, топбар, палитра): shortcuts/mouse, units/Q16.16,
  семантика `Unavailable`/Intervention/Replay, таблица ISA v1 из всех 45
  `OPCODE_DESCRIPTORS` с переходом в Genome Viewer и клавиатурной навигацией.
- **Tooltips** (hover/focus, не только цветом) для кнопок, палитры и строк
  opcode; rail-кнопки используют компактные глифы с полным именем в tooltip
  справа от rail (VIT-194); полное EN/RU покрытие видимых строк (включая подписи render-режимов
  через desktop-маппинг), ISA мнемоники/ID/единицы не переводятся. Подключены live
checkpoint Save/Restore/Fork с реальным каталогом (VIT-53/80, overlay
Checkpoints/Timeline), v2-интервенции с policy/capability/approval/
idempotency/checkpoint-before/provenance (VIT-65 core + desktop UI flow),
Genome Lab editor/compare/VM-only sandbox и реальный apply через v2
(VIT-56/70), а также host-исполнение v2 query DTO (`GetCellVm/GetField/
GetOrganism/GetLineage/GetAnalytics/GetMilestones/GetBranches/GetTraceV2`,
VIT-54/81). Подключён Timeline overlay (VIT-69: Analytics с Raw/Displayed и
units/window/source/aggregation/gaps, Milestones/DetectorState с честными
Unavailable для provenance, Event Log с identity/gap notices, checkpoint
preview/restore/fork; replay Unavailable). Подключён World Browser (VIT-71:
каталог branches/checkpoints/tags/pins, usage/dedup/physical bytes, verify,
staged `.vgs` import/export preview без мутации, Lineage DAG с различением
vertical/HGT, species heuristic и extinct archive с честными caveats;
`.vgs` apply и replay — Unavailable). Подключён AI Activity & Provenance
overlay (VIT-73: read-only track агентских действий/interventions/research
metadata, approval inbox с пересчётом content hash и trusted approve,
policy-гранты и двухшаговый pause/revoke действий агента, честный локальный
статус без fake online). Стартовая [«Лагуна»](../scenarios/README.md#desktop_livingjson)
создаётся по конфигурации `desktop_living_config`. Список из 32 позиций
повторяется дважды. На сетке 256×256 стартуют 64 клетки с 15 разными
программами (G0, G1 и G3–G15). В цикле из 600 тиков на свет приходится 480,
на темноту 120. Вероятность мутации при делении составляет 2 %, предел
популяции — 1024 живые клетки. Полевые слои
(`Light/Sun`, `Nutrients`, `Temperature`, `Toxins`, `Oxygen`,
`Carbon Dioxide`, `Signal`) запрашиваются через `GetField` v2.1 и рисуются
CPU `RenderImage` heatmap (1–2 слоя, переключатель в Inspector → Field
Overlays, throttle 30 тиков при Running, stale-легенды честные); модалки
закрываются кликом по затемнённому backdrop вне карточки (клики внутри
карточки защищены от всплытия), а скролл/pinch под модалкой не зумит мир.
Ещё не подключены: отдельные `Sensors`/`ActionResolution` DTO, durable
полная история Division/Death и сетевой remote транспорт; read-only MCP
адаптер реализован отдельным крейтом `vitagene-mcp` (VIT-104).

- **Режимы и запуск сценариев (VIT-115):** мастер читает каталог
  `scenarios/*.json` через общий `AssetResolver` и единый headless-парсер
  (`scenario_shared.rs`), черновик совпадает с валидированным файлом, а
  подтверждённый запуск в фоне поднимает новый локальный `SimHost`
  (`Paused`, новый `world_epoch`) и заменяет bridge только после успеха; при
  ошибке старая сессия остаётся рабочей. `world_epoch` растёт, selection/
  подписки/трассы/breakpoints сбрасываются, режим отображается в top bar и не
  входит в `state_hash`/checkpoint. Tool availability мастера/палитры/онбординга
  синхронизирована с реальным `GetCapabilities` и возможностями v2/checkpoint
  хоста (EditEnvironment, genome apply/inject, Analytics/Lineage и т. д.).
  Проверки: `apps/desktop/tests/unit/scenario_launch_tests.rs` и
  `apps/headless/tests/scenario_launch_parity.rs` (tick 0 / N ticks parity с
  `vitagene-headless --scenario`).

**Definition of Done этапа 3 (UX/UI):** headless-вертикаль + `SimBridge`
подключены к desktop; Full-кадры проходят проверку epoch/branch/revision с
сбросом alpha и баннерами `FrameGap`; проекция состояний и доступность команд
реализованы; вьюпорт этапа A (3 LOD-уровня, picking, SelectionRef, слои только
для визуализации); Inspector MVP по `GetCell`/`GetCells` + геном через
`GetGenome`/`DisassembleGenome`; базовый Live Debugger (чтение/трасса,
cell-scoped breakpoints, tick-boundary); клавиатура/фокус/non-color статусы;
ручные сценарии T01/T02/T03/T05/T06/T07/T08/T16/T17/T20 и golden/smoke-тесты
проходят; demo-пометка снята.

**Отложено на последующие этапы:** sandbox (сначала VM-only), редактор генома
с apply/checkpoint/`SelectionOrigin`, Compare, Timeline/history, World
Browser/`.vgs` staged import, Lineage/Species/Analytics/Milestones, Organism
Inspector, delta/streaming (отдельный ADR), масштаб/доступность-полировка
сверх этапа 3. Подробнее — [08-roadmap-and-quality.md](08-roadmap-and-quality.md).

## 6.10. Отсоединяемые панели: Genome Editor window (VIT-133)

Нормативное решение — [ADR-0016](adr/0016-detachable-genome-editor-window.md);
контракт редактора — [13-debugger-contract.md](13-debugger-contract.md)
(§13.14). Раздел аддитивен и не меняет существующий overlay-режим Genome Lab.

### Архитектура владения

- **`DesktopRuntime`** — один `Entity` на процесс, создаётся в
  `application().run` до окон и живёт в `App` global (`Global`). Это
  единственный владелец `SimBridge`/worker-thread, приёма кадров и ответов,
  общей сессии Genome Lab (`draft_id`/`revision`, buffer, validation,
  compare, sandbox, apply FSM, `ReferenceLibrary`), `UiSession` и записи
  `ui_session.txt`, а также реестра отсоединённых окон.
- **`VitageneDesktop`** (главное окно) и **`GenomeEditorWindow`** (отдельный
  root-view) — тонкие представления, держат `Entity<DesktopRuntime>` и
  per-window view-state. Второй `SimBridge`/`SimHost` не создаётся никогда:
  редактор не дублирует мир и не владеет протоколом. Наблюдение/открытие/
  перетаскивание окон не отправляет команды симуляции и не меняет
  `state_hash`/RNG (UX-инварианты 6.4).
- **Общее vs per-window:** общие — мост, последний committed frame/
  `SnapshotRef`, selection/`GetCell`-кэш, draft FSM и edit buffer, validation/
  compare/sandbox, apply state и `PendingLabApply` (не более одного in-flight),
  язык/масштаб/`UiSession`. Per-window — `active_tab` (с сохранением в
  `UiSession`), курсор/выделение текста, scroll offsets, hover/focus,
  `FocusHandle`/key-context, геометрия и pending-close prompt. В v1
  одновременно видима одна поверхность Genome Lab: overlay **или** detached
  окно; повторная команда «Open Genome Lab» при открытом редакторе
  активирует его через `Window::activate_window()`.
- **Pump:** `FramePipeline`/pump ответов и кадров живёт в runtime и
  идемпотентен; рендер любого живого окна проверяет `runtime.needs_pump()` и
  планирует `cx.on_next_frame`, callback вызывает `runtime.update(...)`.
  Поэтому закрытие главного окна не останавливает pump и доставку
  v2-ответов, пока открыт редактор. Симуляция всегда исполняется в
  worker-thread и не блокируется окнами.

### Окно и UX

- Overlay карточка (`max_w 1320`, `max_h 920`) остаётся fallback/компактным
  режимом. Кнопка **Pop out** в заголовке Genome Lab (и команда палитры)
  скрывает overlay (`Overlay::None`) и открывает `GenomeEditorWindow`.
  Корневой контейнер окна — `size_full()`, те же токены v0 (6.6), без
  затемнённого backdrop; вкладки Editor/Compare/Sandbox/Apply, заголовок
  содержит **Reattach** и закрытие. Фокус/клавиатура обрабатываются
  собственным `FocusHandle` окна: `Ctrl+S` — commit draft, `Esc` — закрыть
  apply-dialog/вернуть фокус; мнемоники ISA/ID/единицы не переводятся.
- **Общая 3-зонная раскладка (VIT-174):** overlay и `GenomeEditorWindow`
  рендерят один `genome_lab_ui::workspace`: слева навигация 240 px
  (`reference_library` G0..G15 + outline, собственный внутренний скролл),
  в центре `flex_1`/`min_h(0)` — редактор (viewport `flex_1`;
  `LAB_EDITOR_VIEWPORT_HEIGHT_PX = 420` остаётся только минимальной
  высотой/fallback; Explorer/Compare/Sandbox/Apply — вкладки центра), справа
  инспектор 310 px (фенотип, детали, validation, problems; собственный скролл).
  Page-level `overflow_y_scroll` вокруг Genome Lab отсутствует; снизу —
  слот единого статус-бара 24 px (детали статуса — VIT-177). На ширине
  < 1000 px (с учётом UI scale) боковые панели сворачиваются в переключаемые
  drawers `NAV`/`INSPECTOR` (`aria_expanded`, keyboard-only), центр остаётся
  читаемым без горизонтального overflow; overlay-карточка берёт размер от
  viewport (0.9×0.94, max 1320×920).
- **Навигация Genome Lab (VIT-175):** левая панель 240 px содержит
  вертикальный `GENES` outline (`OutlinePanelModel::visible_gene_entries`:
  `GENE` имя/индекс, `PRIORITY`, `COST`, число инструкций/слов; фильтр по
  имени; клик/Enter/стрелки переводят редактор на строку гена через
  `reveal_outline_target_in_view_model`; в Sandbox-режиме честно
  подсвечивается ген последнего шага/трассы только для текущего sandbox),
  фильтруемую `OPCODES` палитру из 45 `OPCODE_DESCRIPTORS` (номер: мнемоника,
  категория, поиск по мнемонике/операндам/описанию/категории EN/RU, подсказка
  с операндами/кодированием; клик/Enter вставляет
  `opcode_instruction_template` в курсор как одну undo-транзакцию, disabled
  без документа/во время apply; `aria-selected/disabled`, listbox options,
  focus ring, hit-area ≥24 px) и компактную секцию эталонных геномов G0..G15
  без горизонтального wrap-ряда. Существующий Outline (`Ctrl+Shift+O`)
  сохранён; узкие drawers рендерят те же секции.
- **Phenotype inspector Genome Lab (VIT-176):** правая колонка 310 px
  показывает компактный `phenotype_inspector_compact` (см. §6.7): превью
  клетки 64 px, swatch+RGB, глиф/класс формы, `KeyValueRow` с ключом 112 px,
  `ProgressBar` толщины, pigments/structure карточки, 8-символьный digest с
  Copy полного digest, Details `InspectorSection`; HUD Inspector не изменён.
- `WindowOptions` (GPUI 0.3.0): `TitlebarOptions.title = "VITAGENE · GENOME
  EDITOR"`, `window_bounds` из сохранённых bounds или
  `WindowBounds::centered(None, size(px(1280), px(900)), cx)`,
  `window_min_size: Some(size(px(900), px(600)))`, `is_resizable: true`,
  `is_minimizable: true`, `focus: true`, `show: true`,
  `kind: WindowKind::Normal`, `app_id: Some("vitagene".into())`. В GPUI
  0.3.0 нет owner/parent/transient и `window_max_size`; `icon` — X11-only,
  задаётся упаковкой. `App::open_window` возвращает
  `Task<Result<WindowHandle<_>>>`; pending `Task` нельзя ронять (отмена
  открытия), ошибка открытия → остаётся overlay + явная ошибка.
- **Персистентность `UiSession`** (тот же `version=1`, аддитивные ключи,
  неизвестные ключи игнорируются): `genome_editor_detached=true|false`,
  `genome_editor_tab=editor|compare|sandbox|apply`,
  `genome_editor_bounds=x,y,w,h` (+ при необходимости
  `genome_editor_bounds_state=windowed|maximized|fullscreen`). Bounds
  обновляются по `Context::observe_window_bounds`/`window.window_bounds()`,
  при восстановлении зажимаются в `PlatformDisplay::visible_bounds()`
  (`App::displays()`); повреждённые/внеэкранные значения → дефолт 1280×900.
  Пишет только runtime (атомарный `save_session_file`, dedupe по
  `last_persisted_ui`); flush на tab/detach/reattach/close/`on_app_quit`.
  При старте `detached=true` открывает detached-окно с восстановленным tab
  и bounds; содержимое черновика в `UiSession` не персистится (пустое
  честное состояние до загрузки генома).

### Жизненный цикл окон

| Событие | Поведение |
| --- | --- |
| Pop-out | Overlay скрыт, открыто одно `GenomeEditorWindow`; draft/apply/validation остаются в runtime; `detached=true`; повторный pop-out фокусирует окно |
| Закрытие главного окна при открытом редакторе | Main-view освобождается, runtime/`SimBridge`/мир/черновик живут; редактор показывает баннер и **Reopen main window** (новое main-окно на том же runtime, без второго bridge) |
| Reattach | Runtime снимает `detached`, переносит tab/cursor, открывает overlay Genome Lab в главном окне (при закрытом main — сначала открывает main), затем закрывает detached-окно через `remove_window()` |
| Закрытие detached-окна (X) | Если main открыт — reattach в overlay; если main закрыт — это закрытие последнего окна (prompt при dirty draft) |
| Закрытие последнего окна | `QuitMode::LastWindowClosed` → `cx.quit()`; при dirty draft/in-flight apply окно перехватывает нативный close через `Window::on_window_should_close` и показывает in-window modal (Cancel / Discard and close); программное закрытие идёт через тот же `request_close_window` helper |
| Выход приложения | `on_app_quit` — не отменяется GPUI; session-файл пишется синхронно/атомарно заранее; `Drop for SimBridge` шлёт `Shutdown` и `join()` worker |

GPUI 0.3.0 не предоставляет нативного confirm-диалога и межпроцессного
single-instance/focus-forwarding API. Внутри процесса — один runtime, один
`SimBridge`, одно detached-окно на панель; межпроцессный guard — отдельная
задача упаковки (риск/ограничение, не маскируется под реализованное).

### Bridge-safe операции и тесты

- Validate/Compare/VM-only Sandbox — локальные CPU-операции
  `vitagene-genome-lab`, не обращаются к `SimBridge`, не меняют мир/RNG;
  результаты привязаны к `revision`, stale-результаты отклоняются.
- Apply — только существующий protocol v2 flow (`Propose` → trusted local UI
  approve → `Execute`, host policy/approval/checkpoint/провенанс, ADR-0012);
  `ApplyWorldContext` берётся из общего runtime (последний committed frame +
  выбранная клетка), не из локального мнения окна. Один in-flight
  `PendingLabApply`; кнопки заблокированы во всех окнах; смена epoch/branch/
  selection сбрасывает apply-прогресс во всех окнах. При
  `worker_stopped`/ошибке моста apply недоступен с причиной, локальные
  validate/compare/sandbox работают, второй `SimHost` не создаётся.
- Тесты (`gpui` `test-support`, `TestApp`/`TestAppWindow` +
  `TestAppContext` где нужен `simulate_close`): pop-out→2 окна и фокус
  существующего; синхронизация draft/revision/validation/apply между окнами;
  stale-revision/двойной apply; reattach сохраняет tab/cursor/state;
  закрытие main при открытом редакторе + reopen без второго bridge;
  dirty-prompt (should_close `false` → Cancel/Discard → `remove_window`);
  in-flight apply блокирует закрытие; round-trip `UiSession`
  detached/tab/bounds и безопасный дефолт; детерминизм/`state_hash`
  неизменны от открытия/закрытия окон, validate/compare/sandbox. Помнить:
  `TestAppWindow::title()` в 0.3.0 возвращает `None` (TODO), а
  `VisualTestContext::simulate_close` лишь вызывает should_close handler и
  окно не удаляет.

## 6.11. Leaderboard / Hall of Fame UI (VIT-142)

Нормативная основа — [ADR-0021](adr/0021-cell-careers-and-leaderboards.md) и
`docs/protocol/sim-protocol-v2-queries.md` §5.10. Headless-контроллер и
GPUI-панель вынесены в отдельный крейт `crates/vitagene-ui-leaderboard`;
интеграция в `apps/desktop` (overlay, палитра/хоткей, read-only v2-запросы через
`SimBridge`/`SimHost`, роутинг действий) выполнена в VIT-142. Крейт не зависит
от desktop, ядра и редактора и ничего не мутирует (мир, RNG, `revision`,
`state_hash` не затрагиваются).

- **Headless-контроллер `LeaderboardModel`.** Вкладки `Cells`/`Genomes`/
  `Lineages` используют штатный `GetGenomeLeaderboard` (`0x400C`) с
  `RankingGroup`; фильтры `All/Alive/Dead`, окно `[from_tick, to_tick]`,
  genome/lineage, `min_age`, `min_observations`; поиск — локальный по
  загруженным строкам (в протоколе нет free-text поля). Сортировка по
  колонкам `Lifespan`, `Efficiency`, `Offspring`, `EnergyRate`, `MatterRate`,
  `Actions`, `Mutations` и произвольному `RankingMetric` через
  `LeaderboardQueryV1`; пагинация opaque-курсорами с добавлением страниц и
  сбросом при смене фильтра/сортировки/вкладки.
- **Snapshot-bound и stale-ignore.** Live-режим следует за новым committed
  snapshot с throttling (по умолчанию 500 ms / 30 тиков, настраивается);
  frozen удерживает снимок и игнорирует live-обновления. Ответы с чужим
  `request_id`/generation или устаревшим snapshot (включая ошибки)
  игнорируются и считаются stale. Состояния: `Unavailable` (нет снимка или
  хост отметил недоступность), `Loading`, `Empty`, `Error`, `Ready`.
  Запросы read-only: RNG, мир и `state_hash` не затрагиваются.
- **GPUI-панель `LeaderboardPanel`.** Компактная однорядная шапка (VIT-168,
  `LEADERBOARD_HEADER_HEIGHT_PX = 40`, высота до фильтров `<= 48 px` на ширине
  900–1440 px): локализованный заголовок `Hall of Fame` с inline-подзаголовком
  на широких окнах, вкладки `Cells`/`Genomes`/`Lineages` в той же строке
  (`TabList`/`Tab` с `aria_selected`), компактный статус-чип (`Role::Status`,
  без рамки/фона поля ввода: анимированный спиннер при `Loading`, глиф +
  короткий текст в остальных состояниях), live/frozen toggle, refresh и close;
  snapshot (epoch/tick/revision) показывается в hover-тултипе (`Role::Tooltip`)
  и `aria_description` статуса, отдельного loading-блока в теле нет. Под
  шапкой — однорядный тулбар фильтров (VIT-169, высота `<= 40 px` на ширине
  883–1440 px): inline поиск, сегмент `All`/`Alive`/`Dead` и кнопка
  `Filters (N)` (`Role::Button` + `aria_expanded`, подсветка счётчика при
  `N > 0`), открывающая `FilterDropdown`/`Popover` (`Role::Group` с
  aria-label) с шестью вторичными фильтрами, inline-редактированием и `Reset`;
  `N` считает все активные не-дефолтные фильтры, включая `Life != All` и
  исключая поиск; поповер закрывается повторным кликом, `Esc` и кликом вне,
  подсказки показываются только для focused/editing контрола; порядок Tab-зон
  `Tabs → Search → Filters → Headers → Table → Detail` сохранён. Далее
  компактная полоса top-3 (VIT-170, `LEADERBOARD_PODIUM_STRIP_HEIGHT_PX =
  56`, превью 24 px: глиф/ранг, кандидат, активная метрика сортировки и
  `Offspring`; клик открывает detail, `Role::Button`/aria), причём те же три
  кандидата исключены из таблицы: main table рендерит `table_len =
  visible_len - 3` строк начиная с visible index 3 / rank 4
  (`table_visible_index`, `table_row`), сохраняя `score.rank` 4..N; запросы
  остаются `page_size` (полная страница показывает `page_size - 3` строк
  таблицы, load-more добавляет следующую страницу), при 1–3 видимых строках
  таблица показывает `TableTopThreeOnly` без дублей. Читаемая таблица
  (VIT-171): 7 видимых колонок (`Candidate` merged rank+24 px preview+ID+
  genome/lineage, `Status`, `Lifespan`, `Efficiency`, `Offspring`, `Actions`,
  `Compare`), числовые колонки и заголовки выровнены вправо и используют
  mono-токен `Theme::typography.mono_family`; вторичные метрики (`EnergyRate`,
  `MatterRate`, `Mutations`) скрыты из таблицы по умолчанию, остаются в detail
  и сортируются через `Metrics` menu (`Popover`, `LeaderboardColumn::ALL`);
  зебра `panel`/`panel_alt`, hover `selection.opacity(0.45)`, selected
  `selection`; `Candidate` `flex_1`/`min_w 200`, фиксированные метрики
  помещаются в 883 px; row aria перечисляет все 7 метрик. Иерархия и контраст
  (VIT-172): `muted` проходит AA на `panel`/`panel_alt`/`viewport`
  (5.53/5.46/5.69:1), но на `selection` даёт 3.21:1 — вторичный текст
  выбранных строк/плашек использует `text` (9.86:1), `muted` на selection не
  применяется; `cyan`/`teal`/`amber` на selection дают 7.77/7.10/7.41:1,
  `magenta` (4.21:1) остаётся только рамкой/глифом ≥3:1, compared-текст на
  выбранной строке — `text`; hover-смесь `selection.opacity(0.45)` сохраняет
  ≥4.5:1; размеры текста — meta ≥11 px, body 12 px, title 13 px (токены
  `TEXT_META_PX`/`TEXT_BODY_PX`/`TEXT_TITLE_PX`), <11 px нет; декоративные
  рамки сняты, остались focus ring, активные таб/сегмент/метрика, выбранная
  плашка, compared checkbox, разделители и статусные акценты.
  Виртуализированная таблица на `uniform_list` (строится только видимый
  диапазон; тест 10 000 строк), detail drawer (портрет 64 px, полная
  career-таблица с raw/Q16.16/
  value/units, все счётчики, efficiency breakdown, censored/partial и причина
  смерти, lineage link) и compare до 3 кандидатов side-by-side с caveat-ами
  `Censored`/`Partial`/`DifferentGroup`/`MissingData`/`Incomparable` и без
  вердикта «лучше/хуже». Не-цветовые глифы+текст, `aria_*`, focus ring 2 px
  cyan, `Tab`/стрелки/`Enter`/`Space`/`Escape`, EN/RU-словарь с parity-тестом.
  Типизированные действия наружу: `LeaderboardAction::{OpenGenomeLab,
  ShowOnTimeline, ShowInLineage, FollowCell, Close}` (для мёртвой клетки
  `FollowCell` недоступен); исходящие запросы — `take_requests()`, действия —
  `EventEmitter<LeaderboardAction>`/`take_actions()`, уведомление о новых
  запросах — `EventEmitter<LeaderboardRequestsQueued>`.
- **Метаданные интеграции.** `LeaderboardCommand`/`command()` с id
  `leaderboard.open`, action id `open-leaderboard`, EN/RU palette title/
  description/keywords; хоткей `ctrl-shift-h` (`LEADERBOARD_SHORTCUT`,
  `matches_shortcut`).
- **Desktop-интеграция (VIT-142).** `apps/desktop/src/leaderboard_ui.rs`:
  `LeaderboardDesktopState` владеет `Entity<LeaderboardPanel>`, картой
  `bridge request_id (u128) ↔ model request_id (u64)` и очередью входящих
  ответов. `handle_v2_reply` перехватывает коррелированные ответы, а
  `leaderboard_drive(cx)` (из `on_animation_frame` после `poll_bridge`, при
  открытии/закрытии overlay и из keyboard-fallback) подаёт актуальный
  committed snapshot в `update_live_snapshot`, применяет ответы, вызывает
  `poll_refresh`, забирает `take_requests()` и отправляет `request.payload()`
  через существующий `SimBridge::v2_query` (read-only).
  `SchedulerBackend::apply_v2_query` передаёт
  `protocol_minor = payload.query_id().protocol_minor()` (minor 2 для
  `0x400C`), а результаты `CellScorecard`/`GenomeLeaderboard`/`GenomeScorecard`
  проецируются в `V2BridgeResult::Leaderboard(Box<LeaderboardPageV1>)`.
  Событие `LeaderboardRequestsQueued` выставляет `poll_requested`;
  `leaderboard_has_pending_work()` в `should_schedule_frame` держит pump, пока
  панель в `Loading` или есть in-flight запросы.
- **Ошибки и frozen/live.** В Live повторяемые ошибки хоста
  `StaleSnapshot`/`StaleEpoch`/`RevisionConflict`/`Busy` идут в
  `accept_transient_stale` (без терминального `Error`, с throttled-повтором);
  в Frozen они честно показываются как `Error` без перепривязки снимка.
  `CheckpointUnavailable`/`UnsupportedVersion` (включая demo-backend без v2)
  дают `Unavailable` с причиной, неожиданный вариант результата —
  локализованный `accept_error` (`leaderboard.unexpected_reply`); выдуманные
  строки не показываются.
- **Overlay, палитра, хоткей и i18n.** `Overlay::Leaderboard` рисуется в общем
  `modal_backdrop` как `Role::Dialog` (`leaderboard-overlay`) с child
  `LeaderboardPanel`; заголовок/подзаголовок локализованы ключами desktop
  (`leaderboard.*`). Команда палитры `leaderboard.open`
  (`PaletteAction::OpenLeaderboard`, группа Action, доступна всегда) и
  глобальный `Ctrl+Shift+H` (`matches_shortcut`, проверяется до focus-guard,
  добавлен в `HELP_SHORTCUTS`) открывают/закрывают overlay; `Ctrl+Shift+L` и
  `set_language` синхронизируют язык панели через `set_language`.
- **Фокус и действия.** Начальный a11y-фокус для `Overlay::Leaderboard`
  ставится на `LeaderboardPanel` (`sync_a11y_overlay_focus`), поэтому
  `Tab`/стрелки/`Enter`/`Space`/`Escape` обрабатывает панель, а `Escape` на
  backdrop закрывает overlay с возвратом фокуса к `vitagene-root`.
  При смене эпохи или ветки даже замороженный рейтинг сбрасывает выборку,
  сравнение и ожидающие переходы. Запоздалое действие из другого мира
  отклоняется. Явная команда `OpenGenomeLab` открывает геном в новой вкладке
  после сверки номера запроса и генома. Фоновое чтение оставляет прежний
  документ, путь и историю изменений в покое. Закрытие возвращает фокус.
  Скорости энергии и вещества используют Q48.16 с исходными единицами
  за секунду, при предельном значении выводится «≥». Панель ограничена
  рабочей областью окна. На узком экране детали переходят под таблицу.
  Доступны также переходы к времени, родословной и живой клетке.
  `ShowOnTimeline` выбирает/центрирует живую клетку либо показывает notice
  `leaderboard.notice.timeline_cell_missing` и открывает Timeline;
  `ShowInLineage` открывает World Browser на вкладке Lineage, выбирает узел
  (`world_browser_select_node_action`) и при отсутствии узла в уже загруженной
  линии показывает `leaderboard.notice.lineage_missing`; `FollowCell` для живой
  клетки включает follow (или центрирует, если follow уже активен), иначе —
  `leaderboard.notice.follow_unavailable`.
- **Проверки.** `cargo test -p vitagene-ui-leaderboard` (20 headless + 12 GPUI
  `test-support` + 3 unit-теста в `panel.rs`), `cargo test -p vitagene-desktop` (199 тестов, включая 4
  `leaderboard_tests`: палитра/хоткей/help/i18n, overlay+a11y-фокус+trap+EN/RU,
  реальный `SimBridge`/`SimHost` с frozen/live, пагинацией, сортировкой,
  фильтрами, detail/compare, PHN1-превью и роутингом действий, demo-backend →
  `Unavailable`), `cargo fmt -p vitagene-desktop -p vitagene-ui-leaderboard --
  --check`, `cargo clippy -p vitagene-desktop -p vitagene-ui-leaderboard
  --all-targets -- -D warnings`, `cargo check --workspace`,
  `dotnet run --file scripts/check-doc-links.cs`; подробности и ограничения — в
  [`crates/vitagene-ui-leaderboard/README.md`](../crates/vitagene-ui-leaderboard/README.md)
  и [`apps/desktop/README.md`](../apps/desktop/README.md).

## 6.12. Событийные VFX-анимации (ADR-0025)

Нормативная спецификация — [18-cell-vfx-animations.md](18-cell-vfx-animations.md),
решение — [ADR-0025](adr/0025-event-driven-cell-vfx.md). Анимации строятся
только по эфемерным событиям ядра (контактная атака `PUNCTURE`/`DIGEST`, урон,
смерть, `CellTransfer` по bond, нейронные импульсы/порог/пластичность и
broadcast-`EMIT`) и не влияют на `state_hash`, RNG, checkpoint и replay.
`FrameCellV1.visual_flags` остаётся fallback; `TRANSFER` показывает только
`N/F/B/M/D/X` (сырой `energy_raw` по связи не передаётся). Обязательны
не-цветовые глифы/подписи, LOD/бюджет активных эффектов, статичные маркеры в
reduced motion и сброс незавершённых эффектов на паузе/разрыве/restore/fork.

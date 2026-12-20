# 02. Архитектура

Этот документ фиксирует обновлённую архитектуру Vitagene относительно исходного
черновика: визуальной основой становится **GPUI**, а ядро симуляции остаётся
полностью независимым, headless и детерминированным. Детали принятых решений — в
[ADR](adr/), долговременное хранение — в [persistence-spec.md](persistence-spec.md).

## 2.1. Ключевое изменение относительно исходного черновика

| Область | Было в черновике | Стало |
| --- | --- | --- |
| UI и рендеринг | Bevy UI / Bevy Engine + React Genome Lab | **GPUI 0.3** как единая визуальная основа; Genome Lab встроен в desktop-приложение |
| Ядро | Rust + `bevy_ecs` + Rayon + wgpu | Rust, headless, без зависимости от UI; `bevy_ecs` только как библиотека ECS без Bevy Engine |
| Вьюпорт мира | Рендеринг Bevy | Поэтапно: нативные примитивы GPUI → offscreen `wgpu` + интеграция с GPUI ([ADR-0004](adr/0004-viewport-rendering-strategy.md)) |
| Поток исполнения | Не зафиксирован | Sim-поток с фиксированным шагом; GPUI-поток только отображает неизменяемые снапшоты и шлёт команды |
| Детерминизм | Заявлен как принцип | Фиксированная арифметика, RNG-потоки, детерминированное слияние, журнал команд и реплей |
| Персистентность | Бинарный формат + Zstd (идея) | CAS-репозиторий `.vgo` + SQLite-каталог, манифесты, ветки, portable `.vgs`, retention и GC ([persistence-spec.md](persistence-spec.md)) |
| Структура кода | 19 крейтов + apps | 19 крейтов сохранены как границы модулей (сейчас заглушки) + `apps/desktop`, `apps/headless`, опциональный `apps/server` |

Исходная идея «не привязывать ядро к игровому движку» сохранена и усилена:
**GPUI — это оболочка, а не движок мира.** Ядро можно запускать в CLI, на сервере,
в тестах и в будущем в WebAssembly без окон и GPU.

## 2.2. Принципы архитектуры

| Принцип | Требование |
| --- | --- |
| Emergence First | Сложное поведение возникает из простых правил мира и отбора |
| Genome Driven | Поведение клетки определяется исполнением её генома в GeneVM |
| No Hardcoded Species | Нет заранее запрограммированных видов, ролей и классов поведения |
| No Free Energy | Каждое действие имеет стоимость: инструкции VM, экспрессия генов, движение, связи, репликация |
| Local Knowledge | Клетка знает только доступное её сенсорам, рецепторам и памяти |
| Mutable Behavior | Мутации меняют непосредственно алгоритмы (инструкции), а не только параметры |
| Decentralized Control | Организм — связный граф клеток; допустима только вычисляемая компонента связности как индекс |
| Reproducibility | Seed + конфигурация + журнал внешних команд → воспроизводимый результат на эталонном CPU-бэкенде |
| Headless First | Ядро не зависит от GPUI, окон, GPU-рендеринга и ОС-специфичных API |
| Observable Everything | Любое значимое действие можно исследовать, залогировать и отладить |
| UI не управляет миром напрямую | UI отправляет команды и читает неизменяемые снапшоты; рендер не блокирует симуляцию |
| Extensible by Design | Новые инструкции, химические процессы и форматы версионируются |

Нарушение любого принципа — повод остановиться и пересмотреть решение через ADR.

## 2.3. Технологический стек

| Компонент | Технология | Примечание |
| --- | --- | --- |
| Ядро симуляции | Rust (edition 2024) | Headless, детерминированное, фиксированная арифметика |
| GeneVM | Rust | Собственная безопасная VM с бюджетом исполнения |
| ECS / хранение сущностей | плотные SoA-структуры; `bevy_ecs` без Bevy Engine там, где оправдано | Горячие циклы (поля, VM, клетки) — на SoA-буферах |
| Параллельные вычисления | Rayon | Детерминированное слияние результатов |
| Визуальная оболочка | **GPUI 0.3** (`gpui`, `gpui_platform`) | Только в `apps/desktop` |
| Вьюпорт мира | Этап A: примитивы GPUI; этап B: offscreen `wgpu` + презентация через GPUI; этап C: GPU-вычисления полей | [ADR-0004](adr/0004-viewport-rendering-strategy.md) |
| GPU Compute | `wgpu` / WGSL | Ускоритель, не источник истины |
| Headless CLI | Rust | Сценарии, пакетные эксперименты, бенчмарки |
| Персистентность | CAS-объекты `.vgo` + Zstd, SQLite-каталог, portable `.vgs` | [persistence-spec.md](persistence-spec.md) |
| Аналитика | Apache Arrow / Parquet | Внешние исторические агрегаты; не авторитетное состояние мира |
| Опциональный сервер | ASP.NET Core (`apps/server`, вне MVP) | Обёртка над CLI/данными; ядро остаётся на Rust |

Зафиксированные версии: `gpui = 0.3.0`, `gpui_platform = 0.3.0` на 2026-12-18.
GPUI до 1.0, поэтому версии пиннятся, а обновление проходит через ADR и smoke-тест
desktop-приложения.

## 2.4. Компоненты и потоки данных

```mermaid
flowchart LR
    subgraph Desktop["apps/desktop — GPUI"]
        UI["Панели · инспектор · редактор"]
        VP["WorldViewport"]
        GD["Genome Debugger"]
        SB["SimBridge"]
        UI --> SB
        VP --> SB
        GD --> SB
    end

    subgraph Worker["Sim worker thread"]
        SCH["vitagene-scheduler<br/>фиксированный тик"]
        SIM["Ядро: world · cell · genevm · metabolism · physics · ..."]
        FR["SimFrame snapshot"]
        SCH --> SIM --> FR
    end

    subgraph Headless["apps/headless — CLI"]
        CLI["Сценарии · эксперименты · бенчмарки"]
    end

    SB -- "SimCommand / SimQuery" --> SCH
    FR -- "Arc SimFrame + events" --> SB
    CLI --> SCH
    SIM --> PROTO["vitagene-protocol"]
    PROTO --> SB
    SIM --> VIEW["vitagene-render<br/>камера · LOD · draw data"]
    VIEW --> VP
    SIM --> STORE["vitagene-persistence<br/>CAS · checkpoints · replay · analytics"]
    GPU["vitagene-gpu · wgpu"] -. "опционально: поля и рендер" .-> SIM
```

Ключевые правила:

- **Sim worker** — единственный владелец изменяемого состояния мира. Он крутит
  симуляцию с фиксированным шагом и публикует неизменяемые снапшоты.
- **SimBridge** — двунаправленный канал: команды UI (`Play`, `Pause`, `Step`,
  `SetSpeed`, `Save`, `Restore`, `Fork`, редактирование среды) и запросы к данным
  (`GetCell`, `GetGenome`, `GetLineage`, `SubscribeTrace`); обратно — снапшоты,
  события и ответы. Внутри одного процесса канал может быть lock-free/`mpsc`;
  для внешнего сервера те же DTO сериализуются через `vitagene-protocol`.
- **GPUI-поток** никогда не вызывает тик симуляции и не держит замороженное
  состояние мира. Он читает последний полный снапшот и интерполирует отображение.
- **Backpressure**: UI может пропускать промежуточные кадры, но не блокирует
  симуляцию; ручные сохранения и команды не теряются молча.
- **`vitagene-render`** превращает снапшот и камеру в `ViewFrame` (LOD, culling,
  видимые клетки/связи/поля) без типов GPUI. `apps/desktop` рисует `ViewFrame`.

## 2.5. Крейты и приложения

Границы крейтов сохранены из исходной структуры workspace. На этапе 0 все крейты —
заглушки; наполняются по мере прохождения этапов дорожной карты. Циклические
зависимости запрещены; направление зависимостей — сверху вниз по слоям.

| Слой | Крейт / приложение | Ответственность |
| --- | --- | --- |
| L0 | `vitagene-core` | ID (`CellId`, `GenomeId`, `OrganismId`), `Tick`, фиксированная арифметика, RNG-потоки, хеширование, общие примитивы и конфиг |
| L0 | `vitagene-protocol` | Версионируемые DTO команд/запросов/событий, реестр типов и схем, каноническое кодирование; **не зависит** от persistence и симуляции |
| L1 | `vitagene-world` | Состояние мира: границы, чанки, пространственный индекс, сетки полей |
| L1 | `vitagene-genome` | Неизменяемые интернированные геномы, байткод, интернирование, мутации, сборка/дизассемблирование |
| L1 | `vitagene-cell` | Компоненты и жизненный цикл клетки: энергия, биомасса, мембрана, возраст, память, эпигеном |
| L2 | `vitagene-genevm` | Ограниченный интерпретатор, декодирование ISA, учёт топлива, буфер намерений `CellActions`, трассировка |
| L2 | `vitagene-chemistry` | Диффузия, адвекция, распад и реакции химических полей |
| L2 | `vitagene-physics` | Движение, столкновения, упругие связи, разрешение контактов |
| L3 | `vitagene-metabolism` | Преобразования ресурсов, сохранение массы и энергии, стоимость действий |
| L3 | `vitagene-signaling` | Локальные сигналы, рецепторы, транспорт веществ и импульсов |
| L3 | `vitagene-morphogenesis` | Правила прикрепления клеток, роста, дифференцировки и формы |
| L3 | `vitagene-evolution` | Репликация, применение мутаций, события рождения/смерти |
| L3 | `vitagene-lineage` | DAG происхождения, записи мутаций, демография линий |
| L4 | `vitagene-scheduler` | Фиксированный шаг, расписание подсистем, commit barrier, разрешение конфликтов действий, снимки; в будущем (после этапа 8) — in-process harness `Virtual Cluster`, сейчас не реализуется |
| L5 | `vitagene-persistence` | CAS-объекты, Zstd, SQLite-каталог, манифесты, checkpoints, restore, GC, `.vgs` import/export |
| L5 | `vitagene-replay` | Журнал внешних входов, проверка воспроизводимости, replay от checkpoint |
| L5 | `vitagene-analytics` | Метрики популяций, временные ряды, Parquet-агрегаты |
| L5 | `vitagene-render` | Адаптеры представления: камера, LOD, culling, `ViewFrame`; **без импорта GPUI** |
| L5 | `vitagene-gpu` | Опциональный `wgpu`/WGSL бэкенд для полей и GPU-рендеринга; не владеет истиной |
| App | `apps/desktop` (`vitagene-desktop`) | GPUI-оболочка: окно, панели, вьюпорт, Genome Debugger, `SimBridge` |
| App | `apps/headless` (`vitagene-headless`) | CLI: прогон сценариев, seed, тики, сохранения/восстановление, бенчмарки, без UI; в будущем — local-first Research Grid runner (seed sweep), распределённый вариант — после этапа 8 |
| App | `apps/server` (опционально, вне MVP) | ASP.NET Core health/API-заглушка; подключается позже через `vitagene-protocol` |

Зависимости L3-крейтов между собой (например, `metabolism` ↔ `signaling`) уточняются
при реализации; общие типы ресурсов и событий живут в `vitagene-core` или
`vitagene-protocol`, чтобы не создавать циклов.

### 2.5.1. Крейты редактора генома (VIT-123, ADR-0015)

Логика редактора генома разделена на headless-ядро и опциональный UI-слой
(см. [ADR-0015](adr/0015-genome-editor-core-crates.md)):

| Слой | Крейт | Ответственность |
| --- | --- | --- |
| Headless | `vitagene-genome-editor` | Единственный источник истины для синтаксиса/CST ассемблера, текстового буфера/выделения/истории, completion/hover/diagnostics/formatter и document/edit API; зависит только от публичных API `vitagene-genome` и `vitagene-genome-lab`; без `gpui`/UI/GPU, ФС, сети, `unsafe`, `f32`/`f64` |
| UI | `vitagene-ui-editor` | GPUI-виджет/вьюпорт/попапы и UI-локальная геометрия; префикс `vitagene-ui-*` разрешает `gpui`/`gpui_platform`; зависит от `vitagene-genome-editor`, не знает о мире и `SimBridge` |

`apps/desktop` остаётся владельцем мира, `SimBridge`, apply/compare/sandbox UI
и `GenomeLabState` и потребляет editor core. `vitagene-genome-lab` сохраняет
авторитетность `GenomeLab`/draft FSM, `ValidationReport`, `CompareReport` и
`Sandbox`; ISA v1, ассемблер/дизассемблер и `InstructionDescriptor` остаются
в `vitagene-genome`. Миграция `GenomeLabState`/редактора desktop — в
последующих карточках (VIT-124/125/126+), не в VIT-123.

### 2.5.2. Общий UI kit (VIT-180, ADR-0027)

Презентационный слой `apps/desktop` и UI-крейтов `vitagene-ui-*` разделён с
общей библиотекой `vitagene-ui-kit` (см. [ADR-0027](adr/0027-shared-gpui-ui-kit.md)):

| Слой | Крейт / приложение | Ответственность |
| --- | --- | --- |
| UI kit | `vitagene-ui-kit` | Единый источник design tokens v0 (`docs/06` §6.6, `Theme` через `gpui::Global`, инициализация `vitagene_ui_kit::init(cx)`) и общих GPUI-примитивов/виджетов; зависит только от `gpui` 0.3.0; `#![forbid(unsafe_code)]`; не зависит от ядра симуляции, `vitagene-protocol`, `vitagene-render`, мира, `SimBridge`, desktop i18n и AccessKit FSM |
| UI / App | `apps/desktop`, `vitagene-ui-*` | Потребители `vitagene-ui-kit`; сохраняют доменные экраны, локальную раскладку и адаптеры. `PreviewTheme` остаётся в `vitagene-render`/`vitagene-ui-phenotype`, синтаксическая палитра редактора — в `vitagene-ui-editor` как производная от базовых токенов, desktop AccessKit/CVD/contrast-тесты — в `apps/desktop` |

Публичные API существующих UI-крейтов при миграции сохраняются через
адаптеры/re-export; вторая палитра не создаётся.

## 2.6. Цикл симуляции

Симуляция идёт с фиксированным базовым шагом **60 Гц** независимо от FPS.
**Tick 0 — полностью материализованное начальное состояние**, подсистемы
начинают работу с тика 1 (`Tick::is_due(0) == false`, см.
[ADR-0006](adr/0006-simulation-contract.md)). Частоты настраиваются в конфиге
мира. После `T` тиков подсистема с частотой `f` выполнила ровно
`floor(T × f / base_hz)` шагов. Например, метаболизм с частотой 25 Гц
срабатывает 25 раз за 60 базовых тиков, чередуя интервалы в два и три тика.
Штатное расписание сохраняется. Старые прогоны с частотами, не делящими
базовую нацело, после этой поправки могут разойтись с прежней записью.

| # | Стадия | Частота (по умолчанию) | Что происходит |
| --- | --- | --- | --- |
| 1 | **Environment** | 20 Гц (каждый 3-й базовый тик) | Диффузия, адвекция, распад, свет, температура, течения, источники/стоки |
| 2 | **Perception** | 30 Гц (каждый 2-й) | Клетки читают поля, соседей, рецепторы; формируется вход для VM |
| 3 | **GeneVM Execution** | 30 Гц | Параллельное исполнение геномов; каждая VM пишет только в свой буфер `CellActions` |
| 4 | **Action Resolution** | 30 Гц | Проверка стоимости, разрешение конфликтов, применение намерений |
| 5 | **Metabolism & Signaling** | 10 Гц (каждый 6-й) | Обмен веществ, энергии, сигналами; реакции; обслуживание связей |
| 6 | **Physics** | 60 Гц | Движение, столкновения, деформация связей |
| 7 | **Evolution** | 30 Гц / по событиям | Репликация, мутации, рождение и гибель, разрыв/образование связей |
| 8 | **Commit & Analytics** | статистика 1 Гц; события постоянно | Фиксация коммита, счетчики, снапшоты, телеметрия, milestone-события |

Правила исполнения:

- Во время работы GeneVM клетка **не изменяет** мир и другие клетки напрямую.
  Она создаёт намерения (`MOVE`, `ABSORB`, `ATTACH`, `TRANSFER`, `DIVIDE`, …).
- `vitagene-scheduler` применяет намерения детерминированно: проверка допустимости →
  списание стоимости → разрешение конфликтов (приоритет действия, затем `CellId`
  как стабильный tie-breaker; случайность — только из RNG-потока клетки) → коммит.
- Рождение, смерть и разрешение действий применяются на границе коммита; только
  в этот момент разрешён захват согласованного снапшота для checkpoint.
- UI получает снимки с частотой, достаточной для плавной отрисовки (например,
  20–30 Гц), и интерполирует между двумя последними снимками.

## 2.7. Детерминизм и параллелизм

Детерминизм — свойство **эталонного CPU-бэкенда** (reference mode). GPU/float-режимы
могут быть не бит-в-бит детерминированными и явно помечаются как snapshot-only или
verified replay (см. [persistence-spec.md](persistence-spec.md), раздел 10).

**Независимость от плана исполнения (distribution-ready).** Одинаковые seed,
конфиг (`WorldConfig`), версии ruleset/ISA/engine и журнал внешних входов
`(tick, phase, sequence)` дают одинаковый канонический `state_hash` при любом
плане исполнения: числе потоков, порядке обхода чанков/пар, будущих локальном
параллельном и распределённом бэкендах. Владение вычислениями, размещение,
`WorkerId` и эпохи — эфемерная инфраструктурная метаинформация: она не входит
в авторитетное состояние, `state_hash` и RNG. Наблюдатель (камера, UI, вьюпорт)
никогда не активирует и не меняет симуляцию; мир bounded-first. Полный контракт
и инварианты NXS-001..016 — в [ADR-0010](adr/0010-distribution-ready-invariants.md)
и [14-nexus-decisions.md](14-nexus-decisions.md).

- **Фиксированная арифметика.** Авторитетное состояние мира и GeneVM используют
  целочисленные типы с фиксированной точкой (Q16.16 и целочисленные координаты
  чанков/тиков). `f32`/`f64` допустимы только в UI, рендеринге, камере и подготовке
  кадров; на границе ядра — явная конвертация.
- **RNG-потоки.** Никакого глобального `thread_rng`. Поток выводится из
  `(seed, tick, cell_id, stream_id)` или хранится как явное состояние; домены
  `stream_id` перечислены в реестре (`simulation`, `genevm`, `actions`,
  `mutation`, `fields`, `interactions`) и привязаны к канонической
  сущности/событию, а не к worker/потоку/порядку; алгоритм и версия PRNG входят
  в конфиг и снапшот. Counter-based RNG — только через новый ADR.
- **Порядок обхода.** В симуляции запрещены итерации по `HashMap`/`HashSet` без
  сортировки. Стабильные ID, плотные массивы, детерминированные порядки слияния.
- **Параллельное исполнение.** В штатном режиме один поток выполняет GeneVM
  последовательно. При нескольких потоках планировщик использует
  `std::thread::scope`. Каждый поток читает общий неизменяемый снимок мира
  и изменяет только свою часть состояний VM. Результаты поступают на слияние
  по номеру блока и затем по `CellId`. Разрешение конфликтов и редукции остаются
  в каноническом порядке. Размер блока GeneVM в `ExecutionRuntime` можно менять
  без изменения хеша. Геометрия мира, включая `WorldConfig.chunk_size`,
  фиксирована для сравниваемых запусков.
- **Журнал и реплей.** Сохраняются seed, конфиг, версия правил/ISA и журнал внешних
  воздействий. `seed` сам по себе недостаточен (см. persistence-spec, раздел 10).
- **Проверка VIT-32.** [Сценарий планировщика](../crates/vitagene-scheduler/tests/unit/execution_plan_tests.rs)
  сравнивает штатное исполнение и тестовые пулы Rayon на 1, 2, 4 и 8 потоках.
  Rayon выполняет те же задания GeneVM с обратной выдачей результатов.
  Меняется также порядок обхода соседей и подачи заявок на связь. В одном
  процессе два потока отдельно обслуживают левую и правую половины мира.
  Между половинами образуется связь. На тике 9 тест восстанавливает полный
  снимок v2 и меняет владельцев половин местами. У всех запусков один журнал
  с генезисом и тремя изменениями освещения, включая два на одном тике.
  До тика 18 включительно сравниваются хеши после фаз и внешних входов,
  а также `state_hash` и полный DTO на границе каждого тика.
  При расхождении тест указывает тик, первую различающуюся фазу и по возможности
  чанк, сущность и поле по снимкам завершённого тика. Отдельная проверка физики
  меняет порядок контактов четырёх тел на стыке чанков и сравнивает результаты
  за 12 тиков. Это локальные проверки конкретных сценариев без сети,
  моделирования доставки сообщений или отказов узлов.

  ```sh
  cargo test --locked -p vitagene-scheduler -p vitagene-physics --lib -- execution_plan --nocapture
  ```
- **Намерения и целостность.** Планировщик формирует канонический конверт
  намерения `(tick, phase, source_cell, source_gene_reference,
  source_instruction_address, action_ordinal, kind, target, payload,
  reservation_ref?)`; он живёт в scheduler/trace и не входит в 45-op ISA или
  горячий payload `CellActions`/`ActionIntent`. Политика конфликтов v1 —
  приоритет действия → `CellId`. Runtime handles, индексы и worker-метаданные
  не попадают в DTO и авторитетное состояние.
- **Два термина коммита.** `tick_commit` — согласованное завершение тика в
  памяти (commit barrier, `revision`, `applied_at_tick`; шлюз: `Applied`/
  `Completed`). `durable_commit` — объекты + манифест + CAS + SQLite
  зафиксированы (job `Committed`); по умолчанию не на каждом тике,
  `replication_factor = 1` не защита от отказа, а durability/health-метаданные
  живут в каталоге, не в `state_hash`.
- **`StateRootHash` v2 (VIT-34, [ADR-0022](adr/0022-state-root-hash-v2-and-authoritative-schema.md)).**
  Замороженные `VGSTATE1`/`Simulation::state_hash` остаются для v1/v2
  совместимости; новый placement-independent логический корень
  `vitagene-state-root-v2` (`algorithm_version = 2`) считается по 28 логическим
  коллекциям (`Cell`, `VmState`, `Bond`, `TransmissionJunction`, `Genome`,
  `LineageEvent`, `RngStream`, `FieldBlock` 64×64, очереди/резервы/таймеры,
  аллокаторы, счётчики, аудит-леджер, учебный career-ledger и `u128`
  instruction counters) с типизированными ключами; `chunk_size`, производные
  кэши/маркеры и replay/journal исключены. Диагностика —
  `diff_state_root_v2` (первое расхождение коллекции/листа + honesty caveat).
  `ManifestV1`/`.vgo`/`.vgs` не меняются; additive scheduler extension v12
  хранит явный external-matter ledger и `u128`/scoped счётчики инструкций.

## 2.8. Потоковая модель GPUI ↔ симуляция

```mermaid
sequenceDiagram
    participant UI as GPUI view
    participant Bridge as SimBridge
    participant Sim as Sim worker
    UI->>Bridge: SimCommand (Play, Step, Save, EditEnv, ...)
    Bridge->>Sim: mpsc / mailbox
    loop каждый базовый тик 60 Гц
        Sim->>Sim: подсистемы по расписанию
        Sim->>Sim: commit barrier
    end
    Sim-->>Bridge: Arc SimFrame (снапшот + события)
    Bridge-->>UI: notify / on_next_frame
    UI->>UI: prepaint → ViewFrame → paint
```

- **Sim worker** — отдельный поток (или пул с детерминированным слиянием). Владеет
  `World`, состоянием подсистем и checkpoint-сервисом. Во время checkpoint захват
  состояния краток и происходит на commit barrier, а кодирование/сжатие/запись идут
  в фоне (подробности и требования к задержкам — в persistence-spec).
- **GPUI-поток** — event loop приложения. Держит `Workspace` и дочерние `Entity`.
  Не блокируется на дисках, сети, компиляции или ожидании тика.
- **SimBridge** — прослойка в `apps/desktop` (или отдельный UI-крейт позже):
  владеет каналами, latest-value slot для снапшотов, очередью команд и подписками.
  Публикует в GPUI-мир только DTO из `vitagene-protocol`, не внутренние типы ядра.
- **Управление временем.** `Pause`/`Step`/`SetSpeed` — команды симуляции. Вьюпорт
  может запрашивать перерисовку через `notify`/`on_next_frame`; в паузе не крутит
  пустой busy-loop.

## 2.9. Протокол и внешние границы

- `vitagene-protocol` определяет версионируемые сообщения: `SimCommand`,
  `SimQuery`, `SimEvent`, DTO снапшотов и метаданных checkpoint. Внутри процесса
  допустимы владеющие Rust-структуры; для сервера/экспорта — каноническое
  бинарное кодирование (см. [protocol/save-format-v1.md](protocol/save-format-v1.md)).
- Протокол **не зависит** от `vitagene-persistence` и крейтов симуляции.
- `vitagene-persistence` потребляет snapshot DTO и не знает про ECS-память,
  указатели, GPU-буферы и производные кэши.
- Опциональный `apps/server` (ASP.NET Core, вне MVP) предоставляет только health и
  в будущем — удалённый доступ к экспериментам/метаданным; он не владеет миром.

## 2.10. Производительность и масштабирование

Главная ошибка, которой нужно избежать, — взаимодействие каждой клетки с каждой
(`O(N²)`). Используются: uniform spatial grid / spatial hash, чанки мира, плотные
массивы, батчевое исполнение VM, LOD и разные частоты систем.

| Система | Частота по умолчанию |
| --- | --- |
| Рендеринг | 60–144 FPS (дисплей) |
| Физика | 60 Гц |
| Сенсоры / GeneVM / разрешение действий | 30 Гц |
| Химические поля | 20 Гц |
| Метаболизм и сигналы | 10 Гц |
| Эволюционная статистика | 1 Гц |
| Checkpoint / сохранение | по политике триггеров |

Целевые уровни масштабирования (проверяются бенчмарками, а не обещаются заранее):

| Этап | Целевое количество клеток |
| --- | --- |
| Первый прототип | 1 000 |
| MVP | 10 000 |
| Оптимизированная CPU-версия | 100 000 |
| Гибридная CPU/GPU-версия | 1 000 000 |
| Экспериментальная серверная версия | 10 000 000+ |

Пример нагрузки GeneVM: 10 тыс. клеток × 30 Гц × 32 инструкции = 9,6 млн
инструкций/с; 100 тыс. клеток — 96 млн/с (без учёта физики, химии, сенсоров и
рендеринга). Это расчёт, а не измеренный бенчмарк.

Ориентир по оборудованию разработки: GPU 12 ГБ, эталонном ПК. Реальные
пределы фиксируются в `benchmarks/` (Criterion) и профилируются Tracy.

**Вьюпорт 100k+ и bounded capture (VIT-101, [ADR-0020](adr/0020-100k-viewport-capture-and-gpu-field-compute.md)).**
Производные кадры вьюпорта остаются неавторитетными и не входят в
`state_hash`/снапшоты. v1 `SimFrameV1` Full (лимиты 131 072 клеток / 262 144
связей / 32 MiB) не меняется; для 100k+ принят аддитивный версионированный
поток v2 ([sim-protocol-v2-viewport.md](protocol/sim-protocol-v2-viewport.md):
Keyframe/Delta/Page/Chunk/детерминированная Sample, ограниченная очередь,
`FrameGap`/backpressure). Прототип bounded capture в
`vitagene-scheduler::viewport_capture` ограничивает клетки/связи/байты и
детерминированный бюджет работы, поддерживает кооперативные слайсы и
неблокирующую очередь; переполнение даёт типизированную ошибку/`FrameGap` без
паники. Измеренный 100k synthetic passive: p95 4 527–6 151 мкс при пороге
≤ 8 333 мкс и cap 8 MiB (5.2 МБ учитываемой памяти); это не замер 1M. GPU field compute —
**No-Go (отложено)** до CPU-профиля P100K dense и parity
`CPU_FIXED_REFERENCE_V1` → `GPU_FIXED_VALIDATED_V1`; compute-шейдеров полей нет,
авторитетное состояние — CPU. Пробелы 100k snapshot/persistence churn — в
[scalability-100k-1m-path.md](research/scalability-100k-1m-path.md).

## 2.11. Структура репозитория

```text
Vitagene/
├── Cargo.toml                  # workspace: crates/*, apps/desktop, apps/headless
├── README.md
├── AGENTS.md
├── docs/
│   ├── README.md
│   ├── 01-vision.md … 10-glossary.md
│   ├── persistence-spec.md     # персистентность, checkpoints, эволюционная история
│   ├── protocol/
│   │   └── save-format-v1.md   # .vgo, .vgs, каноническое кодирование
│   └── adr/
├── crates/                     # 19 крейтов (сейчас заглушки)
├── apps/
│   ├── desktop/                # GPUI 0.3 оболочка
│   ├── headless/               # CLI
│   └── server/                 # опциональный ASP.NET Core (вне MVP)
├── shaders/                    # WGSL (позже)
├── genomes/{primitives,reference,experiments}/
├── scenarios/
├── benchmarks/
└── tests/
```

Каталог `apps/genome-lab` (React-заглушка из исходного черновика) удалён:
лаборатория геномов становится частью GPUI-приложения (см.
[ADR-0001](adr/0001-gpui-as-visual-shell.md)).

## 2.12. Связанные решения

- [ADR-0001 — GPUI как визуальная оболочка](adr/0001-gpui-as-visual-shell.md)
- [ADR-0002 — Headless-ядро и детерминизм](adr/0002-headless-deterministic-simulation.md)
- [ADR-0003 — Геномы и GeneVM](adr/0003-content-addressed-genomes-and-genevm.md)
- [ADR-0004 — Стратегия рендеринга вьюпорта](adr/0004-viewport-rendering-strategy.md)
- [ADR-0005 — Персистентность: CAS + SQLite + VGS v1](adr/0005-persistence-cas-and-vgs.md)
- [ADR-0006 — Контракт симуляции v1](adr/0006-simulation-contract.md)
- [ADR-0007 — ISA v1 (45 инструкций) и семантика](adr/0007-isa-v1-kept-and-semantics.md)
- [ADR-0008 — Simulation Gateway и протокол v1](adr/0008-simulation-gateway-v1.md)
- [ADR-0009 — Экономика v1](adr/0009-economy-v1.md)
- [ADR-0010 — Distribution-ready инварианты](adr/0010-distribution-ready-invariants.md)
- [ADR-0015 — Headless-ядро редактора генома и крейты редактора](adr/0015-genome-editor-core-crates.md)
- [ADR-0020 — Масштабирование вьюпорта 100k–1M: bounded capture, кадры v2 и GPU field compute](adr/0020-100k-viewport-capture-and-gpu-field-compute.md)
- [12-big-research-decisions.md](12-big-research-decisions.md) — итог разбора `big_research.md`
- [14-nexus-decisions.md](14-nexus-decisions.md) — разбор `Vitagene Nexus.md`: вердикт, соответствие этапам, отложенное
- [persistence-spec.md](persistence-spec.md) — полная спецификация хранения и checkpoint-ов
- [protocol/save-format-v1.md](protocol/save-format-v1.md) — бинарные форматы v1
- [protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md) — wire-протокол шлюза v1
- [protocol/sim-protocol-v2-viewport.md](protocol/sim-protocol-v2-viewport.md) — проект кадров вьюпорта v2 (100k+ streaming, additive к v1)

# StateRootHash v2 и полнота схемы снапшота v2

- **Карточка:** VIT-68 (Wave 5, docs-only дизайн-вход для VIT-34/VIT-53)
- **Дата:** 2026-12-19
- **Статус:** исследовательский документ; **не ADR** и не нормативный контракт.
  Он не меняет [persistence-spec.md](../persistence-spec.md),
  [save-format-v1.md](../protocol/save-format-v1.md) и принятые ADR. Всё, что
  описывает будущее поведение, помечено как **предложение**; формулу
  `StateRootHash` v2, имена типов и номера новых коллекций окончательно
  фиксирует отдельный ADR по OQ-10.
- **Связанные карточки:** VIT-34 (`StateRootHash` v2 + полнота схемы снапшота),
  VIT-53 (интеграция live checkpoint save/restore/fork), VIT-59 (векторы
  миграции/совместимости v2), VIT-32/VIT-57/VIT-35 (детерминизм при разном
  числе потоков и placement-independence), VIT-18/VIT-42 (внешние интервенции
  и провенанс), VIT-54 (DTO аналитики/линий).
- **Канонические основания:**
  [AGENTS.md](../../AGENTS.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [ADR-0010](../adr/0010-distribution-ready-invariants.md),
  [ADR-0005](../adr/0005-persistence-cas-and-vgs.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [persistence-spec.md](../persistence-spec.md),
  [save-format-v1.md](../protocol/save-format-v1.md),
  [sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md).
- **Связанные исследования:**
  [save-format-migration-vectors-v2.md](save-format-migration-vectors-v2.md),
  [parallel-determinism-design.md](parallel-determinism-design.md),
  [benchmark-plan-10k-100k-1m.md](benchmark-plan-10k-100k-1m.md).
- **Границы документа:** это только дизайн-вход. Документ не создаёт ADR, не
  меняет код, протоколы, существующие документы и golden-фикстуры, не запускает
  симуляцию и не генерирует двоичные эталоны.

> **Статус после VIT-34:** решения этого дизайн-входа приняты и реализованы в
> [ADR-0022](../adr/0022-state-root-hash-v2-and-authoritative-schema.md) и коде
> `vitagene-protocol::state_root_v2` (домены `vitagene-state-root-v2`,
> `algorithm_version = 2`, 28 логических коллекций, additive scheduler
> extension v12, golden-векторы `SRH2-00..08` в
> `crates/vitagene-protocol/tests/fixtures/state_root_v2_vectors.json`).
> Текст ниже сохранён как исторический дизайн-вход; при расхождении приоритет у
> ADR-0022 и нормативных спецификаций.

## 1. Что уже зафиксировано и как устроены хеши v1

### 1.1. Два разных хеша состояния в текущем коде

Сейчас в репозитории существуют два независимых механизма хеширования
авторитетного состояния. Их нельзя смешивать или считать одним и тем же
контрактом.

| Механизм | Где живёт | Домен | Что хешируется | Замечание |
| --- | --- | --- | --- | --- |
| `state_hash` манифеста v1 | [`manifest.rs`](../../crates/vitagene-protocol/src/manifest.rs), [`snapshot.rs`](../../crates/vitagene-protocol/src/snapshot.rs) | `b"VGSTATE1"` | Отсортированные дескрипторы секций `(kind, schema_version, logical_key, object_digest)` | Это корень **раскладки снапшота**, а не нормализованного логического состояния |
| `Simulation::state_hash` | [`hash.rs`](../../crates/vitagene-scheduler/src/hash.rs) | `b"vitagene-sim-state-v1"` | Прямая каноническая сериализация in-memory авторитетного состояния `Simulation` | Уже покрывает больше runtime-полей, чем v1 snapshot DTO, но не является `StateRootHash` v2 и тоже обязан быть заморожен как v1 |

Точная формула v1 `state_hash` манифеста (по коду):

```text
preimage = b"VGSTATE1"
        || section_count_le_u32
        || для каждой секции в порядке сортировки (kind_le_u16, logical_key):
             kind_le_u16
          || schema_version_le_u16
          || logical_key_len_le_u32
          || logical_key
          || object_digest[32]

state_hash = BLAKE3(preimage)
```

Особенности v1, важные для проектирования v2:

- `required` **не входит** в preimage `state_hash`, хотя входит в дескриптор
  манифеста. При этом `required=false`-секции (`JournalSegment`,
  `AnalyticsSegment`) всё равно входят в `state_hash`, если присутствуют в
  снапшоте: их наличие и digest меняют корень.
- `object_digest` каждой секции считается по домену `VGO1`:
  `BLAKE3(b"VGO1" || kind_le_u16 || schema_le_u16 || canonical_payload)`
  ([`vgo.rs`](../../crates/vitagene-protocol/src/vgo.rs)).
- Логические ключи v1 секций ([`dto.rs`](../../crates/vitagene-protocol/src/dto.rs)):
  - `WorldConfig`: `world_id` (16 байт);
  - `SchedulerState`, `RngState`, `PhysicsState`, `EvolutionState`: пустой ключ
    (singleton); `WorldSnapshot::state_hash()` тем не менее передаёт для
    `WorldConfig` ключ `world_id`, а для singleton — пустой ключ;
  - `CellPage`, `VmPage`, `BondPage`: `start_id` (`u64` LE, 8 байт);
  - `FieldTile`: `field_id u16 || layer u16 || chunk_x i32 || chunk_y i32`
    (`12` байт LE);
  - `Genome`: `isa_version u32 || BLAKE3("VGEG1" || isa_version || bytes)`
    (`36` байт);
  - `LineageSegment`, `JournalSegment`, `AnalyticsSegment`: `segment_id` (`u64`
    LE, 8 байт).
- v1 `state_hash` зависит от **страничной раскладки и тайлинга**: `CellPageV1`
  группирует клетки по `start_id` с шагом `PAGE_ID_SPAN = 4096`, `FieldTileV1`
  режет поле на тайлы `64×64` (`FIELD_TILE_WIDTH/HEIGHT`). Если две системы
  хранят одно и то же логическое состояние, но с другим размером страницы,
  другим тайлингом поля или другим набором опциональных секций, их v1
  `state_hash` различается. Для placement-independent `StateRootHash` v2 это
  неприемлемо.
- `Simulation::state_hash` (`vitagene-sim-state-v1`) покрывает: ключевые
  скаляры `SimConfig`; `tick`, `SimCounters`, аудит-леджер
  (`initial_matter_raw`, `initial_energy_pool_raw`, `heat_raw`,
  `external_energy_input_raw`, `matter_decay_sink_raw`); два stateful-потока
  `Pcg32` (`stream_simulation`, `rng_mutation`); текущие буферы всех каналов
  полей, flow-поле, накопленные стоки химии, сетки `organic_fuel` и
  `organic_detritus`; геномы, отсортированные по `GenomeId`; клетки,
  отсортированные по `CellId`; `VmState` по `CellId`; `pending_metabolic` по
  `CellId` (FIFO) и `divide_requests`; тела физики по `CellId`; связи по
  `BondId`; отображение `cell -> organism` и `next_organism_id`; записи линии в
  порядке `(birth_depth, genome_id)`; константный тег `Phase::TICK`.
- В `vitagene-sim-state-v1` **не обнаружены** (по чтению `hash.rs`) аллокаторы
  `next_cell_id`, `next_bond_id`, `next_lineage_id`, `next_event_seq`,
  `next_genome_id`, накопители фаз и запланированные события планировщика,
  хотя часть этих полей присутствует в `SchedulerStateV1`. Это отдельный
  пробел полноты, который StateRootHash v2 и схема v2 обязаны закрыть явно.
- Журнал replay и производная аналитика намеренно исключены из
  `vitagene-sim-state-v1`; провенанс внешних интервенций является sidecar и не
  входит в checkpoint/`ManifestV1`/`state_hash`/`ObjectKind`
  ([sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §7).

### 1.2. Почему v2 нужен как новый корень, а не замена байтов v1

[ADR-0010](../adr/0010-distribution-ready-invariants.md) §9 и
[14-nexus-decisions.md](../14-nexus-decisions.md) §14.3/§14.7 фиксируют:

- v1 `state_hash`, `ManifestV1`, `.vgo`/`.vgs` v1 и golden-фикстуры не
  меняются на месте;
- `StateRootHash` v2 — **placement-independent** корень, не зависящий от
  worker/раскладки чанков/`PlacementEpoch`/halo/кэшей/камеры/timestamps;
- будущая схема требует нового ADR (OQ-10), явных версий/доменов/канонических
  ключей/golden-векторов.

Следовательно, `StateRootHash` v2 — это:

1. новый домен и новая формула (не `VGSTATE1` и не
   `vitagene-sim-state-v1`);
2. корень над **логическими коллекциями сущностей**, а не над страницами,
   тайлами и порядком секций снапшота;
3. хеш, для которого `workers`, размер чанка, раскладка страниц, наличие
   halo-буферов, эпохи сессии, кэши и порядок завершения задач математически не
   входят во входные байты;
4. отдельно версионируемый артефакт: смена формулы, кодирования, ключей,
   набора коллекций или семантики схемы — всегда новая версия домена/алгоритма,
   а не «тихое» изменение байтов.

## 2. Предлагаемое определение канонического логического StateRootHash v2

> Внимание: весь раздел 2 — **предложение** для ADR VIT-34. Конкретные строки
> доменов, порядок полей и имена коллекций показаны как проект, чтобы у
> implementers был однозначный кандидат для обсуждения и golden-векторов.
> Окончательные значения утверждает ADR по OQ-10.

### 2.1. Примитивы канонического кодирования

Для v2 предлагается сохранить правила канонического кодирования репозитория
([`canonical.rs`](../../crates/vitagene-protocol/src/canonical.rs),
[save-format-v1.md](../protocol/save-format-v1.md) §1) и зафиксировать их
отдельно для logical state root:

| Примитив | Кодирование | Ограничения |
| --- | --- | --- |
| Целые `u8/i8/u16/i16/u32/i32/u64/i64` | Фиксированная ширина, little-endian, два дополнения для signed | `usize`, размеры указателей и платформенные типы запрещены |
| `bool` | `u8`: `0` или `1` | Иные значения — ошибка декодирования |
| `Fx` / Q16.16 | `i32` raw LE | В логическом состоянии только целочисленная/фиксированная арифметика |
| Q32.32 | `i64` raw LE | То же |
| `Vec2` | два `i32` LE (`x`, затем `y`) | Без padding |
| `Digest` | 32 сырых байта | BLAKE3-256 |
| `Option<T>` | тег `u8` (`0` = `None`, `1` = `Some`) + значение для `Some` | Явное различие «нет» и «ноль» |
| `bytes` | `len_le_u32` + байты | Явный лимит схемы; без trailing bytes |
| `string` | UTF-8 `bytes` | Нормализация только если задана схемой |
| `Vec<T>` / коллекция | `count_le_u32` + элементы в каноническом порядке | Лимит схемы; `usize` не пишется |
| Структура | Поля последовательно в порядке схемы | Без неявного padding |
| Перечисление | Стабильный числовой код (`u16`/`u8` по схеме), не Rust-дискриминант | Значения кодов не переиспользуются; неизвестный код — ошибка |
| Ассоциативная структура | `count` + записи, отсортированные по каноническому ключу | Дубликаты ключей — ошибка |
| Float | Запрещён в авторитетном логическом состоянии | `f32`/`f64` только в UI/рендере/подготовке кадров |

Дополнительные правила:

- Никаких адресов памяти, `Vec` capacity, выравнивания, `HashMap` iteration
  order, времени, идентификаторов worker/chunk/потока, эпох размещения.
- `NO_GENE`, `DeathCause`, `FaultKind`, `MutationKind`, `LineageFate` и другие
  перечисления кодируются явной таблицей стабильных кодов, а не `as u32` по
  текущему `repr` без контракта.
- Длины/счётчики — `u32` согласно схеме (как в v1 DTO) либо `u64`, если поле
  схемы явно `u64`; для каждого поля лимит объявлен в схеме.

### 2.2. Домены и формула корня (предложение)

Домены — ASCII-префиксы, передаваемые в BLAKE3 первыми байтами; они
обеспечивают separation от `VGSTATE1`, `VGO1`, `vitagene-sim-state-v1` и
друг от друга.

```text
root_domain       = b"vitagene-state-root-v2"
leaf_domain       = b"vitagene-state-root-v2/leaf"
collection_domain = b"vitagene-state-root-v2/collection"

leaf_digest(collection_kind, key, value) =
    BLAKE3( leaf_domain
         || collection_kind_le_u16
         || key_len_le_u32 || canonical_key_bytes
         || value_len_le_u32 || canonical_value_bytes )

collection_digest(collection_kind, schema_version, leaves sorted by key) =
    BLAKE3( collection_domain
         || collection_kind_le_u16
         || schema_version_le_u16
         || leaf_count_le_u32
         || leaf_digest_1 || ... || leaf_digest_n )

collection_descriptor =
    collection_kind_le_u16
 || schema_version_le_u16
 || leaf_count_le_u32
 || collection_digest[32]

StateRootHashV2 =
    BLAKE3( root_domain
         || algorithm_version_le_u16   // = 2 для этой версии формулы
         || collection_count_le_u32
         || collection_descriptor_1 || ...   // сортировка по collection_kind
         )
```

Правила композиции:

- Каждая **обязательная** логическая коллекция всегда представлена в корне,
  даже если она пуста (`leaf_count = 0`); это отличает «пустая коллекция» от
  «коллекция отсутствует» и не зависит от optional-секций хранилища.
- `schema_version` в дескрипторе — версия **логической схемы записи** этой
  коллекции, а не версия контейнера `.vgo`/`.vgs` и не `snapshot_schema_version`
  целиком. Смена логической схемы записи меняет корень и должна иметь явную
  политику миграции.
- Коллекции сортируются по `collection_kind` (числовой `u16`). Внутри
  коллекции листья сортируются по каноническому **типизированному** ключу
  (см. 2.3), а не по случайному порядку вставки.
- Дубликаты ключей внутри коллекции — ошибка захвата/валидации, а не
  «последний победил».
- `algorithm_version = 2` входит в preimage явно; смена любого правила из
  этого раздела (домены, примитивы, framing, сортировка, состав коллекций,
  размер логического блока поля) требует нового домена/версии
  (`...-v3`/`algorithm_version = 3`), а не переинтерпретации v2.
- Для диагностики `FirstDivergence` (VIT-32/VIT-35) предлагается дополнительно
  возвращать карту `collection_kind -> collection_digest`; сам
  `StateRootHashV2` остаётся единственным каноническим корнем.
- Плоский отсортированный корень выбран как минимально достаточный для
  VIT-34/VIT-53. Merkle-дерево/инкрементальный корень с доказательствами
  включения — отдельное расширение (новый домен/версия) и предмет бенчмарков
  масштабирования, а не молчаливая оптимизация v2.

### 2.3. Канонические ключи и логическое партиционирование

Ключи v2 привязаны к **стабильным сущностям и координатам**, а не к страницам
`start_id`, тайлам поля или runtime-чанкам. Предлагаемая таблица (имена и
числовые `collection_kind` окончательно резервируются ADR):

| Логическая коллекция (предложение) | Канонический ключ | Порядок сортировки |
| --- | --- | --- |
| `WorldConfig` | пустой ключ (singleton) | — |
| `SchedulerState` | пустой ключ (singleton) | — |
| `Cell` | `CellId: u64` LE (8 байт) | `CellId` по возрастанию |
| `VmState` | `CellId: u64` LE (8 байт) | `CellId` по возрастанию |
| `Bond` | `BondId: u64` LE (8 байт) | `BondId` по возрастанию |
| `Genome` | `GenomeId: u64` LE (8 байт) | `GenomeId` по возрастанию |
| `LineageEvent` | `event_id: u64` LE (8 байт) | `event_id` по возрастанию |
| `RngStream` | `stream_id: u64` LE (8 байт) | `stream_id` по возрастанию |
| `PhysicsBody` | `CellId: u64` LE (8 байт) | `CellId` по возрастанию |
| `PhysicsWarmStart` | `bond_id: u64` LE (8 байт) | `bond_id` по возрастанию |
| `FieldBlock` | `channel: u16`, `layer: u16`, `block_y: i64`, `block_x: i64` | Кортеж: канал, слой, затем `block_y`, `block_x` как signed-числа |
| `PendingAction` | `cell_id: u64`, `queue_index: u64` | Кортеж; `queue_index` — FIFO-индекс `0..len` внутри клетки |
| `DivideRequest` | `CellId: u64` LE | `CellId` по возрастанию |
| `OrganismMapping` | `CellId: u64` LE | `CellId` по возрастанию (или `OrganismComponent` по `OrganismId` — решает ADR) |

Правила для ключей и координат:

- **Отрицательные координаты.** Будущая модель `WorldPosition { chunk_x/y: i64,
  local_x/y: Q16.16 }` требует floor-div/Euclidean remainder
  ([14-nexus-decisions.md](../14-nexus-decisions.md) §14.3). В v2 signed
  компоненты ключа кодируются как фиксированные two's complement LE
  (`i64`/`i32`) и сортируются **по числовому signed-значению**, а не по
  байтовому `memcmp` little-endian. Это позволяет корректно упорядочивать
  отрицательные `block_y`/`block_x` и будущие chunk-координаты без ZigZag-хаков
  и без зависимости от порядка байтов.
- **Логические блоки поля.** Предлагается фиксированный размер логического
  блока `64×64` логических клеток поля, заданный константой спецификации
  корня, **не** конфигурационным `chunk_size` и не runtime `chunk_id`. Блок
  обрезается по границам мира (`width_cells × height_cells`), значения внутри
  блока — dense row-major. Runtime-чанки, halo и порядок обхода не влияют на
  ключи и байты. Размер логического блока — часть версии корня; его изменение
  меняет корень (открытый вопрос по производительности — §7).
- **Слой поля (`layer`)** — явный стабильный код (текущий буфер, следующий
  буфер, flow-поле, органические сетки и т.п.), определённый схемой v2, а не
  позицией в `Vec` или номером тайла.
- **Очереди.** `PendingAction` сохраняет FIFO-порядок как часть ключа
  (`queue_index`), а полный `ActionEnvelope` — как значение; порядок разрешения
  конфликтов (`priority desc → source CellId asc → tick asc →
  action_ordinal asc`) не зависит от worker’ов.
- **Пустые ключи** допустимы только для singleton-коллекций; для остальных
  ключ должен быть непустым и канонически закодированным.

### 2.4. Что входит и что не входит в StateRootHash v2

| Входит в корень (авторитетное состояние) | Не входит в корень (эфемерное/производное/метаданные) |
| --- | --- |
| Семантическая конфигурация мира: `world_id`, `seed`, геометрия/топология, ставки/правила, `ruleset_hash`, `isa_version`, `determinism_profile`; поля конфигурации, влияющие на будущие тики | Runtime-раскладка: `workers`, `worker_id`, размер/номера чанков, `chunk_size` как способ хранения, halo-буферы, порядок завершения задач |
| `tick`, `sim_time_q32_32`, фаза, аккумуляторы фаз, запланированные события/таймеры, все аллокаторы `next_*` | `PlacementEpoch`, `world_epoch`/`ExecutionEpoch`, `revision`, `tick_commit`/`durable_commit` и прочие эфемерные эпохи/метаданные durability |
| `SimCounters`, аудит-леджер массы/энергии/тепла/внешних входов/стоков | Производные индексы: spatial index, component cache, `last_metrics`, `last_chemistry_report`, кэши, scratch-буферы (`action_buf`, `vm_slot`), capacity/выравнивание памяти |
| Ячейки: все поля `Cell`, включая `u64` возраст, резервы/таймеры жизненного цикла, `bond_slots`; `VmState` целиком | Наблюдение: UI, камера, `SimFrame`, трасса, breakpoints, телеметрия, бенчмарки, wall-clock/timestamps |
| Связи `Bond`, тела `PhysicsBody`, remainder’ы, warm-start импульсы, solver version | Durable/catalog metadata: `CheckpointId`, причина/parent checkpoint, время создания, теги, pin’ы, имена веток, пути файлов, SQLite-каталог |
| Поля: значения всех каналов (включая буфер, если он влияет на будущее), flow-поле, химические стоки, органические сетки | Провенанс-сайдкар, `ActorId`/`ProposalId`, промпты/секреты, `ProvenanceRecordV1` (ADR-0012) |
| Геномы: `GenomeId -> (digest, canonical bytes)`, `next_genome_id` | Replay-журнал как история внешних входов (хранится отдельно; не авторитетное состояние мира) и производная аналитика, если они не влияют на будущее |
| Линия: полные `MutationRecord`/`LineageEdge`, `next_event_id` | Тестовый RNG Virtual Cluster и иные внешние тестовые воздействия |
| Организмы: авторитетная проекция `cell -> organism`, компоненты (если влияют на будущее) и `next_organism_id` | Zstd-сжатие, `.vgo`/`.vgs` framing, страницы/сегменты/тайлы, порядок секций в файле, `required`-флаг хранилища |
| Очереди `pending_metabolic`, `divide_requests`, резервы и таймеры; RNG-потоки: алгоритм/версия, состояние, increment/counter | Целочисленные «дыры»/слоты контейнеров `Vec`, адреса, идентификаторы потоков ОС |

Примечание о replay-журнале: он остаётся обязательным для replay/диагностики и
хранится как опциональные `JournalSegment`/`AnalyticsSegment`, но его наличие
или отсутствие и его digest **не должны** менять `StateRootHashV2`. Это
сознательное отличие от v1 `state_hash`, где optional-секции входят в preimage,
если присутствуют.

## 3. Аудит v1 snapshot DTO: реальные поля, пробелы и предложения v2

Ниже — сверка фактических структур текущего кода (`Cell`, `VmState`, `Bond`,
`PhysicsBody`, `World`, `Chemistry`, `Simulation`, `LineageGraph`,
`ComponentTracker`, `GenomeStore`, `Pcg32`) с v1 DTO
([`dto.rs`](../../crates/vitagene-protocol/src/dto.rs),
[`snapshot.rs`](../../crates/vitagene-protocol/src/snapshot.rs)). v1 не
изменяется; таблицы задают требования к v2 и объясняют, почему миграция v1→v2
не может быть простым «дополнить нулями».

### 3.1. `CellPageV1` против `Cell` / `LifecycleState`

В v1 `CellPageV1` содержит только: `start_id`, `ids`, `pos_x_q16_16`,
`pos_y_q16_16`, `vel_x_q16_16`, `vel_y_q16_16`, `orientation_q16_16`,
`age_ticks: Vec<u32>`, `integrity_q16_16`, `energy_q16_16`,
`resources_q16_16`, `phenotype_q16_16`, `genome_digests`.

| Поле/аспект | v1 `CellPageV1` | Авторитетный источник в коде | Пробел/риск | Предложение v2 |
| --- | --- | --- | --- | --- |
| Возраст | `age_ticks: u32` | `Cell.age_ticks: u64` ([`cell.rs`](../../crates/vitagene-cell/src/cell.rs)) | Усечение после `u32::MAX`; уже отмечено в [14](../14-nexus-decisions.md) §14.6 и ADR-0010 Follow-up | `age_ticks: u64` без усечения; golden-границы `0`, `u32::MAX`, `u32::MAX+1`, `u64::MAX` |
| Геном | Только `genome_digests` | `Cell.genome: GenomeId` + `GenomeStore` | Digest не заменяет стабильный `GenomeId` и не покрывает аллокатор `next_genome_id` | Хранить `genome: GenomeId`; digest — проверяемая производная по коллекции `Genome` |
| Ресурсы/пулы | Одна колонка `resources_q16_16` | `energy_raw`, `n_raw`, `f_raw`, `b_raw`, `m_raw`, `d_raw`, `x_raw` | Свёртка шести пулов в одно число необратима и теряет состав клетки | Явные поля `n_raw`, `f_raw`, `b_raw`, `m_raw`, `d_raw`, `x_raw` (каждое `i32` LE) |
| Радиус | Нет | `Cell.radius: Fx`; также `PhysicsBody.radius` | Потеря геометрии/коллизий; дублирование с телом физики | Явное поле радиуса либо единая авторитетная точка (см. §3.6 и OQ) |
| Идентичность/история | Нет | `birth_tick`, `birth_depth` | Теряются birth-метаданные, влияющие на эволюцию/линию | Включить `birth_tick: u64`, `birth_depth: u32` |
| Повреждение/свет/жизнь | Нет | `damage_raw`, `light_accumulator_raw`, `alive` | Будущие тики зависят от повреждения и светового аккумулятора | Включить явно; `alive` не выводить только из `lifecycle` без проверки инварианта |
| `orientation`, `phenotype` | Есть колонки | В `Cell` таких полей **нет** (по текущему коду) | «Фантомные» поля без источника; миграция может записать нули и исказить состояние | Для v2 явно: удалить/зарезервировать или определить реальный источник; не заполнять default молча |
| Жизненный цикл | Нет | `LifecycleState`: `Active`, `Replicating { started_tick, genome_len_instructions, duration_ticks, elapsed_ticks, reserved_b_raw, reserved_m_raw }`, `ReadyToDivide { started_tick, ready_tick, expires_tick, genome_len_instructions, duration_ticks, reserved_b_raw, reserved_m_raw }`, `Dead { cause }` ([`lifecycle.rs`](../../crates/vitagene-cell/src/lifecycle.rs)) | Теряются резервы, таймеры репликации/деления, причина смерти; прерывается восстановление репликации | Тегированное перечисление со стабильными кодами и всеми полями; никаких «нулевых резервов» по умолчанию |
| Слоты связей | Нет | `Cell.bond_slots: [Option<BondId>; BOND_SLOTS]` | Теряется связь клетки со слотами и порядок слотов; ломается инвариант с `Bond.slot_a/slot_b` | Сохранять `bond_slots` как `u64`-коды с явным `None`/`Some`; проверять согласованность с `Bond` |
| Ключ/страницы | Ключ `start_id` страницы 4096 | `CellId` (`u64`) | Зависимость корня от размера страницы | Логический ключ = `CellId`; страницы — только транспорт/хранение |

### 3.2. `VmPageV1` против `VmState`

В v1 `VmPageV1` содержит: `start_id`, `ids`, `ip: u32`, `active_gene: u32`,
`exec_state: u32`, `fuel_q16_16: i32`, `timers: u32`, `memory: Vec<Vec<u8>>`,
`epigenome: Vec<Vec<u8>>`.

| Поле/аспект | v1 `VmPageV1` | Авторитетный источник в коде (`VmState`, [`state.rs`](../../crates/vitagene-genevm/src/state.rs)) | Пробел/риск | Предложение v2 |
| --- | --- | --- | --- | --- |
| Регистры | Нет | `registers: [i32; REGISTER_COUNT]` (16 Q16.16) | Потеря рабочего состояния VM | Явный массив 16 × `i32` LE |
| Флаги сравнения | Нет | `flags: CmpFlags` (`eq`, `lt`, `gt`) | Влияет на ветвления следующего тика | Явная структура/битовая маска с зафиксированными полями |
| Ошибки/faulsts | Нет | `faults: u32`, `last_fault: Option<FaultKind>` | Теряется счётчик и последний fault | Включить `faults` и `Option` со стабильными кодами `FaultKind` |
| Останов VM | Нет | `halted: bool` | Меняет исполнение следующего тика | Включить bool |
| Тик VM | Нет | `tick: u64` | Теряется счётчик тиков VM | Включить `u64` |
| Память | `memory: Vec<Vec<u8>>` (произвольный blob до 64 KiB) | `memory: [u8; MEMORY_BYTES]` (64 байта) | Двоичная совместимость/лишние байты/несоответствие фиксированной длине | Фиксированные 64 байта (или явная длина с проверкой равна `MEMORY_BYTES`) |
| Эпигеном | `epigenome: Vec<Vec<u8>>` | `Epigenome.active: Vec<bool>` | Произвольные байты вместо маски; потеря длины/смысла | Вектор `bool` (по одному байту `0/1`) с проверкой длины по геному |
| `active_gene` | `u32` | `u16`, константа `NO_GENE` | Расширение/сентинел без контракта | `u16` с явным стабильным `NO_GENE` в схеме |
| `ip`, `fuel_q16_16` | Есть | `ip: u32`, `fuel: i32` | Имена/семантика совместимы, но нужна привязка к схеме | Явные поля с теми же фиксированными ширинами |
| `exec_state`, `timers` | Есть колонки | В `VmState` нет соответствующих полей | «Фантомные» поля без источника в текущем runtime; запись нулей создаёт ложное состояние | Либо определить реальную подсистему/поля в схеме v2, либо убрать/зарезервировать; не заполнять default |
| Привязка к клетке | Только `ids` страницы | `Simulation.vm_states: BTreeMap<CellId, VmState>` | Нет проверки, что VM соответствует живой клетке и наоборот | Ключ `CellId`; проверка ссылочной целостности при захвате/восстановлении |

### 3.3. `BondPageV1` против `Bond`

В v1 `BondPageV1` содержит: `start_id`, `ids`, `cell_a`, `cell_b`,
`rest_length_q16_16`, `stiffness_q16_16`, `transport_state: u16`,
`pending_signals: u32`, `flags: u16`. Физическая структура `Bond`
([`bond.rs`](../../crates/vitagene-physics/src/bond.rs)) содержит: `bond_id`,
`cell_a`, `cell_b`, `slot_a`, `slot_b`, `rest_length`, `stiffness`, `damping`,
`strain_ticks`.

| Поле/аспект | v1 `BondPageV1` | Авторитетный источник в коде | Пробел/риск | Предложение v2 |
| --- | --- | --- | --- | --- |
| `slot_a`, `slot_b` | Нет | `Bond.slot_a/slot_b: u8` | Теряются слоты; невозможно проверить `Cell.bond_slots` | Включить оба `u8` и проверить симметрию с `bond_slots` клеток |
| `damping` | Нет | `Bond.damping: Fx` | Меняет динамику физики после restore | Включить `i32` raw Q16.16 |
| `strain_ticks` | Нет | `Bond.strain_ticks: u32` | Влияет на разрыв связи по overstrain | Включить `u32` |
| `transport_state`, `pending_signals`, `flags` | Есть колонки | В `Bond` **нет**: комментарий в коде прямо говорит, что transport/signal queues не являются частью физической связи | «Фантомные» поля; их значения не из чего восстановить, а физические поля потеряны | Для физической `Bond` — убрать из v2 или явно отделить в версионируемую подсистему сигнализации; миграция v1→v2 не должна выдумывать значения |
| Концы | `cell_a < cell_b` проверяется | `Bond.cell_a/cell_b`, канонизированная пара | В целом совпадает; нужна ссылочная проверка существования клеток | Сохранить канон `cell_a < cell_b`, проверять существование/живость по правилам мира |
| Аллокатор | Нет | `BondStore` + `SchedulerStateV1.next_bond_id` | Теряется следующий `BondId` | Включить `next_bond_id` в scheduler/state |
| Ключ | `start_id` страницы 4096 | `BondId` | Зависимость корня от размера страницы | Ключ логического корня = `BondId` |

### 3.4. Мир, планировщик, аудит, геномы, линия, организмы

| Секция/область | Что есть в v1 DTO/коде | Пробел/несоответствие | Предложение v2 |
| --- | --- | --- | --- |
| `WorldConfigV1` | `world_id`, `seed`, `tick_rate_hz`, `chunk_size`, `width_chunks`, `height_chunks`, `topology`, `scenario_id`, `isa_version`, `ruleset_version`, `ruleset_hash`, `determinism_profile` | В `Simulation`/`SimConfig` есть свет, nutrient patches, chemistry diffusion/decay/advection, cadences, cell/vm/physics/offspring параметры, которые в v1 DTO отсутствуют; `chunk_size` — раскладочный параметр | Зафиксировать в v2 либо полную семантическую конфигурацию, либо детерминированное восстановление по `ruleset_hash`/пакету правил с проверкой hash; `chunk_size` и runtime-тайлинг не включать в логический корень (если проверено, что он не влияет на правила) |
| `SchedulerStateV1` | `tick`, `sim_time_q32_32`, `phase`, `accumulators` (`subsystem`, `value: i64`), `scheduled_events` (`due_tick`, `sequence`, `subsystem`, `payload`), `next_cell_id`, `next_bond_id`, `next_organism_id`, `next_lineage_id`, `next_event_seq` | Нет `next_genome_id`; нет `SimCounters`; нет аудит-леджера (`initial_matter_raw`, `initial_energy_pool_raw`, `heat_raw`, `external_energy_input_raw`, `matter_decay_sink_raw`); в текущем `Simulation` нет полей `accumulators`/`scheduled_events` (они есть в DTO, но должны появиться/быть согласованы с реализацией) | Явные `next_*` для всех ID-пространств; включить `SimCounters` и аудит-леджер; не держать фиктивные accumulators/events — либо реализовать их как авторитетные, либо не писать в v2 |
| Отображение `vitagene-sim-state-v1` | Хеширует `SimCounters`, `heat_raw` и др. | v1 snapshot DTO не умеет их восстановить | v2 capture обязан вернуть ошибку `SnapshotIncomplete`, если обязательное поле/счётчик недоступно, а не 0 |
| Поля и химия | `FieldTileV1`: `field_id`, `layer`, `chunk_x/chunk_y: i32`, `values_q16_16`; runtime `World` имеет double-buffered `FieldStorage`, `FlowField`, `Chemistry.cumulative_sinks_raw`, а `Simulation` — `organic_fuel`/`organic_detritus` | Нет flow-поля, стоков химии, органических сеток; не зафиксировано, должен ли сохраняться следующий буфер; `chunk_x/y` — `i32` и тайлинг совпадает с runtime-чанком | Явные коллекции/слои для всех каналов, flow-поля, химических стоков и органических сеток; зафиксировать авторитетность current/next по [persistence-spec.md](../persistence-spec.md) §3; логические блоки не зависят от runtime `chunk_size` |
| `PhysicsStateV1` | `solver_version`, `warm_start_impulses` (`bond_id`, `normal_impulse_q16_16`, `tangent_impulse_q16_16`) | Нет тел: `PhysicsBody` (`id`, `pos`, `vel`, `radius`, `mass`, `alive`, `remainders.pos_x/y/vel_x/y`); тёплый старт без тел недостаточен | Включить тела и remainder’ы (или объединить с клетками с явной единственной авторитетной точкой), импульсы по `bond_id`; проверить, что snapshot восстанавливает физику байт-в-байт |
| `EvolutionStateV1` | `median_depth_high_water_q16_16`, `max_depth_high_water`, `detectors` (`detector_id`, `armed`, `last_fired_tick`, `observed_peak_q16_16`, `cooldown_until_tick`) | Нужно доказать фактическую привязку к runtime evolution; аналитика/метрики производны и не должны попадать в корень, если не влияют на будущее | Включать в корень только future-affecting эволюционное состояние и детекторы; аналитические временные ряды — отдельные optional-секции вне корня |
| `GenomeV1` | `schema_version`, `isa_version`, `genome_bytes`; ключ — `isa_version || digest` | Нет соответствия `GenomeId -> bytes/digest` и `next_genome_id`; `GenomeStoreSnapshot` содержит `entries: Vec<GenomeStoreEntry>` с `id`, `digest`, `bytes` и `next_id` ([`store.rs`](../../crates/vitagene-genome/src/store.rs)) | Коллекция `Genome` с ключом `GenomeId`; проверка digest/каноничности bytes и уникальности; включить `next_genome_id` |
| `LineageSegmentV1` / `LineageRecordV1` | `lineage_id`, `parent_lineage_id: Option<u64>`, `birth_tick`, `birth_depth`, `genome_digest`, `mutation_count` | В `MutationRecord` ([`mutation.rs`](../../crates/vitagene-lineage/src/mutation.rs)) есть `event_id`, `genome_id`, `parent_genome_ids`, `edges: Vec<LineageEdge>`, `mutation_kind`, `tick`, `cell_id`, `lineage_id`, `birth_depth`, `fate`, `genome_digest: Option<GenomeDigest>`; v1 DTO теряет рёбра, тип мутации, судьбу, клетку, event_id; одного `parent_lineage_id` недостаточно | Полная запись `LineageEvent` по `event_id` + `next_event_id` (и, если сегменты важны, `sealed`/границы сегментов как метаданные хранения); проверить DAG-инварианты |
| Организмы | `SchedulerStateV1.next_organism_id`; в `hash.rs` — проекция `cell -> organism` + `next_organism_id` | В snapshot DTO нет ни отображения, ни `ComponentTrackerSnapshot` (`next_organism_id`, `components` с `OrganismComponent { id, cells, creation_tick, predecessors }`, `edges` — [`components.rs`](../../crates/vitagene-morphogenesis/src/components.rs)) | Определить, что авторитетно (проекция/компоненты/аллокатор), включить в корень; проверить, что восстановление даёт те же ID компонент и future splits/merges |
| `RngStateV1` | `algorithm_id: u16`, `algorithm_version: u16`, потоки `{stream_id: u64, state: [u64; 4], counter: u64}` | Реальный `Pcg32` имеет `state: u64` и `inc/increment: u64` (`ALGORITHM = "pcg32-xsh-rr-64-32"`, `VERSION = 1` — [`rng.rs`](../../crates/vitagene-core/src/rng.rs)); `[u64; 4] + counter` не соответствует фактическому состоянию; в runtime сейчас два stateful-потока (`stream_simulation`, `rng_mutation`), а в [14](../14-nexus-decisions.md) §14.3 назван реестр доменов `simulation, genevm, actions, mutation, fields, interactions`; per-cell RNG refs в коде не реализованы | Для v2 — точное состояние `Pcg32` (state/increment) и явная политика «какие потоки всегда присутствуют»; ключ `stream_id`, стабильные ID доменов; если появятся per-cell потоки/ссылки — отдельная коллекция или поле с явной версией семантики; тестовый RNG стенда исключён |
| `JournalSegmentV1`, `AnalyticsSegmentV1` | `sealed`, `segment_id`, записи/`payload`; в `WorldSnapshot` — `required=false` | В v1 `state_hash` optional-секции всё равно влияют на корень; replay/аналитика не являются авторитетным будущим состоянием | Хранить как optional-секции целостности/воспроизведения, но исключать из `StateRootHashV2`; `journal_cursor` — метаданные манифеста, а не корень (открытый вопрос о влиянии курсора на будущее — §7) |

## 4. Заморозка v1, версионирование и миграция

### 4.1. Правила заморозки v1

1. **Байты v1 неприкосновенны.** Нельзя менять `STATE_HASH_DOMAIN = b"VGSTATE1"`,
   preimage `compute_state_hash`, `ManifestV1`, кодирование секций, `VGO_MAGIC/
   VGO1`, `ObjectKind 1..=14`, `V1_SCHEMA_VERSION`, формат `.vgs` v1 и любые
   существующие golden-фикстуры/`CheckpointId`.
2. **Нельзя переинтерпретировать старые digest’ы.** v2 не может называть
   `VGSTATE1` своим корнем или вычислять v2-корень «поверх» v1 digest так,
   будто это тот же контракт. Любое изменение канонического кодирования или
   preimage — новая версия схемы/домена (согласуется с MIG-V2-05).
3. **`Simulation::state_hash` тоже заморожен как v1.** Его домен
   `vitagene-sim-state-v1` и порядок байтов не меняются при внутренних
   оптимизациях (плотные арены, batch VM, параллельное исполнение). Новый
   placement-independent корень живёт в отдельном домене и внедряется через
   ADR/новую версию схемы, а не подменой старого `state_hash`.
4. **v1 читается всегда.** v1 reader обязан по-прежнему читать v1-фикстуры и
   v1 `.vgs`; неизвестные обязательные поля/схемы/типы — типизированная
   ошибка, а не молчаливый пропуск.
5. **Добавление v2-кода не должно менять v1 golden-байты** (см. §6
   [save-format-migration-vectors-v2.md](save-format-migration-vectors-v2.md) и
   MIG-V2-00/MIG-V2-09).

### 4.2. Версии, которые версионируются независимо

| Уровень | Что фиксирует | Правило v2 |
| --- | --- | --- |
| Домен/версия StateRootHash | `vitagene-state-root-v2`, `algorithm_version = 2` | Меняется только новым доменом/версией, никогда не переиспользуется |
| Логическая схема записи (`schema_version` коллекции) | Поля/коды перечислений конкретной логической записи | Смена состава/семантики полей — новая версия схемы + миграция; неизвестная обязательная версия — отказ |
| `snapshot_schema_version` | Общая версия схемы снимка (v1 = 1) | v2 = 2; v1 reader на v2-снимке даёт явную ошибку (`UnsupportedSnapshotSchemaVersion(2)`/`UnsupportedSchemaVersion`) |
| Манифест (`ManifestV1`, `CheckpointId`) | Формат манифеста и контейнерные ссылки | `ManifestV1` остаётся v1; для v2 нужен `ManifestV2`/явное поле нового корня по ADR, без изменения `ManifestV1` |
| Конверт `.vgo` | `VGO1`, `envelope_version`, `content_digest` | Не меняется; v2-объекты используют новые `schema_version`/kind только по явным правилам реестра |
| Контейнер `.vgs` и каталог | major/minor/flags; `PRAGMA user_version` | v1 `.vgs` остаётся прежним; major 2/каталог schema 2 — отдельная явная процедура (MIG-V2-10) |
| `isa_version` | Версия ISA GeneVM | Независима от формата сохранения; несовместимая ISA — ошибка/явное согласие на миграцию |
| `ruleset_version/hash`, `engine_build_id`, `determinism_profile` | Поведенческая семантика | Различать структурную (загрузить) и поведенческую (продолжить точно) совместимость |

### 4.3. Политика миграции и связь с `.vgo`/`.vgs`/`ManifestV1` и VIT-59

- Миграция выполняется над **DTO**, а не над сырой памятью ECS/арен; она
  создаёт новый checkpoint/новые объекты, не мутирует оригиналы CAS, каталог,
  head-ы веток и pin’ы (см. [persistence-spec.md](../persistence-spec.md) §10–11
  и MIG-V2-09/10).
- **v1 → v2 расширение типов без потерь.** `age_ticks: u32 -> u64` расширяется
  точно; отсутствующие в v1 поля нельзя заполнять нулями/дефолтами. Если поле
  можно однозначно вывести из других сохранённых полей — это должно быть
  документировано и проверено инвариантом; иначе захват/миграция завершается
  ошибкой (`SnapshotIncomplete` с именем записи/поля — предлагаемое имя).
- **Фантомные поля.** `VmPageV1.exec_state/timers`, `BondPageV1.transport_state/
  pending_signals/flags`, `CellPageV1.orientation/phenotype` не имеют источника
  в текущем авторитетном runtime. При миграции нельзя переносить их значения
  как авторитетные или синтезировать из нулей; решение (удалить/зарезервировать/
  определить подсистему) принимает ADR схемы v2.
- **Проверка после миграции.** Канонический round-trip v2→v2 байт-в-байт,
  проверка `StateRootHashV2`, сохранение стабильных ID/аллокаторов/ссылок,
  инвариантов массы/энергии/линий и pins; повторная миграция идемпотентна;
  сравнение v1 `state_hash` и v2 root не делается «в лоб» — они в разных
  доменах и разных моделях состояния.
- **Связь с `ManifestV1`.** В v1 манифест содержит `state_hash` как корень
  дескрипторов. Для v2 ADR должен явно решить: где хранится `StateRootHashV2`
  (новое поле нового манифеста/сайдкар-индекс/обязательный атрибут), как
  валидируется при restore и как v2 reader читает v1-манифесты, не подменяя их
  корень. Ни в коем случае нельзя записывать v2-корень в поле `state_hash` v1
  манифеста без версии формата.
- **Связь с VIT-59.** MIG-V2-05 требует нового домена/схемы при смене
  preimage (в документе как пример упомянут `VGSTATE2`; окончательное имя
  выбирает ADR — в этом документе предложен `vitagene-state-root-v2`).
  MIG-V2-09 задаёт приёмочные требования по `u64` возрасту, полноте и отказу
  `SnapshotIncomplete`; §5–6 этого документа развивают их в конкретный
  чек-лист и план векторов. MIG-V2-10 покрывает `.vgs`/каталог и запрет
  downgrade; v2 reader обязан импортировать v1 `.vgs` без переписывания
  `state_hash`/`CheckpointId`.
- **Структурная vs поведенческая совместимость.** Успешная миграция v1→v2 не
  гарантирует биологически/эволюционно идентичное продолжение, если изменилась
  семантика отсутствовавших полей; для проверки нужны replay/determinism-тесты
  и явная фиксация `ruleset_hash`/`engine_build_id`/`isa_version`/policy.

## 5. План golden-векторов StateRootHash v2

Ниже — проект набора векторов для будущего ADR/реализации VIT-34. Файлы и
тесты **не созданы** этим документом; имена — предложения.

### 5.1. Категории и идентификаторы

| ID | Категория | Вход | Что доказывает |
| --- | --- | --- | --- |
| `SRH2-00` | Заморозка v1 и domain separation | Существующие v1 golden-фикстуры (`fixture_checkpoint.vgs`, `manifest_v1.bin`, `cell_page_v1.bin` и др.) + тот же логический снимок в v2 | v1 байты/`CheckpointId`/`state_hash` не изменились; v2-корень не совпадает и не смешивается с `VGSTATE1`/`vitagene-sim-state-v1`; домены разделены |
| `SRH2-01` | Канонические примитивы | Пустые/минимальные коллекции, `Option::None/Some`, `0`, `u32::MAX`, `i32::MIN`, `u64::MAX`, `i64::MIN/MAX`, пустой/непустой `Vec`, пустая строка/UTF-8 | Фиксированная ширина LE, явные длины/теги, отсутствие padding, однозначная канонизация |
| `SRH2-02` | Логическая эквивалентность раскладок | Одно логическое состояние, представленное с разными страницами `Cell/Vm/Bond` (4096 и иной размер), разными runtime `chunk_size`/тайлингом поля, разным порядком вставки, разным набором optional-секций | `StateRootHashV2` совпадает; v1 `state_hash` при этом может отличаться; изменение одного логического значения меняет корень |
| `SRH2-03` | Placement/execution independence | `workers ∈ {1, 2, 4, 8}`, chunk/lane размеры `{1, 7, 64, 256}`, провокация порядка завершения задач, включённые/выключенные trace/UI/кэши | Корень и per-collection digest’ы совпадают с reference `workers=1`; runtime-метаданные не утекают в байты |
| `SRH2-04` | Поля и координаты | Значения на границах мира, все 7 каналов `FieldChannel`, flow-поле, химические стоки, органические сетки; отрицательные `block_y/block_x` и будущие `WorldPosition` (floor-div, signed i64) | Канонические logical-блоки, корректная сортировка signed-ключей, независимость от runtime-чанков; изменение одного значения поля меняет корень |
| `SRH2-05` | Клетки и жизненный цикл | `Active`, `Replicating` (все поля), `ReadyToDivide` (все поля), `Dead` (все причины), `age_ticks ∈ {0, u32::MAX, u32::MAX+1, u64::MAX}`, все пулы, `bond_slots`, `birth_*`, damage/light/alive | `u64` без усечения; резервы/таймеры/слоты восстанавливаются; одна изменённая бита меняет корень; отсутствие поля — ошибка |
| `SRH2-06` | VM | Регистры, память (ровно 64 байта), `ip`, `active_gene`/`NO_GENE`, fuel, `CmpFlags`, `faults`, `last_fault`, `halted`, `tick`, эпигеном | Все поля `VmState` покрыты; произвольные/неверные длины и фантомные `exec_state/timers` отвергаются по правилам схемы v2 |
| `SRH2-07` | Связи, физика, организмы | `Bond` со всеми полями (`slot_a/b`, `damping`, `strain_ticks`), `PhysicsBody` с remainder’ами, `warm_start_impulses`, `ComponentTrackerSnapshot`/проекция и `next_organism_id` | Физическое состояние восстанавливается точно; phantom-поля не попадают в авторитетный корень; согласованность `bond_slots`/связей проверяется |
| `SRH2-08` | RNG | Потоки `stream_id` в разном порядке вставки, `state`/`increment`, algorithm id/version, два и более потоков, нулевое потребление, изменение одного stream_id/бита состояния | Сортировка по потокам, точное представление `Pcg32`, отсутствие зависимости от тестового RNG; добавление/удаление/изменение потока меняет корень |
| `SRH2-09` | Геномы, линия, аллокаторы | `GenomeId -> (digest, bytes)` + `next_genome_id`; полные `MutationRecord`/рёбра/`fate`/`mutation_kind` + `next_event_id`; все `next_*` из `SchedulerStateV1`; `SimCounters` и аудит-леджер | Ни один авторитетный ID/счётчик/запись линии не потерян; порядок вставки не влияет; изменение аллокатора меняет корень |
| `SRH2-10` | Негативные случаи и полнота | Пропущенное обязательное поле/коллекция; неизвестный обязательный `kind`/`schema_version`; дубликат ключа; неотсортированный/неканонический вход; v1 reader на v2-снимке; v2 reader на v1-снимке; v2-схема с отсутствующим `u64` возрастом; sidecar/journal/analytics как единственный носитель поля | Явные типизированные ошибки (`SnapshotIncomplete`, `UnsupportedSchemaVersion`, `DuplicateEntry` и т.п.), без паники и без подстановки нулей; optional-секции не меняют корень |
| `SRH2-11` | Чувствительность к каждому полю | Программно перебираемые фикстуры: изменение каждого авторитетного поля по одному на `+1`/смену флага/добавление записи | Для каждого поля из чек-листа §6 доказывается, что оно реально входит в корень; список полей синхронизирован со схемой (без «забытых» полей) |
| `SRH2-12` | Round-trip и restore/fork | v2 snapshot → encode → `.vgo`/CAS → manifest → decode/restore → recompute root; v1 → migrate → v2 → продолжить тик и сравнить с эталоном | Загрузка даёт идентичное состояние/корень; аллокаторы/ссылки сохранены; повторная миграция идемпотентна; fork не мутирует оригиналы |

### 5.2. Как генерировать и проверять

1. **Эталонные данные.** Для каждого вектора хранится канонизированное
   человекопонятное описание логического состояния (например, JSON-подобная
   фикстура, как в MIG-V2-09, или Rust-конструктор теста) и ожидаемые:
   - точные канонические байты записи/ключа;
   - `leaf_digest`/`collection_digest` (для отладки);
   - итоговый `StateRootHashV2` в lowercase hex.
2. **Генерация.** Будущий тестовый/вспомогательный Rust-код в
   `vitagene-protocol` (или отдельный протокольный модуль) строит логическое
   состояние из фикстуры, кодирует его каноническим encoder’ом и печатает
   digest’ы; эталонные hex-строки фиксируются в тестах/fixtures после ревью
   ADR. Генератор не должен использовать случайный порядок обхода; повторный
   запуск на том же входе обязан дать те же байты.
3. **Независимая проверка.** В тестах проверяется:
   - детерминированное перекодирование и round-trip v2→v2 байт-в-байт;
   - перестановка порядка вставки записей/потоков/секций не меняет корень;
   - изменение одного авторитетного поля меняет корень (mutation matrix);
   - негативные входы дают типизированные ошибки, а не панику/OOB;
   - v1 golden-фикстуры остаются неизменными и их v1 `state_hash`
     пересчитывается без изменений;
   - свойство `StateRootHashV2 != state_hash_v1` для одинакового набора
     секций/логического состояния (domain separation);
   - для будущей реализации — сверка с независимым «медленным» reference
     encoder’ом в тестах или отдельной проверкой спецификации.
4. **Команды.** После реализации ожидается запуск штатных тестов workspace
   (`cargo test --workspace`) и профильных тестов protocol/persistence; точные
   имена тестов и фикстур появятся вместе с реализацией VIT-34/VIT-53. В этом
   документе команды и фикстуры не создаются.
5. **Правило изменения golden.** Обновление ожидаемых digest’ов v2 — только
   через явное изменение версии домена/схемы и ADR; нельзя «перегенерировать
   golden» ради прохождения теста при сохранении той же версии.
6. **Негативные проверки обязательны для всех уровней:** сырой `.vgo` (битый
   digest/длина), манифест (неизвестный обязательный kind/schema), снимок v2
   (пропущенное поле → `SnapshotIncomplete`, не 0), корень (дубликат ключа/
   неканонический порядок/несовпадение пересчитанного корня с сохранённым).

## 6. Чек-лист полноты схемы снапшота v2 (для VIT-34/VIT-53)

Этот раздел — рабочий чек-лист: каждое поле из авторитетного runtime-состояния
должно иметь явное место в v2-схеме (или быть документированно производным с
проверяемым инвариантом). Захват при недоступном/неинициализированном
обязательном поле обязан возвращать ошибку (`SnapshotIncomplete` с путём
записи/поля), а не значение по умолчанию.

### 6.1. Мир и конфигурация (world-level)

| Область | Обязательные данные v2 | Источник/примечание |
| --- | --- | --- |
| Идентичность и версии | `world_id`, `seed`, `tick_rate_hz`/cadence-параметры, `ruleset_version`, `ruleset_hash`, `isa_version`, `determinism_profile`, `scenario_id` | `WorldConfigV1`/`SimConfig`; версии входят в семантический корень или проверяются при восстановлении |
| Геометрия | `width_cells`, `height_cells`, `cell_size`, `topology`/boundary, параметры пространственной сетки | `WorldConfig`/`SimConfig`; `chunk_size` — раскладочный параметр, не должен влиять на корень |
| Конфигурация правил | Все параметры, влияющие на будущие тики: свет/циклы, nutrient patches, chemistry diffusion/decay/advection, cadences, cell/vm/physics/offspring-параметры, лимиты | Либо явно в v2, либо восстанавливаются из `ruleset_hash` с проверкой точного совпадения; иначе поведение после restore не гарантировано |
| Аудит/счётчики | `SimCounters` целиком; `initial_matter_raw`, `initial_energy_pool_raw`, `heat_raw`, `external_energy_input_raw`, `matter_decay_sink_raw` | Присутствуют в `vitagene-sim-state-v1` ([`hash.rs`](../../crates/vitagene-scheduler/src/hash.rs), [`audit.rs`](../../crates/vitagene-scheduler/src/audit.rs)); в v1 DTO отсутствуют — обязательны в v2 |

### 6.2. Планировщик, аллокаторы, очереди и таймеры

| Область | Обязательные данные v2 | Источник/примечание |
| --- | --- | --- |
| Время/фаза | `tick`, `sim_time_q32_32`, `phase` | `SchedulerStateV1` |
| Планировщик | `accumulators` (`subsystem`, `value: i64`), `scheduled_events` (`due_tick`, `sequence`, `subsystem`, `payload`) | `SchedulerStateV1`; если в runtime ещё не реализованы — не создавать фиктивные значения, а синхронизировать схему с реализацией |
| Аллокаторы | `next_cell_id`, `next_bond_id`, `next_organism_id`, `next_lineage_id`, `next_event_seq`, `next_genome_id` | `SchedulerStateV1` + `GenomeStoreSnapshot.next_id`; проверить отсутствие потерь после restore |
| Очереди действий | `pending_metabolic`: для каждой клетки FIFO-список полных `ActionEnvelope` (включая `tick`, `phase`, источник, `action_ordinal`, `intent`, `reservation_ref`); `divide_requests` | [`sim.rs`](../../crates/vitagene-scheduler/src/sim.rs), [`actions.rs`](../../crates/vitagene-scheduler/src/actions.rs); сохранять канонический порядок, не runtime-очередь |
| Резервы/таймеры | Все поля `LifecycleState::Replicating`/`ReadyToDivide` (даты/длительности/`elapsed`/`expires`/резервы `b`/`m`), причина `Dead`, прочие таймеры, если появятся как авторитетные | [`lifecycle.rs`](../../crates/vitagene-cell/src/lifecycle.rs); таймеры не выводятся из `tick` без явного правила |

### 6.3. Клетки и VM

| Область | Обязательные данные v2 | Источник/примечание |
| --- | --- | --- |
| Идентичность клетки | `CellId`, `GenomeId`, `birth_tick`, `birth_depth` | `Cell`; `GenomeId` обязателен, digest — производная |
| Геометрия/движение | `position` (`Vec2`), `velocity` (`Vec2`), `radius` (`Fx`), `orientation` только если появится авторитетное поле | Согласовать единственную авторитетную точку с `PhysicsBody` (см. §6.5) |
| Энергия/материя | `energy_raw`, `n_raw`, `f_raw`, `b_raw`, `m_raw`, `d_raw`, `x_raw` | Шесть пулов + энергия; никакого свёрнутого `resources_q16_16` |
| Состояние/возраст | `age_ticks: u64`, `membrane_integrity_raw`, `damage_raw`, `light_accumulator_raw`, `alive` | Без усечения `u32`; граничные значения в golden |
| Жизненный цикл | Вариант + все payload-поля `Replicating`/`ReadyToDivide`/`Dead`, включая резервы и таймеры | Стабильные коды вариантов и `DeathCause` |
| Связи клетки | `bond_slots: [Option<BondId>; BOND_SLOTS]` | Согласованность с коллекцией `Bond` |
| VM | `registers[16]`, `memory[64]`, `ip`, `active_gene` (`u16`/`NO_GENE`), `fuel`, `flags` (`eq/lt/gt`), `faults`, `last_fault`, `halted`, `epigenome` (bool-маска), `tick` | Полный `VmState`; фантомные `exec_state/timers` — только по явному решению схемы |
| Ссылочная целостность | VM/body существуют для допустимых клеток; геномы/линии/связи разрешаются; отсутствие обязательной записи — ошибка | Проверять на capture и restore |

### 6.4. Связи, физика, геномы и линия

| Область | Обязательные данные v2 | Источник/примечание |
| --- | --- | --- |
| `Bond` | `bond_id`, `cell_a`, `cell_b` (`cell_a < cell_b`), `slot_a`, `slot_b`, `rest_length`, `stiffness`, `damping`, `strain_ticks` | Полный `Bond`; `transport_state`/`pending_signals`/`flags` — не часть физической связи без отдельной подсистемы |
| Физика | `solver_version`; `PhysicsBody` (`id`, `pos`, `vel`, `radius`, `mass`, `alive`, `remainders`); `warm_start_impulses` по `bond_id` | Никаких потерянных remainder’ов/импульсов; проверить отсутствие конфликта с клетками |
| Геномы | `next_genome_id`; записи по `GenomeId`: `digest`, канонические `bytes`; `isa_version`; проверка digest/каноничности/уникальности | `GenomeStoreSnapshot`; ключ корня — `GenomeId` |
| Линия | `next_event_id`; полные `MutationRecord` (`event_id`, `genome_id`, `parent_genome_ids`, `edges`, `mutation_kind`, `tick`, `cell_id`, `lineage_id`, `birth_depth`, `fate`, `genome_digest`) | `LineageGraph`/`MutationRecord`; если сегменты важны — явные границы/sealed как метаданные, не теряющие записи |
| Организмы | `next_organism_id`; авторитетная проекция/компоненты (`OrganismComponent { id, cells, creation_tick, predecessors }`, `edges`) | `ComponentTrackerSnapshot`; проверить, что future split/merge даёт те же ID |

### 6.5. Поля, химия, RNG, эволюция и исключения

| Область | Обязательные данные v2 | Источник/примечание |
| --- | --- | --- |
| Скалярные поля | Все каналы `FieldChannel::ALL`, текущий буфер; следующий буфер — если он влияет на будущие тики; явная семантика слоёв | `World`/`FieldStorage` ([`world.rs`](../../crates/vitagene-world/src/world.rs), [`field.rs`](../../crates/vitagene-world/src/field.rs)); логические блоки не зависят от `chunk_size` |
| Flow/химия/органика | `FlowField`; `Chemistry.cumulative_sinks_raw`; `organic_fuel`, `organic_detritus` | `Simulation`/`Chemistry` ([`system.rs`](../../crates/vitagene-chemistry/src/system.rs)); всё это есть в `vitagene-sim-state-v1`, но отсутствует в v1 DTO |
| RNG | Алгоритм/версия + потоки с точным состоянием `Pcg32` (`state`, `increment`), явная политика регистрации/сортировки; при появлении per-cell RNG — явные ссылки/состояния | `rng.rs`; состояние тестового RNG Virtual Cluster исключено |
| Эволюция/аналитика | Future-affecting эволюционное состояние и детекторы; метрики/аналитика — производные и вне корня, если не влияют на будущее | `EvolutionStateV1`; optional-секции хранить отдельно |
| Sidecar/провенанс | Не входит в checkpoint/схему/корень; хранится отдельно по ADR-0012 | `ProvenanceRecordV1`/`ActorId`/`ProposalId` — метаданные, не авторитетное состояние мира |
| Чего не должно быть в v2 | `usize`, указатели, `f32/f64`, worker/slot/chunk/thread-ids, `PlacementEpoch`/`world_epoch`, timestamps/камера/UI/trace, пути/секреты, runtime capacity/выравнивание | Статическая проверка схемы + тесты DTO/сериализации |

### 6.6. Правила валидации и захвата

- **Capture-all-or-error.** Захват обходит фиксированный список обязательных
  коллекций/полей; любое отсутствующее/неинициализированное поле — ошибка
  `SnapshotIncomplete{collection, field}`; значения по умолчанию запрещены.
- **Canonical decode.** На чтении проверяются длины/лимиты, отсутствие trailing
  bytes, сортировка/уникальность ключей, стабильные коды перечислений,
  запрещённые `NaN`/float-поля в авторитетном состоянии, согласованность
  дублирующихся представлений (например, `bond_slots` и `Bond`, позиция клетки
  и тела).
- **Инварианты мира.** После восстановления проверяются сохранение массы/
  энергии/тепла, ссылочная целостность ID, допустимость координат/возраста,
  совпадение пересчитанного `StateRootHashV2` с сохранённым; при ошибке живой
  мир не мутирует ([persistence-spec.md](../persistence-spec.md) §10).
- **Версии.** Неизвестный обязательный `kind`/`schema_version`/`snapshot_schema`
  → ошибка; unknown optional — пропуск только при явном флаге/правиле; v1 и v2
  читаются раздельными ветками, без «попробовать оба формата».
- **Инвариант «одного источника».** Если поле хранится и в клетке, и в теле
  физики, и в связи, схема v2 должна назвать единственную авторитетную копию
  (или правило вывода) и проверять эквивалентность при capture/restore; корень
  не должен зависеть от случайного выбора копии.

## 7. Решения, предложения, открытые вопросы и ограничения

### 7.1. Что уже решено (не предмет изменений этим документом)

- v1 `state_hash`/`ManifestV1`/`.vgo`/`.vgs` v1 и golden-фикстуры не меняются;
  `VGSTATE1` и `vitagene-sim-state-v1` заморожены ([ADR-0010](../adr/0010-distribution-ready-invariants.md)
  §9, [14](../14-nexus-decisions.md) §14.3/§14.7, MIG-V2-05).
- Будущий `StateRootHash` v2 требует нового ADR и схемы (OQ-10) и обязан быть
  placement-independent: без worker/chunk layout/`PlacementEpoch`/halo/кэшей/
  камеры/timestamps.
- `world_epoch`/`ExecutionEpoch` и `PlacementEpoch` эфемерны и не входят в
  checkpoint/`state_hash`/RNG; durability/catalog-метаданные исключены.
- Провенанс внешних интервенций — sidecar, не входит в checkpoint/
  `ManifestV1`/`state_hash`/`ObjectKind` (ADR-0012, sim-protocol-v2-extensions §7).
- Пробелы v1 (`age u32`, отсутствие резервов/репликации/таймеров/линий/RNG в
  `CellPageV1`, транспортные/сигнальные поля `BondPageV1` без физического
  `Bond`, неполнота `VmPageV1` и др.) зафиксированы в ADR-0010 Follow-up и
  [14](../14-nexus-decisions.md) §14.6–14.7 и должны быть закрыты в schema v2;
  отказ от неполного захвата согласован с MIG-V2-09.
- Требование v1→v2 миграции без потерь и запрета downgrade зафиксировано в
  [persistence-spec.md](../persistence-spec.md) §11 и MIG-V2-09/10.

### 7.2. Что предложено этим документом (требует ADR/реализации)

- Конкретная формула `StateRootHashV2` с доменами
  `vitagene-state-root-v2`/`.../leaf`/`.../collection`,
  `algorithm_version = 2`, дескрипторами коллекций и плоским отсортированным
  корнем; правило версии при смене формулы.
- Набор логических коллекций и канонических ключей (включая `CellId`,
  `BondId`, `GenomeId`, `event_id`, `stream_id`, signed `block_y/block_x` i64,
  FIFO-индекс очередей) и отказ от страниц/тайлов как единицы корня.
- Логический блок поля `64×64` как константа спецификации корня (не
  `chunk_size`), семантика слоёв поля и signed-сортировка координат.
- Политика включения/исключения: optional journal/analytics не входят в корень;
  semantic config входит, transport/metadata — нет; `chunk_size` не должен
  влиять на корень.
- Предлагаемое имя ошибки `SnapshotIncomplete` и требование захвата без
  дефолтных нулей.
- Набор golden-векторов `SRH2-00…SRH2-12` и подход к их генерации/проверке.
- Чек-лист полноты схемы v2 (§6) как рабочий вход для VIT-34/VIT-53.

### 7.3. Открытые вопросы для ADR VIT-34/VIT-53

1. **Финальные имена/номера.** Утвердить доменные строки, `algorithm_version`,
   числовые `collection_kind`, имена типов (`ManifestV2`? поле в манифесте?
   сайдкар-индекс?) и то, как v2-корень хранится и валидируется без изменения
   `ManifestV1`.
2. **Плоский корень vs Merkle/инкрементальный.** Достаточен ли один
   отсортированный BLAKE3-корень для 10k/100k/1M клеток и полей, или нужен
   Merkle-корень/чанковые подитоги для параллельного/инкрементального
   пересчёта; при выборе — отдельная версия домена и бенчмарки
   ([benchmark-plan-10k-100k-1m.md](benchmark-plan-10k-100k-1m.md)).
3. **Логический блок поля.** Оптимален ли `64×64` для производительности и
   разумного числа листьев; как обрабатывать будущие расширенные/отрицательные
   координаты и `chunk_extent` из конфига (без хардкода `256*65536`).
4. **Единственный источник для дублирующихся полей.** Кто авторитетен для
   `position`/`velocity`/`radius` — `Cell` или `PhysicsBody`; как схема v2
   гарантирует отсутствие расхождений и не хеширует производные копии дважды.
5. **Конфигурация vs `ruleset_hash`.** Хранить полную семантическую
   конфигурацию в v2 или восстанавливать её по `ruleset_hash`/движку с
   проверкой; что делать при недоступном ruleset (структурная vs поведенческая
   совместимость); как классифицировать `chunk_size` и другие
   тюнинговые/раскладочные параметры.
6. **RNG-реестр и будущие per-cell потоки.** Какие `stream_id`/домены
   существуют всегда, как кодировать `Pcg32` в v2 (`state`/`increment`),
   включать ли неиспользованные потоки, как совместить с `RngStateV1` и
   будущими `from_parts`-потоками/ссылками клеток; как исключить тестовый RNG
   Virtual Cluster.
7. **Организмы.** Хранить полный `ComponentTrackerSnapshot` (компоненты,
   `predecessors`, рёбра, `next_organism_id`) или достаточно проекции
   `cell -> organism` + аллокатора; какие metadata компонент влияют на будущие
   ID при split/merge.
8. **Эволюция/аналитика/журнал.** Что именно из `EvolutionStateV1` и метрик
   влияет на будущие тики и должно войти в корень; подтвердить исключение
   replay-журнала/аналитики; влияние `journal_cursor` на будущее и его место в
   манифесте v2.
9. **Миграция v1→v2.** Как обрабатывать фантомные поля (`orientation`,
   `phenotype`, `exec_state`, `timers`, `transport_state`, `pending_signals`,
   `flags`) и отсутствующие в v1 поля без потери поведения; нужна ли
   поведенческо-совместимая миграция или только структурная; точная форма
   ошибки `SnapshotIncomplete` и путь к полю.
10. **Производительность и диагностика.** Как считать корень в capture-паузе
    (лимиты `capture_pause_ms`), нужны ли per-collection digest’ы/`FirstDivergence`
    в manifest/verify, и как избежать O(N²)/лишних аллокаций при больших
    мирах.

### 7.4. Ограничения документа

- Утверждения о v1 основаны на чтении кода и документации рабочего дерева на
  2026-12-19; другие агенты могли параллельно менять код, поэтому при
  реализации VIT-34/VIT-53 нужно сверить актуальные `dto.rs`, `snapshot.rs`,
  `manifest.rs`, `hash.rs`, `registry.rs`, `vgo.rs`, `vgs.rs` и тесты.
- Документ не является ADR, не выбирает окончательную формулу/имена/номера
  коллекций и не доказывает производительность; он не запускает симуляцию, не
  проверяет биологическую/эволюционную эквивалентность после миграции и не
  создаёт v2-фикстуры.
- Часть желаемых полей (scheduled events/accumulators, per-cell RNG refs,
  реальные timers/exec_state VM, transport/signals, organism metadata)
  отсутствует в текущем runtime или не подключена к нему; для них документ
  честно фиксирует «нет источника/требует решения», а не выдаёт их за
  существующие.
- Реализация собственно `Simulation` capture/restore на v2, миграционный
  слой, новый ADR по OQ-10 и обновление golden-набора — отдельные задачи
  (VIT-34/VIT-53/VIT-59 и соответствующий ADR).

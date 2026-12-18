# Векторы миграции и совместимости формата сохранений v2

- **Карточка:** VIT-59 (векторы миграции/совместимости сохранений v2)
- **Дата:** 2026-12-19
- **Статус:** исследовательский документ (не ADR и не нормативный контракт; не заменяет
  [persistence-spec.md](../persistence-spec.md), [save-format-v1.md](../protocol/save-format-v1.md)
  и принятые ADR). Раздел 2 фиксирует факты о текущем v1 по коду и документации;
  всё, что помечено как **«Предложение v2»**, — проект требований к будущим
  версиям форматов и тестам, а не описание уже существующего поведения.
- **Связанные карточки:** VIT-23 (persistence P2–P4, импорт `.vgs`, миграции DTO),
  VIT-34 (`StateRootHash` v2 + полнота схемы снапшота), VIT-54 (расширение
  protocol DTO аналитики/линий), VIT-18 (внешние интервенции), VIT-42
  (agent provenance / external interventions protocol v2).
- **Связанные канонические документы:**
  [persistence-spec.md](../persistence-spec.md),
  [protocol/save-format-v1.md](../protocol/save-format-v1.md),
  [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [ADR-0005](../adr/0005-persistence-cas-and-vgs.md),
  [ADR-0007](../adr/0007-isa-v1-kept-and-semantics.md),
  [ADR-0010](../adr/0010-distribution-ready-invariants.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [07-evolution-analytics.md](../07-evolution-analytics.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [16-game-modes-and-scenarios.md](../16-game-modes-and-scenarios.md),
  [isa-v1.md](../isa-v1.md),
  [10-glossary.md](../10-glossary.md).
- **Связанные исследования:**
  [threat-model.md](threat-model.md),
  [parallel-determinism-design.md](parallel-determinism-design.md),
  [agent-budget-quota-policy.md](agent-budget-quota-policy.md).
- **Проверяемый срез кода:**
  [`vitagene-protocol/src/registry.rs`](../../crates/vitagene-protocol/src/registry.rs),
  [`manifest.rs`](../../crates/vitagene-protocol/src/manifest.rs),
  [`snapshot.rs`](../../crates/vitagene-protocol/src/snapshot.rs),
  [`vgo.rs`](../../crates/vitagene-protocol/src/vgo.rs),
  [`vgs.rs`](../../crates/vitagene-protocol/src/vgs.rs),
  [`error.rs`](../../crates/vitagene-protocol/src/error.rs),
  [`dto.rs`](../../crates/vitagene-protocol/src/dto.rs),
  [`sim_v2.rs`](../../crates/vitagene-protocol/src/sim_v2.rs),
  [`vitagene-persistence/src/cas.rs`](../../crates/vitagene-persistence/src/cas.rs),
  [`repository.rs`](../../crates/vitagene-persistence/src/repository.rs),
  [`catalog.rs`](../../crates/vitagene-persistence/src/catalog.rs),
  [`vgs.rs`](../../crates/vitagene-persistence/src/vgs.rs),
  [`error.rs`](../../crates/vitagene-persistence/src/error.rs).

## 1. Цель, границы и что здесь нормативно

Документ задаёт набор явных векторов для будущих миграций сохранений v1 → v2 и
правил совместимости читатель/писатель. Каждый вектор описывает: цель, источник
(v1/v2), входную фикстуру в JSON-подобном описании, ожидаемое поведение с точным
кодом ошибки там, где поведение уже зафиксировано в коде, канонический результат и
инварианты, а также что должен проверять тест.

Границы:

- Здесь **нет кода и нет новых бинарных фикстур**; это текст и описания фикстур.
  Существующие golden-фикстуры репозитория перечислены в §8 и считаются
  неизменяемыми эталонами v1.
- Документ не меняет [persistence-spec.md](../persistence-spec.md),
  [save-format-v1.md](../protocol/save-format-v1.md), ADR, крейты и задачи проекта.
- Термины «v2 reader», «v2 writer», «v2 checkpoint» — условные названия будущего
  поведения. Конкретные имена Rust-типов, номера новых `ObjectKind`/`CheckpointReason`
  и состав новых полей должны быть закреплены отдельным ADR/обновлением
  спецификации до реализации. Векторы фиксируют *проверяемые требования*, а не
  готовую схему.
- Структурная совместимость (можно загрузить и прочитать) и поведенческая
  совместимость (можно продолжить эволюцию бит-в-бит) различаются — см.
  [persistence-spec.md](../persistence-spec.md) §11 и [ADR-0010](../adr/0010-distribution-ready-invariants.md).
  Миграция DTO никогда не должна обещать точное продолжение эволюции без
  совместимых `engine_build_id`, `ruleset_hash`, `isa_version` и
  `determinism_profile`.

## 2. Зафиксированные факты о v1

### 2.1. Независимые оси версий

В v1 версионируются независимо друг от друга следующие уровни (см.
[persistence-spec.md](../persistence-spec.md) §11, [save-format-v1.md](../protocol/save-format-v1.md) §7):

| Уровень | Поле/константа v1 | Текущее значение и правило |
| --- | --- | --- |
| Контейнер `.vgs` | `VgsHeader.major/minor`, `flags`; `VGIX` `version` | `major=1`, `minor=0`, `flags=0`, `VGS_MAGIC="VITASAVE"`, `VGIX_VERSION_V1=1`, footer `"VGSEND01"`; `VgsHeader::decode` rejects `major != 1`, `flags != 0`, ненулевой reserved, но `minor` читает и **не отклоняет** (наблюдение v1, см. §2.4) |
| Конверт объекта `.vgo` | `envelope_version`, `codec`, `flags` | `VGO_MAGIC="VGO1"`, `envelope_version=1`, `codec=1` (Zstd), `flags=0`, header ровно 64 байта |
| Тип объекта | `ObjectKind` (u16) | Постоянные ID `1..=14`; неизвестный kind в `.vgo` — `UnknownObjectKind`; в манифесте unknown required — `UnknownRequiredSectionKind`, unknown optional может быть пропущен загрузчиком |
| Схема секции/объекта | `schema_version: u16` в DTO и дескрипторе манифеста | Все известные v1 kind'ы — `V1_SCHEMA_VERSION=1`; `0` запрещён, иное значение — `UnsupportedSchemaVersion` |
| Манифест | `ManifestV1.schema_version`, `snapshot_schema_version` | Обе версии должны быть `1`; `snapshot_schema_version != 1` → `UnsupportedSnapshotSchemaVersion` |
| ISA GeneVM | `WorldConfigV1.isa_version`, `ManifestV1.isa_version`, `GenomeV1.isa_version`, `GenomeV1` logical key | v1 `ISA_VERSION=1`; genome digest/key включает `isa_version`: `isa_version u32 \|\| BLAKE3("VGEG1" \|\| isa_version \|\| bytes)`; крейт генома отклоняет чужую ISA как `GenomeError::UnsupportedIsaVersion(u16)` |
| Правила симуляции | `WorldConfigV1.ruleset_version/ruleset_hash`, `ManifestV1.ruleset_hash` | Входят в манифест/конфиг, но не заменяют версию схемы снапшота |
| Сборка/профиль | `engine_build_id`, `determinism_profile` | Строки манифеста/конфига; не входят в `state_hash`, но влияют на поведенческую совместимость |
| Каталог SQLite | `PRAGMA user_version` | `CATALOG_SCHEMA_VERSION=1`; при открытии каталога с другим значением — `PersistenceError::UnsupportedCatalogVersion(version)` |
| Sidecar провенанса | `SIM_V2_PROVENANCE_SCHEMA_VERSION`, `ProvenanceRecordV1.schema_version` | `1`; при ином значении — `ProtocolError::UnsupportedMessageSchemaVersion { message: "sim_v2.provenance", version }`; sidecar не входит в `ManifestV1`, `state_hash`, `ObjectKind 1..=14` и `.vgs` ([ADR-0012](../adr/0012-external-interventions-and-provenance.md)) |

Постоянные `ObjectKind` v1: `1 Manifest`, `2 WorldConfig`, `3 CellPage`, `4 VmPage`,
`5 BondPage`, `6 FieldTile`, `7 Genome`, `8 RngState`, `9 SchedulerState`,
`10 LineageSegment`, `11 JournalSegment`, `12 AnalyticsSegment`, `13 PhysicsState`,
`14 EvolutionState`. Значения `kind`/`opcode`/`flag` не переиспользуются (правило
[persistence-spec.md](../persistence-spec.md) §11).

### 2.2. Идентичность, манифест и `state_hash`

- `CheckpointId` — BLAKE3 digest канонического payload `ManifestV1`; `content_digest`
  объекта `.vgo` — `BLAKE3("VGO1" || kind_le_u16 || schema_le_u16 || canonical_payload)`.
  Сжатие и его уровень в идентичность не входят ([persistence-spec.md](../persistence-spec.md) §4.1).
- `ManifestV1` содержит `world_id`, `branch_id`, `tick`, `sim_time_q32_32`, `reasons`,
  `parent_checkpoint_id`, `engine_build_id`, `ruleset_hash`, `isa_version`,
  `snapshot_schema_version`, `determinism_profile`, `generation_metrics`,
  `journal_cursor`, `state_hash` и отсортированные `sections` — дескрипторы
  `(kind, schema_version, logical_key, object_digest, required)`.
- `state_hash` v1 считается по `BLAKE3("VGSTATE1" || section_count_le_u32 || для
  каждой секции, отсортированной по (kind, logical_key): kind_le_u16 ||
  schema_le_u16 || logical_key_len_le_u32 || logical_key || object_digest[32])`.
  Флаг `required`, причины, `parent_checkpoint_id`, `engine_build_id`,
  `ruleset_hash`, `generation_metrics`, `journal_cursor` и метаданные каталога
  (создание, имена, теги, **pin**) в `state_hash` не входят и меняться от них не
  должны ([manifest.rs](../../crates/vitagene-protocol/src/manifest.rs)).
- `schema_version` секции входит в preimage `state_hash`: смена версии схемы при
  тех же логических значениях меняет и `state_hash` (это ключевой факт для
  векторов миграции).
- `CheckpointReason` v1 — постоянные коды `1..=9`: `Manual`, `Autosave`,
  `Generation`, `Milestone`, `Fork`, `PopulationCrash`, `Extinction`,
  `UserIntervention`, `BranchFork`. `reasons` сортируются и дедуплицируются при
  кодировании; новый код причины (если он появится в v2) сломает v1-декодер как
  `InvalidEnumValue { name: "CheckpointReason", value: ... }` и изменит
  `CheckpointId`, хотя может не изменить `state_hash`.
- Восстановление читает манифест и объекты напрямую, без цепочек дельт; родительская
  ссылка — историческая и не требуется для реконструкции состояния
  ([persistence-spec.md](../persistence-spec.md) §5).

### 2.3. Диагностика v1 при несовместимых версиях

Точные коды, на которые опираются векторы (все ошибки протокола доступны как
`ProtocolError`, а в слое репозитория оборачиваются в `PersistenceError::Protocol`):

| Ситуация | Диагностика v1 |
| --- | --- |
| Неверный magic `.vgo` | `ProtocolError::InvalidMagic { expected, found }` |
| `envelope_version != 1` | `ProtocolError::UnsupportedEnvelopeVersion(version)` (тест на `2` уже есть в [`vgo.rs`](../../crates/vitagene-protocol/src/vgo.rs)) |
| Неизвестный codec/flags/reserved `.vgo` | `UnsupportedCodec(u8)` / `UnsupportedFlags(u8)` / `NonZeroReserved(u32)` |
| Неизвестный `ObjectKind` в заголовке `.vgo` | `ProtocolError::UnknownObjectKind(id)`; при чтении `.vgs` контейнера `decode_vgo_bytes` превращает это в `PersistenceError::CorruptObject { digest, reason }` с текстом про unknown kind |
| Неизвестный kind в манифесте, `required=true` | `ProtocolError::UnknownRequiredSectionKind(kind)` при декодировании дескриптора/манифеста |
| Неизвестный kind в манифесте, `required=false` | `ManifestV1::decode_payload` пропускает дескриптор; `WorldRepository::load_checkpoint_detailed` не читает секцию, кладёт дескриптор в `LoadedCheckpoint::skipped_optional_sections`; при этом дескриптор участвует в `state_hash` |
| `schema_version == 0` в DTO/заголовке `.vgo` | `ProtocolError::InvalidSchemaVersionZero { kind }`; в дескрипторе манифеста — `ProtocolError::InvalidPayload("section descriptor schema_version must be non-zero")` |
| Неподдерживаемая `schema_version` секции/объекта | `ProtocolError::UnsupportedSchemaVersion { kind, version }` через `VersionRegistry::V1.check` (в `CasStore::put`, `get_checked`, загрузке/импорте); заголовок `.vgo` сам по себе проверяет только `!= 0`, поэтому реестр обязателен на уровне потребителя |
| `snapshot_schema_version != 1` | `ProtocolError::UnsupportedSnapshotSchemaVersion(version)` в `ManifestV1::encode_payload`/`decode_payload` |
| Неподдерживаемый major `.vgs` | `ProtocolError::InvalidVgs("unsupported .vgs major version {major}")` |
| Неподдерживаемые flags `.vgs` / `VGIX` версия / битый footer | `ProtocolError::InvalidVgs(...)` с конкретной причиной |
| Несовпадение метаданных объекта с дескриптором | `PersistenceError::ObjectMetadataMismatch { digest, expected_kind, expected_schema, found_kind, found_schema }` |
| Несовпадение digest манифеста/`state_hash` | `PersistenceError::ManifestDigestMismatch` / `PersistenceError::StateHashMismatch { expected, actual }` на уровне репозитория; `ProtocolError::DigestMismatch` в `ManifestV1::verify_state_hash` / `verify` протокола |
| Версия каталога не 1 | `PersistenceError::UnsupportedCatalogVersion(version)` |
| Версия sidecar провенанса не 1 | `ProtocolError::UnsupportedMessageSchemaVersion { message: "sim_v2.provenance", version }` |
| Коллизия при импорте `.vgs` | `PersistenceError::ImportConflict(String)` (политики `ImportCollisionPolicy`/`ImportHeadPolicy` явные) |

### 2.4. Известные пробелы v1, которые мотивируют v2-векторы

- **Возраст клетки и полнота `CellPageV1`.** `age_ticks: Vec<u32>` в `CellPageV1`,
  тогда как в `vitagene-cell` возраст уже `u64`; [ADR-0010](../adr/0010-distribution-ready-invariants.md)
  и [14-nexus-decisions.md](../14-nexus-decisions.md) §14.7 фиксируют нехватку
  `u64`/накопленного возраста, а также отсутствие в `CellPageV1` резервов
  клетки/репликации/таймеров/ссылок линий/RNG и глобальных счётчиков инструкций.
- **`BondPageV1`.** Содержит `transport_state` и `pending_signals`, которых, по
  замечанию ADR-0010/14, нет в физической `Bond`; полнота авторитетного состояния
  требует выравнивания схемы и явной фиксации, какие поля авторитетны.
- **`EvolutionStateV1` и детекторы.** DTO хранит `median_depth_high_water_q16_16`,
  `max_depth_high_water` и `detectors: [MilestoneDetectorV1 { detector_id: u16,
  armed, last_fired_tick, observed_peak_q16_16, cooldown_until_tick }]`, но в нём
  нет `next_generation_threshold`/`highest_threshold_emitted`, которые
  [persistence-spec.md](../persistence-spec.md) §6 требует хранить для
  generation-триггера. Миграция не может «придумать» порог без явной политики.
- **`LineageSegmentV1`.** `LineageRecordV1` содержит только одиночный
  `parent_lineage_id`, `birth_tick`, `birth_depth: u32`, `genome_digest`,
  `mutation_count`; нет типизированных рёбер DAG/HGT, хотя
  [07-evolution-analytics.md](../07-evolution-analytics.md) описывает DAG с
  типизированными связями и правило «HGT не увеличивает глубину».
- **`StateRootHash` v2.** OQ-10: будущий placement-independent корневой хеш
  требует нового ADR, доменов, канонических ключей и golden-векторов; текущий
  `state_hash` v1 и форматы v1 не меняются на месте ([ADR-0010](../adr/0010-distribution-ready-invariants.md) §9).
- **`.vgs` minor.** Документированное правило — «неизвестный major — отказ;
  неизвестный minor принимается, только если понятны все обязательные flags и
  схемы» ([save-format-v1.md](../protocol/save-format-v1.md) §7), но
  `VgsHeader::decode` в текущем коде `minor` не проверяет и `flags` уже жёстко
  равен 0. Это нужно зафиксировать тестом v2-читателя, чтобы minor не стал
  каналом молчаливого игнорирования обязательных возможностей.
- **Провенанс и интервенции.** `ProvenanceRecordV1` (schema 1) и `sim_v2`
  сознательно оставлены sidecar и не входят в checkpoint/`state_hash`/`.vgs`
  ([ADR-0012](../adr/0012-external-interventions-and-provenance.md)); изменение
  их схемы не должно менять биологическое состояние и v1-фикстуры.

## 3. Матрица совместимости читатель/писатель

Матрица объединяет все оси версий §2.1. «v1 reader/writer» — текущее поведение
кода; «v2 reader/writer» — предлагаемое поведение будущей реализации.

| Читатель → / Писатель ↓ | v1 writer (текущий) | v2 writer (предложение) |
| --- | --- | --- |
| **v1 reader** (текущий) | **OK.** Читает `.vgo` v1, `.vgs` major 1, манифесты/секции schema 1, каталог schema 1; проверяет digest/`state_hash` и инварианты; golden-фикстуры неизменны. | **Явный отказ, без частичной загрузки.** На первом несовместимом слое: `UnsupportedEnvelopeVersion(2)` для `.vgo` v2; `UnsupportedSnapshotSchemaVersion(2)` для манифеста v2; `UnsupportedSchemaVersion { kind, version }` для обязательной секции schema 2; `UnknownRequiredSectionKind(15)` для нового обязательного kind; `InvalidEnumValue { name: "CheckpointReason", ... }` для новой причины; `InvalidVgs("unsupported .vgs major version 2")` для `.vgs` major 2; `UnsupportedCatalogVersion(2)` для каталога schema 2. Молчаливое понижение, игнорирование обязательных данных или пересчёт v1-хеша не допускаются. |
| **v2 reader** (предложение) | **OK + явная миграция.** Читает v1 без изменения оригиналов; миграция DTO в v2 выполняется только явной командой и создаёт новый checkpoint/каталог-запись; v1-оригиналы остаются доступны и проверяемы. | **OK.** Читает v2-объекты, манифест v2, новые kind/схемы и `.vgs` v2; проверяет каноничность, digest, `state_hash`/`StateRootHash` v2 и полноту инвариантов. |
| **Будущий reader > v2** | OK. | **Правило minor/major (предложение):** неизвестный major → отказ с точной диагностикой; неизвестный minor принимается только если все обязательные flags и все обязательные схемы/kind'ы понятны, иначе отказ с перечислением неизвестных обязательных элементов; неизвестные optional-секции допускаются только с явной пометкой и не теряются при последующем сохранении без предупреждения. |

Отдельные правила матрицы (предложение v2):

1. **Писатель по умолчанию.** v2 writer не переводит мир на v2 неявно: запись v2
   включается явным параметром/командой и только если состояние содержит
   v2-данные, которые нельзя представить в v1 без потерь. Иначе writer может
   продолжать писать v1.
2. **Downgrade v2 → v1 запрещён по умолчанию** (вектор `MIG-V2-04`). Если в
   будущем появится отдельный lossless-конвертер для узкого подмножества, он
   обязан: быть отдельной явной командой; проверять представимость каждого поля
   без потерь; при любой непредставимости падать с ошибкой, а не обрезать;
   создавать новый checkpoint/ветку и запись провенанса; не трогать оригинал.
3. **Независимость осей.** Новый `envelope_version` не обязан совпадать с
   `snapshot_schema_version`, а bump `schema_version` одной секции не требует bump
   `.vgo`-конверта. Но *каждый* слой, который читает чужую версию, обязан
   проверять её явно; «понятный декодер» не означает «поддерживаемая версия».
4. **Никакого переиспользования ID.** Новые `ObjectKind`, `CheckpointReason`,
   типы/коды протокола и opcode ISA получают новые значения; старые байты никогда
   не переинтерпретируются (ADR-0007, save-format-v1 §7).
5. **Проверка после миграции.** Успешная миграция проверяет канонический
   round-trip нового снапшота, инварианты мира (масса/энергия/ID/ссылки) и
   `state_hash`/`StateRootHash` нового checkpoint; сравнение с v1-хешем
   запрещено как критерий равенства, потому что preimage/схемы различаются.

## 4. Соглашения для векторов

- Идентификаторы: `MIG-V2-00` … `MIG-V2-10`.
- У каждого вектора явно указаны **Статус** (факт v1 или предложение v2),
  **Цель**, **Источник** (какие версии формата на входе и выходе), **Вход**
  (JSON-подобное описание фикстуры; бинарные payload'ы описываются полями, а не
  файлами), **Ожидаемое поведение** (успех или точная ошибка/код),
  **Канонический результат и инварианты**, **Что проверяет тест**.
- Если тест описывает «сохранение pin»: pin — метаданные каталога и не входит в
  `state_hash`; исходный checkpoint сохраняет свой pin, если только пользователь
  явно не снял его; миграция не переносит и не снимает pin молча. Новый checkpoint
  создаётся без pin, если запрос явно не просит `pin=true`.
- Предлагаемые новые имена ошибок (например, `DowngradeNotSupported`,
  `UnsupportedIsaVersion`, `MigrationInputRequired`, `SnapshotIncomplete`)
  помечены как предложения; там, где поведение уже есть, используются точные
  существующие коды из §2.3.

## 5. Векторы

### MIG-V2-00 — Контрольный v1 round-trip и неизменность golden-фикстур

- **Статус:** факт v1 (базовый контроль, без него остальные векторы не имеют
  смысла).
- **Цель:** зафиксировать, что v1 читается и перечитывается байт-в-байт, а введение
  v2-кода не меняет ни одного байта v1-эталонов и ни одного `state_hash`.
- **Источник:** v1 → v1.
- **Вход:** реальные golden-фикстуры из §8: `fixture_checkpoint.vgs` (один корневой
  манифест, 17 объектов, checkpoint id из `fixture_checkpoint.id`),
  `world_config_v1.vgo`, `manifest_v1.bin`, `cell_page_v1.bin`,
  `vgo_header_v1.bin`, `rng_state_v1.bin`, `scheduler_state_v1.bin`.
- **Ожидаемое поведение:** успешное чтение; `read_vgs_bytes` возвращает ровно 17
  записей и 17 объектов; `root_manifests()[0] == fixture_manifest_v1()`;
  `manifest.state_hash == WorldSnapshot::fixture_v1().state_hash()`;
  `decode_vgo_bytes` проверяет digest и возвращает `WorldConfigV1` schema 1.
- **Канонический результат и инварианты:** повторное кодирование каждого v1 DTO
  даёт те же байты; `CheckpointId` и `state_hash` совпадают с эталоном; любые
  изменения формата v2 не меняют эти значения. Pin-флаг, добавленный в каталог
  поверх этой фикстуры, не меняет `state_hash`.
- **Что проверяет тест:** существующие golden-тесты
  (`golden_and_fuzz.rs`, `sim_v2_protocol.rs`, `golden_fixtures.rs`) остаются
  зелёными без обновления ожидаемых байтов; новый v2-код не трогает v1-константы
  `VGO_MAGIC`, `VGO_ENVELOPE_VERSION_V1`, `V1_SCHEMA_VERSION`, `ObjectKind 1..=14`,
  `VGS_MAJOR_V1`, `VGS_FOOTER_MAGIC`.

### MIG-V2-01 — Добавление нового поля в существующую секцию

- **Статус:** предложение v2.
- **Цель:** доказать, что добавление поля в существующую секцию делается только
  через новую `schema_version` (каноническое кодирование позиционное, TLV/тегов
  полей нет), а миграция значений детерминирована и не меняет старый объект.
- **Источник:** v1 → v2 (миграция); v2 → v2 (round-trip).
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source_checkpoint": "v1 (fixture_v1 / реальный v1 checkpoint)",
    "kind": "CellPage",
    "from_schema_version": 1,
    "to_schema_version": 2,
    "proposed_new_field": {
      "name": "stress_q16_16",
      "type": "i32",
      "default_from_v1": 0
    },
    "section_descriptor": {
      "kind": 3,
      "schema_version": 2,
      "logical_key": "page_start_id=0",
      "required": true
    }
  }
  ```
  Конкретное имя поля — иллюстрация; важно, что `CellPage` schema 1 остаётся
  неизменной, а новая раскладка получает `schema_version=2` (тип `CellPageV2` /
  аналогичный DTO).
- **Ожидаемое поведение:**
  - v2 reader читает v1-секцию schema 1, выполняет явную миграцию и создаёт новый
    checkpoint с секцией schema 2; поля v1 копируются без изменений, новое поле
    получает детерминированное значение по правилу миграции (`0` или значение из
    явно переданной политики, но не случайное/не из wall-clock).
  - v1 reader на **обязательной** секции schema 2 отказывает с
    `ProtocolError::UnsupportedSchemaVersion { kind: CellPage, version: 2 }`
    (через `PersistenceError::Protocol`); на необязательной — пропускает и
    помечает в `skipped_optional_sections`, но такой пропуск не должен
    превращаться в молчаливую потерю при пересохранении.
  - `.vgo`-объект schema 2 не принимается `CasStore::put`/`get_checked` v1
    (`UnsupportedSchemaVersion` / `ObjectMetadataMismatch`), даже если заголовок
    `.vgo` формально декодируется (он проверяет только `schema_version != 0`).
- **Канонический результат и инварианты:**
  - Новый `CheckpointId` и новый `state_hash` (в preimage входит `schema_version`),
    они не равны v1-значениям; старый checkpoint и его объекты остаются в CAS и
    читаются v1 без изменений.
  - Round-trip v2→v2 даёт байт-в-байт те же payload'ы и дескрипторы; сортировка
    секций по `(kind, logical_key)` сохраняется; pin исходного checkpoint
    сохраняется в каталоге, новый checkpoint по умолчанию не pinned.
  - Миграция идемпотентна по результату: повторный запуск на том же v1-входе с той
    же политикой даёт тот же `CheckpointId` (при одинаковых метаданных манифеста).
- **Что проверяет тест:** точная ошибка v1 на schema 2; успешная миграция v2;
  байтовая стабильность round-trip; неизменность v1 golden-фикстур; отсутствие
  мутаций исходного checkpoint-а/каталога при отказе.

### MIG-V2-02 — Добавление новой секции/нового `ObjectKind`

- **Статус:** предложение v2 (с опорой на существующее v1-поведение unknown
  optional/required).
- **Цель:** проверить два режима нового типа: необязательная вспомогательная
  секция (v1 может открыть мир, явно пометив пропуск) и обязательная секция
  (v1 обязан отказать).
- **Источник:** v1 → v2 (появление kind 15), v2 → v2 (чтение), v1 reader × v2
  input (отказ/пропуск).
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "new_kind_id": 15,
    "proposed_name": "DetectorState / auxiliary section (имя условно)",
    "variants": [
      {
        "case": "optional_section",
        "descriptor": {
          "kind": 15,
          "schema_version": 1,
          "logical_key": "singleton",
          "required": false
        }
      },
      {
        "case": "required_section",
        "descriptor": {
          "kind": 15,
          "schema_version": 1,
          "logical_key": "singleton",
          "required": true
        }
      }
    ],
    "state_hash_preimage_effect": "kind и schema_version входят в state_hash; required — нет"
  }
  ```
  `ObjectKind::from_u16(15)` в v1 возвращает `UnknownObjectKind(15)`; ID 15 не
  должен быть занят ничем другим до принятия ADR.
- **Ожидаемое поведение:**
  - **Обязательная секция kind 15 в манифесте:** v1 отклоняет декодирование
    манифеста как `ProtocolError::UnknownRequiredSectionKind(15)`; v2 reader
    декодирует и проверяет payload.
  - **Необязательная секция kind 15 (`required=false`):** v1
    `ManifestV1::decode_payload` принимает дескриптор (неизвестный не-required
    kind разрешён), `load_checkpoint_detailed` не читает объект и возвращает
    дескриптор в `skipped_optional_sections`; `state_hash` при этом сходится,
    потому что дескриптор входит в preimage. Однако при экспорте/импорте через
    `.vgs` v1 объект kind 15 не пройдёт декодирование заголовка
    (`VgoHeader::decode` → `UnknownObjectKind(15)`, на уровне
    `read_vgs_bytes` — `PersistenceError::CorruptObject` с reason про unknown
    kind). v2 reader читает секцию полностью.
  - v1 writer не может создать kind 15 (`UnknownObjectKind(15)`), а v2 writer,
    пишущий kind 15 в v1-совместимом контейнере, должен пометить его как
    необязательный только если это действительно безопасно для данных.
- **Канонический результат и инварианты:** новый kind получает постоянный ID и
  не переиспользует 1..=14; дескрипторы остаются отсортированы по
  `(kind, logical_key)`; миграция создаёт новый checkpoint с новым `state_hash`;
  при пропуске optional-секции v1-загрузчиком факт пропуска видим вызывающему
  коду и не может привести к молчаливому удалению секции при последующем
  сохранении (v2 writer обязан сохранить её или отказать, а не потерять).
- **Что проверяет тест:** v1 на required kind 15 → `UnknownRequiredSectionKind(15)`;
  v1 на optional kind 15 → успешная загрузка с непустым
  `skipped_optional_sections` и неизменным `state_hash`; v1 `.vgs` с объектом
  kind 15 → ошибка; v2 читает оба варианта и сохраняет round-trip.

### MIG-V2-03 — ISA v2: новая инструкция/новая версия GeneVM

- **Статус:** предложение v2 (v1: `ISA_VERSION=1`, 45 opcodes, см.
  [isa-v1.md](../isa-v1.md), [ADR-0007](../adr/0007-isa-v1-kept-and-semantics.md)).
- **Цель:** проверить, что ISA v2 не переинтерпретирует старые opcode'ы и не
  исполняется v1-читателем/VM, а хранится и мигрирует с явной проверкой версии ISA
  на всех уровнях (манифест, конфиг мира, геном, VM).
- **Источник:** v1 → v2 (миграция мира/геномов), v2 → v2; v1 reader × v2 input —
  отказ.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source_manifest": { "isa_version": 1, "ruleset_hash": "22..22" },
    "target_manifest": { "isa_version": 2, "ruleset_hash": "новый digest" },
    "target_world_config": { "isa_version": 2, "ruleset_version": 2 },
    "genomes": [
      { "isa_version": 1, "bytes": "канонические байты VGEN v1 (эталон)" },
      { "isa_version": 2, "new_opcode": 45, "bytes": "канонические байты VGEN v2" }
    ],
    "genome_logical_key_rule": "isa_version u32 || BLAKE3('VGEG1' || isa_version || bytes)",
    "vm_pages": "VmPage schema 2 (если меняется раскладка/семантика VM state)"
  }
  ```
- **Ожидаемое поведение:**
  - v1 reader (не знающий ISA v2) отклоняет снимок до исполнения VM с явной
    диагностикой несовместимой ISA (предлагаемый код
    `UnsupportedIsaVersion(2)` / `IsaVersionIncompatible`; в текущем коде
    `GenomeError::UnsupportedIsaVersion(u16)` уже существует в крейте генома, но
    для persistence/манифеста нужен явный typed-код, а не общий `InvalidPayload`).
    `ManifestV1.isa_version` и `WorldConfigV1.isa_version` обязаны проверяться
    согласованно; расхождение между ними — отказ.
  - v2 reader с поддержкой ISA v2 принимает v2-снимок; v1-геномы внутри
    v2-снимка допустимы только если VM/правила явно поддерживают несколько ISA и
    это отражено в `isa_version` каждого генома; иначе — явный отказ, а не
    попытка исполнить байты v1 как v2.
  - Никакой opcode/номер инструкции ISA v1 не переиспользуется под новое значение;
    неизвестный opcode в v1-декодере генома — ошибка декодирования, а не NOP.
  - Поведенческая совместимость: миграция v1→v2 с изменением правил/VM не
    обещает идентичную эволюцию; для продолжения требуется совместимый
    `engine_build_id`/`ruleset_hash`/`determinism_profile` или явное согласие
    пользователя на новую поведенческую ветку (persistence-spec §11).
- **Канонический результат и инварианты:** digest'ы геномов с одинаковыми байтами,
  но разными `isa_version`, различаются (domain separation в ключе); VM-страницы
  и состояние не мигрируют «наполовину» — либо новый checkpoint целиком на v2-
  схемах, либо отказ без изменений; старый v1-checkpoint остаётся читаемым v1;
  `state_hash`/`StateRootHash` v2 пересчитывается для нового checkpoint.
- **Что проверяет тест:** отказ v1 на `isa_version=2`; отсутствие исполнения VM
  при отказе загрузки; разные digest'ы геномов ISA 1/2; round-trip v2;
  канонические ISA v1 фикстуры/тест-векторы неизменны; неизвестный opcode
  отклоняется.

### MIG-V2-04 — Отказ от downgrade v2 → v1

- **Статус:** предложение v2 (правило уже задекларировано в
  [persistence-spec.md](../persistence-spec.md) §11: «тестировать миграции и
  отказ от downgrade»).
- **Цель:** гарантировать, что v2-состояние нельзя молча понизить до v1, потеряв
  поля/секции/провенанс или подделав совместимый v1-`state_hash`.
- **Источник:** v2 → v1 (запрос downgrade), v2 → v1 reader (чтение).
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source": {
      "checkpoint": "v2 checkpoint с CellPage schema 2 / snapshot_schema_version 2 / возможно kind 15",
      "pins": ["manual-tag", "milestone-1000"],
      "provenance_sidecar": "не входит в checkpoint"
    },
    "requests": [
      { "op": "downgrade_checkpoint", "target": "v1", "allow_lossy": false },
      { "op": "export_vgs", "target_major": 1 },
      { "op": "read_with_v1_binary" }
    ]
  }
  ```
- **Ожидаемое поведение:**
  - Запрос downgrade по умолчанию отклоняется с явной диагностикой
    (предлагаемый код `DowngradeNotSupported`/`LossyDowngradeRequiresExplicitOptIn`
    с указанием конкретных непредставимых полей/секций/версий). Если явный
    lossless-режим для узкого подмножества всё же вводится, он должен
    перечислить, почему преобразование lossless, и всё равно отказывать при
    любом v2-only поле/kind/схеме.
  - v1 reader на v2-файлах отказывает на первом несовместимом слое:
    `.vgs` major 2 → `InvalidVgs("unsupported .vgs major version 2")`;
    `.vgo` envelope 2 → `UnsupportedEnvelopeVersion(2)`; манифест с
    `snapshot_schema_version=2` → `UnsupportedSnapshotSchemaVersion(2)`;
    обязательная секция schema 2 → `UnsupportedSchemaVersion { kind, version: 2 }`;
    required kind 15 → `UnknownRequiredSectionKind(15)`; новая причина
    checkpoint-а → `InvalidEnumValue`; каталог schema 2 →
    `UnsupportedCatalogVersion(2)`.
  - Не допускается «умное» удаление v2-полей, пересчёт `state_hash` по правилам
    v1 или запись v1-манифеста, который выглядит валидно, но теряет данные.
- **Канонический результат и инварианты:** при любом отказе исходный v2-checkpoint,
  его объекты, каталог и pins не изменяются (атомарность операции); v1-бинарник
  не создаёт побочных файлов; если в будущем разрешён явный lossless-вывод, это
  новый checkpoint/ветка с новой записью провенанса и предупреждением, исходник
  остаётся pinned и читаемым v2.
- **Что проверяет тест:** точные ошибки каждого слоя; отсутствие мутаций
  каталога/CAS/pins после отказа; попытка вручную собрать v1-манифест с
  усечёнными секциями отклоняется проверкой полноты/схемы; v2 reader после
  отказа по-прежнему читает исходник.

### MIG-V2-05 — Изменение канонического кодирования

- **Статус:** предложение v2.
- **Цель:** зафиксировать, что любое изменение канонического кодирования payload
  или preimage `state_hash` — это новая версия схемы/домена, а не «тихая»
  замена байтов; старые golden-байты и старые хеши остаются валидными для своей
  версии.
- **Источник:** v1 → v2 (новая схема/новый домен), v1/v2 сравниваются только на
  уровне логических инвариантов, не хешей.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "case_a_payload_encoding": {
      "kind": "FieldTile",
      "from_schema_version": 1,
      "to_schema_version": 2,
      "logical_values": "те же значения Q16.16",
      "v1_encoding": "фиксированная плотная раскладка v1",
      "v2_encoding": "новая каноническая раскладка (например, явные теги/иной порядок map-полей)"
    },
    "case_b_state_hash_domain": {
      "v1_domain": "VGSTATE1",
      "v2_domain": "VGSTATE2 (предлагаемый StateRootHash v2, OQ-10)",
      "same_sections": "один и тот же набор дескрипторов"
    }
  }
  ```
- **Ожидаемое поведение:**
  - Вариант A: байты schema 1 и schema 2 для одних логических значений различны;
    меняется `content_digest` и `state_hash`; v1 reader отклоняет обязательную
    секцию schema 2 (`UnsupportedSchemaVersion`); v2 reader принимает schema 2 и
    не переинтерпретирует schema 1-байты как schema 2. Канонический энкодер
    детерминирован относительно порядка вставки в ассоциативные контейнеры.
  - Вариант B: `BLAKE3("VGSTATE1" || ...)` и `BLAKE3("VGSTATE2" || ...)` над
    одинаковыми дескрипторами дают разные digest'ы (domain separation); v1
    `state_hash` не заменяется на v2-значение in place; v2 manifest/checkpoint
    объявляет `snapshot_schema_version=2` и использует новый домен; v1-фикстура
    `fixture_checkpoint.vgs` продолжает проверяться по `VGSTATE1`.
  - Неизвестный decoder/reader не пытается «угадать», какой канонический формат
    перед ним; версия берётся из явного поля, а не из эвристики по длине.
- **Канонический результат и инварианты:** v1 golden-байты заморожены; v2
  round-trip байт-в-байт стабилен; порядок секций/записей канонический; смена
  домена не ломает проверку старых checkpoint-ов; сравнение v1- и v2-хешей
  запрещено как критерий эквивалентности (сравниваются логические значения и
  инварианты).
- **Что проверяет тест:** golden-тест на неизменность v1-байтов; тест domain
  separation `VGSTATE1 != VGSTATE2`; round-trip v2 при переставленном порядке
  вставки; отказ v1 на schema 2; тест, что смена только codec/сжатия не меняет
  digest, а смена канонического кодирования — меняет.

### MIG-V2-06 — Миграция `DetectorState` / `EvolutionState`

- **Статус:** предложение v2 (пробел зафиксирован в §2.4).
- **Цель:** сохранить состояние milestone/generation-детекторов при миграции без
  дублирования срабатываний после reload и без выдумывания порогов.
- **Источник:** v1 `EvolutionStateV1` schema 1 → v2 `EvolutionStateV2`
  (schema 2) + явная политика порогов; v2 → v2.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source_evolution_state_v1": {
      "schema_version": 1,
      "median_depth_high_water_q16_16": 360448,
      "max_depth_high_water": 7,
      "detectors": [
        {
          "detector_id": 1,
          "armed": true,
          "last_fired_tick": 1000,
          "observed_peak_q16_16": 393216,
          "cooldown_until_tick": 2000
        },
        {
          "detector_id": 2,
          "armed": false,
          "last_fired_tick": null,
          "observed_peak_q16_16": null,
          "cooldown_until_tick": 0
        }
      ]
    },
    "migration_context_required_v2": {
      "generation_step_q16_16": 6553600,
      "next_detector_id": 3,
      "unknown_detector_policy": "preserve"
    }
  }
  ```
  `360448 / 65536 = 5.5` глубины; фактические значения в векторе должны быть
  согласованы с выбранной политикой порогов, но тест обязан проверять именно
  детерминированность и сохранение ID/полей, а не конкретную биологическую
  эвристику.
- **Ожидаемое поведение:**
  - В v2 появляются поля состояния generation-триггера (предлагаемые имена:
    `next_generation_threshold`, `highest_threshold_emitted`) и/или отдельная
    схема `DetectorState`; миграция заполняет их **только** по явно переданной
    `GenerationThresholdPolicy` из правил/конфига. Если политика не передана или
    неоднозначна — отказ (предлагаемый код `MigrationInputRequired`) без записи
    нового checkpoint.
  - Все существующие `detector_id`, `armed`, `last_fired_tick`,
    `observed_peak_q16_16`, `cooldown_until_tick` переносятся без изменений;
    неизвестные/будущие `detector_id` не удаляются (политика `preserve`), иначе
    явная ошибка. Дубликаты `detector_id` — `ProtocolError::DuplicateEntry("milestone detectors")`;
    порядок канонический по `detector_id`.
  - Пустая популяция (`median_depth_high_water_q16_16 = null`,
    `max_depth_high_water = 0`) не порождает выдуманных порогов: поля остаются
    `null`/отсутствующими по схеме v2.
  - v1 reader на `EvolutionState` schema 2 (required) —
    `UnsupportedSchemaVersion { kind: EvolutionState, version: 2 }`.
- **Канонический результат и инварианты:** новый checkpoint имеет новый
  `state_hash`; после загрузки v2-снимка детекторы не срабатывают повторно на уже
  пройденном пороге (поведенческий тест на milestone-once); `state_hash` не
  зависит от порядка хранения детекторов; pins исходного checkpoint сохранены.
- **Что проверяет тест:** отказ без политики; успешная миграция с политикой;
  точное сохранение всех полей детекторов и их ID; отсутствие повторного
  срабатывания после reload; отказ v1 на schema 2; round-trip v2; детерминизм
  `CheckpointId`/`state_hash` при одинаковом входе.

### MIG-V2-07 — Миграция DAG/линий (lineage v2)

- **Статус:** предложение v2 (v1: `LineageSegmentV1` без типизированных рёбер).
- **Цель:** перейти от одиночного `parent_lineage_id` к DAG с типизированными
  рёбрами, сохранив глубины и инварианты [07-evolution-analytics.md](../07-evolution-analytics.md)
  (HGT не увеличивает глубину; несколько вертикальных родителей — `max + 1`).
- **Источник:** v1 `LineageSegmentV1` schema 1 → v2 `LineageSegmentV2` schema 2;
  v2 → v2.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source_segments_v1": [
      {
        "schema_version": 1,
        "segment_id": 1,
        "sealed": true,
        "records": [
          {
            "lineage_id": 10,
            "parent_lineage_id": null,
            "birth_tick": 0,
            "birth_depth": 0,
            "genome_digest": "aa..aa",
            "mutation_count": 0
          },
          {
            "lineage_id": 11,
            "parent_lineage_id": 10,
            "birth_tick": 120,
            "birth_depth": 1,
            "genome_digest": "bb..bb",
            "mutation_count": 3
          }
        ]
      }
    ],
    "target_edges_v2": [
      { "child_lineage_id": 10, "kind": "no_parent" },
      { "child_lineage_id": 11, "parent_lineage_id": 10, "kind": "vertical" }
    ],
    "future_typed_edges": ["vertical", "horizontal_transfer"],
    "cycle_case": [
      { "child_lineage_id": 11, "parent_lineage_id": 10, "kind": "vertical" },
      { "child_lineage_id": 10, "parent_lineage_id": 11, "kind": "vertical" }
    ]
  }
  ```
- **Ожидаемое поведение:**
  - Миграция создаёт для каждого v1-рекорда: `parent_lineage_id = null` → нет
    рёбер; `parent_lineage_id = Some(p)` → ровно одно ребро `kind=vertical`
    (`child = lineage_id`, `parent = p`). Остальные поля (`birth_tick`,
    `birth_depth`, `genome_digest`, `mutation_count`, `lineage_id`) копируются
    без изменений; `birth_depth` v1 трактуется как уже посчитанная вертикальная
    глубина.
  - В v2 допускаются дополнительные типизированные рёбра (например,
    `horizontal_transfer`), но: рёбра канонически отсортированы и без дубликатов
    (`DuplicateEntry("lineage edges")`); цикл запрещён (ошибка
    `InvalidPayload("lineage cycle")` или typed-код); для нескольких вертикальных
    родителей (`vertical` от разных родителей) `birth_depth = max(глубин
    родителей) + 1`, HGT-ребро глубину не увеличивает.
  - Ссылки на родителей вне сегмента разрешены только на уже существующую
    (включая sealed) запись или на явно разрешённый внешний якорь; висячая
    ссылка на отсутствующую линию — отказ, а не тихое создание узла.
  - v1 reader на `LineageSegment` schema 2 (required) —
    `UnsupportedSchemaVersion { kind: LineageSegment, version: 2 }`.
- **Канонический результат и инварианты:** новый checkpoint/сегмент с новым
  `state_hash`; старые sealed v1-сегменты остаются в CAS и читаются v1;
  `LineageSegmentV1::encode_payload` байт-в-байт прежний; суммарные метрики
  поколений (`GenerationMetricsV1`) не искажаются миграцией; pins сохранены.
- **Что проверяет тест:** миграция v1→v2 (число рёбер, типы, глубины);
  детекция цикла/дубликатов/неканонического порядка; правило `max + 1` и
  «HGT не меняет глубину»; отказ v1 на schema 2; round-trip v2; неизменность
  v1 golden-сегментов.

### MIG-V2-08 — Изменение схемы provenance/интервенций (v2)

- **Статус:** предложение v2; v1-факт: `ProvenanceRecordV1` schema 1 — sidecar,
  не входит в checkpoint, `state_hash`, `ObjectKind 1..=14` и `.vgs` ([ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md)).
- **Цель:** показать, что изменение схемы провенанса/интервенций не меняет
  биологическое состояние, не загрязняет `.vgs` и не ломает v1/v2 wire-коды,
  а миграция sidecar-записей версионируется отдельно.
- **Источник:** v2 extension sidecar schema 1 → schema 2 (предложение);
  checkpoint-состояние v1/v2 не меняется от наличия sidecar.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "sidecar_store_not_checkpoint": {
      "record_v1": {
        "schema_version": 1,
        "provenance_kind": "ArtificialGenomeInjection",
        "actor_id": "agent-1",
        "actor_kind": "AiAgent",
        "client_identity": { "Verified": { "actor": "agent-1", "verifier": "local-host" } },
        "skill": { "skill_id": "skill-1", "version": "1.0.0" },
        "session_id": "session-1",
        "proposal_id": "33..33",
        "approval": { "approval_id": "44..44", "proposal_id": "33..33", "content_hash": ".." },
        "idempotency_key": "intervention-001",
        "content_hash": "..",
        "world_id": "..",
        "branch_id": "..",
        "world_epoch": 2,
        "applied_at_tick": 100,
        "revision": 7,
        "selection_origin": "UserDirected",
        "external_delta": { "matter_raw": 1000, "energy_raw": 65536 },
        "counts_as_natural_mutation": false
      },
      "proposed_record_v2": {
        "schema_version": 2,
        "base": "record_v1",
        "additive_fields": ["migration_provenance_ref / policy_version (пример)"]
      }
    },
    "checkpoint_fixture": "v1 snapshot, state_hash H1; в .vgs нет sidecar"
  }
  ```
- **Ожидаемое поведение:**
  - v1/v2 wire-декодер `ProvenanceRecordV1::validate` на `schema_version != 1`
    возвращает `ProtocolError::UnsupportedMessageSchemaVersion { message:
    "sim_v2.provenance", version }`; v2-модуль читает schema 2 и мигрирует
    sidecar-запись в новую запись, не переписывая исходную.
  - Запись/чтение/миграция провенанса **не меняет** `state_hash`, `CheckpointId`,
    `ManifestV1`, набор `ObjectKind` и байты `.vgs`; экспорт `.vgs` не содержит
    sidecar-записей, путей, промптов и секретов (согласовано с threat-model §VIT-23).
  - Ссылки провенанса на checkpoint (`checkpoint_before`/`checkpoint_after` в
    `InterventionAppliedV1`) остаются валидными, если checkpoint закреплён; pin —
    метаданные каталога, не payload провенанса и не `state_hash`.
  - Новые типы интервенций/поля в v2 не переиспользуют постоянные ID
    `SimV2MessageKindV1 (0x0201/0x0202)`, `SimV2RequestType (0x3001..=0x3003)`,
    `ProvenanceKindV1 (1..=3)`, `SimV2ExtensionCode (1..=10)`; неизвестный
    message kind отклоняется как `UnknownMessageKind`, неизвестный request type —
    `UnknownMessageType`.
- **Канонический результат и инварианты:** golden-фикстуры
  `sim_v2_propose_inject_request.bin`, `sim_v2_approve_reply.bin`,
  `sim_v2_provenance_v1.bin` и все v1-фикстуры остаются байт-в-байт прежними;
  `state_hash` checkpoint-а до и после записи sidecar совпадает; миграция
  sidecar детерминирована и не удаляет старые записи (append-only/версионность).
- **Что проверяет тест:** v1-декодер на schema 2 → `UnsupportedMessageSchemaVersion`;
  отсутствие sidecar-полей в экспортированном `.vgs`; неизменность `state_hash`/
  `CheckpointId` после записи провенанса; golden-тесты `sim_v2_protocol.rs`;
  отказ на неизвестный message kind/request type и на переиспользование ID.

### MIG-V2-09 — Полнота схемы снапшота v2 (VIT-34)

- **Статус:** предложение v2; опирается на зафиксированные пробелы
  [ADR-0010](../adr/0010-distribution-ready-invariants.md) и
  [14-nexus-decisions.md](../14-nexus-decisions.md) §14.7.
- **Цель:** проверить, что v2-снимок сохраняет **всё** авторитетное состояние
  (включая `u64` возраст клетки, резервы/репликацию/таймеры/ссылки линий/RNG и
  согласованные поля связей), что миграция v1→v2 расширяет типы без потерь, а
  неполный захват завершается ошибкой, а не нулевыми значениями.
- **Источник:** v1 `CellPageV1`/`BondPageV1`/… schema 1 → v2 схема снимка
  `snapshot_schema_version=2` + `CellPageV2`/`BondPageV2` (имена условны);
  v2 → v2.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "source_snapshot_v1": {
      "snapshot_schema_version": 1,
      "cell_pages": [
        { "start_id": 0, "ids": [1], "age_ticks": 4294967295, "energy_q16_16": 50000 }
      ],
      "bond_pages": [
        { "ids": [1], "transport_state": [0], "pending_signals": [0] }
      ]
    },
    "target_snapshot_v2": {
      "snapshot_schema_version": 2,
      "cell_pages_v2": [
        {
          "ids": [1],
          "age_ticks_u64": 4294967296,
          "reserves_q16_16": "явные поля резервов",
          "replication_state": "явные таймеры/состояние",
          "lineage_ref": "lineage_id / ссылка",
          "rng_ref": "stream_id / состояние",
          "energy_q16_16": 50000
        }
      ],
      "bond_pages_v2": "поля согласованы с физической Bond; авторитетность зафиксирована",
      "incomplete_capture_case": {
        "missing_field": "replication_state",
        "expected": "отказ захвата, не 0/не пропуск"
      }
    }
  }
  ```
- **Ожидаемое поведение:**
  - v2 reader/writer сохраняет `age_ticks` как `u64` (или накопленный возраст)
    без усечения: значения `0`, `u32::MAX`, `u32::MAX + 1` и `u64::MAX`
    round-trip-ятся точно; миграция v1→v2 расширяет `u32` в `u64` без потерь.
  - Все перечисленные в ADR-0010/14 авторитетные поля имеют явное
    представительство в v2-схеме (или документированный вывод из других полей с
    проверкой инварианта); при захвате, если поле недоступно/не инициализировано,
    возвращается явная ошибка (предлагаемый код `SnapshotIncomplete` с именем
    поля), а не значение по умолчанию.
  - `BondPageV2` не содержит «фантомных» полей без источника или явно помечает
    их как авторитетные/производные; миграция v1→v2 либо переносит значения,
    либо отклоняет неоднозначный случай.
  - v1 reader на снимке с `snapshot_schema_version=2` —
    `UnsupportedSnapshotSchemaVersion(2)`; на обязательной секции schema 2 —
    `UnsupportedSchemaVersion`; v2 reader проверяет `StateRootHash` v2 по новому
    домену/каноническим ключам (OQ-10) и не смешивает его с v1 `state_hash`.
  - Малый v1-возраст не меняет поведение/байты v1-фикстур; v1 golden-фикстуры
    остаются нетронутыми.
- **Канонический результат и инварианты:** новый checkpoint с полным состоянием
  и новым `StateRootHash`/`state_hash`; стабильные ID клеток/связей/линий
  сохранены; масса/энергия и другие инварианты проверены после миграции; pins
  исходного checkpoint сохранены; повторная загрузка v2 даёт идентичное
  состояние и идентичный хеш; детерминизм кодирования при разном порядке
  вставки.
- **Что проверяет тест:** граничные значения `age_ticks` (`0`, `u32::MAX`,
  `u32::MAX + 1`, `u64::MAX`); отсутствие усечения; отказ `SnapshotIncomplete`
  при пропущенном поле; миграция v1→v2 и round-trip v2; точные ошибки v1 на
  версиях 2; тест domain separation/канонизации v2-корня; проверка, что
  `fixture_checkpoint.vgs` и v1-фикстуры не изменились.

### MIG-V2-10 — Контейнер `.vgs`, minor/major и каталог schema v2

- **Статус:** предложение v2; v1-факты — §2.1/§2.3.
- **Цель:** покрыть транспортный и каталожный уровни: v2 reader импортирует v1
  `.vgs`, v1 reader отвергает v2 `.vgs`, каталог v2 требует явной миграции, а
  `minor` не становится дырой в проверке flags/схем.
- **Источник:** `.vgs` major 1/minor 0 + каталог schema 1 → `.vgs` major 2
  (при изменении раскладки) / каталог schema 2 (предложение); смешанные чтения.
- **Вход (JSON-подобная фикстура):**
  ```json
  {
    "v1_vgs": "fixture_checkpoint.vgs (major=1, minor=0, flags=0)",
    "cases": [
      { "name": "v2_reader_reads_v1_vgs", "input": "fixture_checkpoint.vgs" },
      { "name": "v1_reader_reads_v2_major", "header": { "major": 2, "minor": 0, "flags": 0 } },
      { "name": "unknown_minor_known_flags", "header": { "major": 1, "minor": 1, "flags": 0 } },
      { "name": "unknown_minor_unknown_required_flag", "header": { "major": 1, "minor": 1, "flags": 1 } },
      { "name": "catalog_v2_with_v1_binary", "pragma_user_version": 2 }
    ]
  }
  ```
- **Ожидаемое поведение:**
  - v1 reader: v1 `.vgs` — OK; major 2 — `InvalidVgs("unsupported .vgs major
    version 2")`; flags != 0 — `InvalidVgs("unsupported .vgs flags 0x...")`.
  - v2 reader: читает и импортирует v1 `.vgs` без перезаписи head-ов (политики
    `ImportCollisionPolicy`/`ImportHeadPolicy` явные, коллизии —
    `ImportConflict`); читает `.vgs` v2; неизвестный major → отказ; неизвестный
    minor принимается только если `flags` и все обязательные `ObjectKind`/
    `schema_version` понятны, иначе явный отказ с перечислением неизвестных
    обязательных элементов. Это закрывает наблюдение §2.4 о том, что текущий
    `VgsHeader::decode` не проверяет minor.
  - Каталог: v1-бинарник на `PRAGMA user_version=2` отказывает
    `UnsupportedCatalogVersion(2)` и не изменяет файл; v2-миграция каталога
    выполняется явной транзакционной процедурой (WAL/`synchronous=FULL`, backup
    через SQLite backup API, без копирования только основного файла при WAL),
    идемпотентна и не теряет строки/пины/теги; после миграции старые checkpoint-ы
    остаются читаемыми, а v1-бинарник больше не открывает каталог.
- **Канонический результат и инварианты:** импорт v1 `.vgs` v2-читателем
  сохраняет исходные `CheckpointId`, `state_hash`, `roots`, объекты CAS и не
  меняет head-ы существующих веток без явного намерения; экспорт v2 `.vgs`
  содержит полное транзитивное замыкание объектов и не содержит sidecar/
  провенанса/путей/секретов; pins/теги сохраняются в каталоге; v1 golden `.vgs`
  байт-в-байт прежний.
- **Что проверяет тест:** матрица заголовков `.vgs` (major 2, minor 1 с
  известными/неизвестными flags); импорт v1 `.vgs` v2-читателем (17 объектов,
  тот же root id); отказ `UnsupportedCatalogVersion(2)` и отсутствие мутаций;
  успешная транзакционная миграция каталога с сохранением пинов/тегов;
  отсутствие sidecar в экспорте.

## 6. Сквозные инварианты и правила диагностики

1. **Атомарность и отсутствие побочных эффектов при отказе.** Неудачный
   load/verify/import/migration не меняет живой мир, каталог, CAS, head-ы веток и
   pins. Импорт `.vgs` валидируется в staging до одной транзакции каталога;
   экспорт пишет во временный файл-сосед и делает атомарный rename
   ([save-format-v1.md](../protocol/save-format-v1.md) §5.6).
2. **Оригиналы неприкосновенны.** Миграция и downgrade-попытка не мутируют
   исходные объекты CAS и исходный checkpoint; успешная миграция создаёт новый
   checkpoint (и, при продолжении, новую ветку/явное решение о head-е).
   Родительская ссылка историческая, состояние восстанавливается без цепочек
   дельт.
3. **Pins и метаданные.** Pin — свойство каталога, не манифеста и не
   `state_hash`; миграция/импорт/экспорт не теряют и не переносят pin молча.
   Pin защищает checkpoint от GC/retention; отказ операции не снимает защиту
   (`CheckpointProtected` не должен возникать из-за самой попытки миграции, а
   GC не должен удалять pinned-оригиналы после миграции).
4. **Каноничность.** После миграции payload'ы кодируются канонически
   (little-endian, фиксированные ширины, явные длины, сортировка map-подобных
   структур, отсутствие trailing bytes); round-trip v2→v2 байт-в-байт стабилен;
   порядок вставки не влияет на байты/хеш.
5. **Хеши не подменяются.** v1 `CheckpointId`/`state_hash`/`content_digest`
   остаются прежними для v1-объектов; v2 использует явные версии схемы и/или
   новый домен (`VGSTATE2`/`StateRootHash` v2 по отдельному ADR) и никогда не
   переинтерпретирует старый digest.
6. **Диагностика.** Ошибки версионной несовместимости — typed, с указанием
   уровня (`.vgs`, `.vgo`, manifest, section kind/schema, snapshot schema, ISA,
   catalog, sidecar), значения версии и, где применимо, kind/поля. В сообщениях
   и логах не должно быть абсолютных путей/секретов/содержимого промптов;
   недоверенные строки мира не интерпретируются как инструкции.
7. **Проверка после миграции.** Обязательны проверка канонического round-trip,
   инвариантов мира (масса/энергия/ID/ссылки/линии), `StateRootHash` v2 и
   детерминизма повторной миграции; для ISA/правил — явная проверка
   `ruleset_hash`/`engine_build_id`/`determinism_profile` и различение
   структурной/поведенческой совместимости.
8. **Неизменность v1.** Все существующие v1 golden-фикстуры и тесты должны
   оставаться зелёными без обновления байтов; добавление v2 не должно менять
   `VGO_MAGIC`, `V1_SCHEMA_VERSION`, `ObjectKind 1..=14`, v1 wire- и
   `ProvenanceRecordV1`-golden'ы.

## 7. Связь с карточками и будущей реализацией

- **VIT-23 (persistence P2–P4, импорт `.vgs`, миграции DTO).** Векторы
  `MIG-V2-00…10` задают приёмочные сценарии для будущего migration-слоя:
  DTO-миграции не входят в текущий крейт
  [`vitagene-persistence/README.md`](../../crates/vitagene-persistence/README.md);
  при реализации нужны явные команды миграции, staging/атомарность, сохранение
  pins/тегов, запрет downgrade и typed-диагностика. Threat-model §VIT-23 уже
  требует проверок бюджета импорта и негативных сценариев — эти векторы
  дополняют их версионными.
- **VIT-34 (`StateRootHash` v2 + полнота схемы снапшота).** Векторы
  `MIG-V2-05` (домен/канонизация) и `MIG-V2-09` (полнота `CellPage`/`BondPage`,
  `u64` возраст, отсутствующие авторитетные поля) фиксируют, что именно должно
  быть доказано тестами до принятия схемы `StateRootHash` v2. Сам OQ-10 (домены,
  канонические ключи, golden-векторы) остаётся предметом отдельного ADR; этот
  документ не проектирует его формулу.
- **VIT-54 (protocol DTO аналитики/линий).** Вектор `MIG-V2-07` (DAG/lineage) и
  `MIG-V2-06` (детекторы/поколения) задают требования к будущим DTO и
  миграциям, чтобы расширение аналитики/линий не ломало v1-фикстуры и
  `state_hash` без явной версии схемы.
- **VIT-18 / VIT-42 (внешние интервенции и провенанс).** Вектор `MIG-V2-08`
  фиксирует, что v2-провенанс остаётся sidecar и не попадает в checkpoint/
  `state_hash`/`.vgs`, а новые поля/коды версионируются отдельно от форматов
  сохранений.

Что должно появиться в будущей реализации (не создаётся этим документом):

- Расширение реестра версий и DTO (`VersionRegistry` / новые типы v2) с явными
  ветками чтения v1 и v2, а не флагами «попробовать оба формата».
- Явный API/CLI миграции: источник, ветка/head-политика, pin-политика, политика
  ISA/порогов, staging, проверка инвариантов, запись провенанса; dry-run.
- Golden-тесты v2 и негативные тесты для каждой строки матрицы §3, включая
  попытки downgrade, unknown major/minor, required/optional unknown kind,
  schema 0/2, catalog schema 2, `.vgs` major 2.

## 8. Реальные golden-фикстуры и опорные файлы

Существующие в репозитории фикстуры (не изменяются; перечислены как эталоны v1):

| Файл | Что фиксирует |
| --- | --- |
| [fixture_checkpoint.vgs](../../crates/vitagene-persistence/tests/fixtures/fixture_checkpoint.vgs) | Полный v1 `.vgs`-контейнер: один корневой манифест, 17 объектов, совпадает с `fixture_manifest_v1()` |
| [fixture_checkpoint.id](../../crates/vitagene-persistence/tests/fixtures/fixture_checkpoint.id) | `CheckpointId` этого контейнера |
| [world_config_v1.vgo](../../crates/vitagene-persistence/tests/fixtures/world_config_v1.vgo) | `.vgo`-объект `WorldConfig` schema 1 |
| [manifest_v1.bin](../../crates/vitagene-protocol/tests/fixtures/manifest_v1.bin) | Канонический payload `ManifestV1` |
| [cell_page_v1.bin](../../crates/vitagene-protocol/tests/fixtures/cell_page_v1.bin) | Канонический payload `CellPageV1` |
| [vgo_header_v1.bin](../../crates/vitagene-protocol/tests/fixtures/vgo_header_v1.bin) | 64-байтный заголовок `.vgo` v1 |
| [world_config_v1.bin](../../crates/vitagene-protocol/tests/fixtures/world_config_v1.bin) | Канонический payload `WorldConfigV1` |
| [rng_state_v1.bin](../../crates/vitagene-protocol/tests/fixtures/rng_state_v1.bin) | Канонический payload `RngStateV1` |
| [scheduler_state_v1.bin](../../crates/vitagene-protocol/tests/fixtures/scheduler_state_v1.bin) | Канонический payload `SchedulerStateV1` |
| [sim_frame_v1.bin](../../crates/vitagene-protocol/tests/fixtures/sim_frame_v1.bin), [sim_reply_restore_v1.bin](../../crates/vitagene-protocol/tests/fixtures/sim_reply_restore_v1.bin), [sim_request_step_v1.bin](../../crates/vitagene-protocol/tests/fixtures/sim_request_step_v1.bin) | Wire v1 golden-фикстуры |
| [sim_v2_propose_inject_request.bin](../../crates/vitagene-protocol/tests/fixtures/sim_v2_propose_inject_request.bin), [sim_v2_approve_reply.bin](../../crates/vitagene-protocol/tests/fixtures/sim_v2_approve_reply.bin), [sim_v2_provenance_v1.bin](../../crates/vitagene-protocol/tests/fixtures/sim_v2_provenance_v1.bin) | Wire/provenance v2-extension golden-фикстуры (не checkpoint/`ObjectKind`) |

Опорные тесты и код: [`golden_fixtures.rs`](../../crates/vitagene-persistence/tests/golden_fixtures.rs),
[`golden_and_fuzz.rs`](../../crates/vitagene-protocol/tests/golden_and_fuzz.rs),
[`sim_v2_protocol.rs`](../../crates/vitagene-protocol/tests/sim_v2_protocol.rs),
[`vitagene-persistence/README.md`](../../crates/vitagene-persistence/README.md),
[`vitagene-protocol/README.md`](../../crates/vitagene-protocol/README.md).

Предлагаемые будущие фикстуры (описаны здесь, файлы **не созданы**): v2-варианты
`cell_page_v2.bin`, `manifest_v2.bin`, `vgs_v2_large_age.vgs`,
`provenance_v2_sidecar.bin` и негативные варианты (`vgs_major2.bin`,
`vgo_envelope2.bin`, `manifest_snapshot_v2.bin`, `catalog_user_version_2.sqlite`).

## 9. Ограничения документа

- Документ не является ADR и не выбирает окончательные имена типов, номера новых
  ID, формулу `StateRootHash` v2 или конкретную политику `GenerationThresholdPolicy`;
  это проект проверяемых требований для VIT-23/VIT-34/VIT-54 и их будущих ADR.
- Утверждения о текущем v1 основаны на чтении кода и документации рабочего дерева
  на 2026-12-19; часть соседних изменений других агентов могла быть в рабочем
  дереве, поэтому при реализации нужно сверить актуальные `registry.rs`,
  `manifest.rs`, `snapshot.rs`, `vgo.rs`, `vgs.rs`, `repository.rs` и golden-тесты.
- Векторы не запускают симуляцию и не проверяют биологическую/эволюционную
  эквивалентность после миграции; поведенческая совместимость требует отдельных
  replay/детерминизм-тестов (см. [parallel-determinism-design.md](parallel-determinism-design.md)
  и [08-roadmap-and-quality.md](../08-roadmap-and-quality.md)).
- Двоичные форматы описаны на уровне полей и ожидаемых свойств, а не новых
  байтовых эталонов; создание v2-фикстур — задача будущей реализации и
  соответствующего обновления тестового набора.

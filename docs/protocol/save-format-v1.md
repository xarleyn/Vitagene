# Формат сохранения v1: `.vgo` и `.vgs`

Нормативная спецификация бинарных форматов персистентности Vitagene v1. Общая
архитектура, retention, триггеры и план реализации — в
[persistence-spec.md](../persistence-spec.md); решение — в
[ADR-0005](../adr/0005-persistence-cas-and-vgs.md).

Все многобайтовые целые — **little-endian**. Все смещения и длины проверяются
checked-арифметикой. Любое нарушение формата — типизированная ошибка без паники,
OOB-чтения и неограниченных аллокаций.

## 1. Каноническое кодирование

- Скаляры — фиксированной ширины (`u8/i8/u16/i16/u32/i32/u64/i64`); `usize` и
  размеры указателей запрещены.
- Массивы — с префиксом длины (`u32`/`u64` согласно схеме) и лимитом в схеме.
- Порядок элементов в плотных массивах — по стабильному ID (возрастание);
  ассоциативные структуры сериализуются отсортированными по ключу.
- Строки — UTF-8 с префиксом длины; нормализация не выполняется, если не задана
  схемой.
- Float — биты IEEE-754 (`f32`/`f64`), non-finite значения запрещены, если схема
  явно не разрешает; signed zero сохраняется.
- Отсутствие неявного padding: поля пишутся последовательно согласно схеме.
- Неизвестные опциональные секции пропускаются; неизвестные обязательные —
  ошибка загрузки.
- Канонические байты — единственный вход для content hash.

## 2. Конверт объекта `.vgo`

### 2.1. Заголовок (64 байта)

| Смещение | Размер | Тип | Поле | Значение v1 |
| --- | --- | --- | --- | --- |
| 0 | 4 | `[u8; 4]` | `magic` | `VGO1` (`56 47 4F 31`) |
| 4 | 2 | `u16` | `envelope_version` | `1` |
| 6 | 1 | `u8` | `codec` | `1` = Zstd |
| 7 | 1 | `u8` | `flags` | `0` в v1; неизвестные биты → ошибка |
| 8 | 2 | `u16` | `object_kind` | см. реестр kinds |
| 10 | 2 | `u16` | `schema_version` | версия схемы для kind |
| 12 | 4 | `u32` | `reserved` | `0` |
| 16 | 8 | `u64` | `uncompressed_length` | длина канонического payload |
| 24 | 8 | `u64` | `compressed_length` | длина Zstd-фрейма |
| 32 | 32 | `[u8; 32]` | `content_digest` | BLAKE3 канонического preimage |

Итого: `4+2+1+1+2+2+4+8+8+32 = 64` байта.

Сразу за заголовком следуют ровно `compressed_length` байт — один Zstd-фрейм
(не поток из нескольких фреймов, если иное не разрешено будущей версией конверта).

### 2.2. Content digest

```text
preimage = b"VGO1"
        || kind_le_u16
        || schema_le_u16
        || canonical_payload
digest   = BLAKE3(preimage)
```

Правила:

- Уровень и параметры Zstd-сжатия **не входят** в digest и идентичность объекта.
- `digest` — целостность и content identity, не аутентификация (MAC/подписи не
  предусмотрены в v1; при необходимости добавляются отдельным полем/флагом).
- При чтении проверять: `magic`, `envelope_version`, `codec`, `flags`,
  `reserved == 0`, границы файла, `compressed_length` и отсутствие trailing bytes,
  декодирование Zstd ровно в `uncompressed_length` байт, затем digest.
- Ограничения по умолчанию: Zstd window ≤ 64 MiB, raw size объекта ≤ 64 MiB
  (лимиты настраиваемые, но всегда явные).

## 3. Реестр типов объектов

ID резервируются навсегда; переиспользование запрещено. Новый kind требует
обновления реестра и тестов совместимости.

| ID | Kind | Назначение | Логический ключ |
| --- | --- | --- | --- |
| 1 | `Manifest` | Манифест checkpoint-а | digest манифеста = CheckpointId |
| 2 | `WorldConfig` | Конфигурация мира, версии правил | `world_id` |
| 3 | `CellPage` | Страница клеток | диапазон стабильных `CellId` (стартово 4096) |
| 4 | `VmPage` | Страница состояний VM | тот же диапазон ID, что и CellPage |
| 5 | `BondPage` | Страница связей | стабильный `BondId` или канонический ключ концов |
| 6 | `FieldTile` | Тайл поля | `(field_id, layer, chunk_x, chunk_y)`; 64×64 |
| 7 | `Genome` | Канонический геном | digest генома; уникален для `(genome, ISA)` |
| 8 | `RngState` | Состояние PRNG-потоков | `stream_id`/ключ потока |
| 9 | `SchedulerState` | Состояние планировщика | одна/несколько секций по схеме |
| 10 | `LineageSegment` | Запечатанный сегмент DAG | `segment_id` |
| 11 | `JournalSegment` | Запечатанный сегмент журнала | `segment_id` |
| 12 | `AnalyticsSegment` | Агрегаты аналитики | `segment_id` |
| 13 | `PhysicsState` | Персистентное состояние физики | `world_id`/секция |
| 14 | `EvolutionState` | Milestone-детекторы, high-water marks | `branch_id`/секция |

Закрытые для v1: `1..=14`. Диапазоны `>= 15` зарезервированы; неизвестный
обязательный kind в манифесте → ошибка.

## 4. Манифест checkpoint-а (kind 1)

Payload манифеста содержит как минимум:

- `world_id`, `branch_id`, `tick`, `sim_time`;
- `reasons: Vec<CheckpointReason>` (manual, autosave, generation, milestone, fork, …);
- `parent_checkpoint_id: Option<CheckpointId>` — историческая ссылка, **не**
  участвует в реконструкции;
- `engine_build_id`, `ruleset_hash`, `isa_version`, `snapshot_schema_version`,
  `determinism_profile`;
- `generation_metrics` (медиана/p95/max глубины, high-water marks);
- `journal_cursor`;
- `state_hash` — хеш канонического авторитетного состояния;
- отсортированный по `(kind, logical_key)` список дескрипторов секций:
  `(kind: u16, schema_version: u16, logical_key: bytes, object_digest: [u8;32],
  required: bool)`.

`CheckpointId = digest манифеста`. Метаданные каталога (создано, имя, pin, теги)
в манифест и `state_hash` не входят.

Манифест описывает **полное** логическое состояние; восстановление не требует
чтения родительских checkpoint-ов или цепочек дельт.

## 5. Раскладка `.vgs` (portable container)

### 5.1. Заголовок файла (32 байта)

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 8 | magic `VITASAVE` |
| 8 | 2 | `major: u16` = 1 |
| 10 | 2 | `minor: u16` = 0 |
| 12 | 4 | `flags: u32` = 0 в v1 |
| 16 | 16 | reserved, нули |

### 5.2. Записи объектов

Сразу после заголовка идут полные конверты `.vgo` (заголовок 64 байта + Zstd
фрейм). Каждый объект встречается **ровно один раз**. Пути и имена файлов внутри
контейнера отсутствуют.

### 5.3. Индекс (`VGIX`)

Расположен в конце файла перед footer:

| Поле | Размер | Примечание |
| --- | --- | --- |
| magic | 4 | `VGIX` |
| `version` | 2 | `1` |
| `reserved` | 2 | `0` |
| `root_count` | 4 | число корневых манифестов |
| `entry_count` | 4 | число записей индекса |
| `root_digests` | `root_count × 32` | digest-ы корневых манифестов |
| `entries` | `entry_count × 48` | отсортированы по `digest`: `digest[32]`, `offset u64`, `record_length u64` |

`offset` отсчитывается от начала файла и указывает на начало `.vgo`-конверта;
`record_length` включает 64-байтовый заголовок и сжатые данные.

### 5.4. Footer (64 байта)

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 8 | magic `VGSEND01` |
| 8 | 8 | `index_offset: u64` |
| 16 | 8 | `index_length: u64` |
| 24 | 8 | `total_file_length: u64` |
| 32 | 32 | BLAKE3 digest байтов индекса |

Индекс и footer **не сжимаются**.

### 5.5. Валидация `.vgs`

При импорте/чтении обязательно:

1. Проверить размер файла (≥ 32 + 64), magic-и, версии, flags и reserved.
2. Прочитать footer с конца; проверить `VGSEND01`, `total_file_length == размер
   файла`, `index_offset + index_length + 64 == total_file_length` (checked).
3. Проверить BLAKE3 индекса.
4. Разобрать индекс: magic `VGIX`, version, counts в пределах лимитов,
   `root_count > 0`, `root_digests` и записи не выходят за границы индекса.
5. Проверить, что записи отсортированы по digest, без дублей; offset-ы и длины
   записей не пересекаются, лежат после заголовка и до индекса.
6. **Preflight до материализации (VIT-94):** прочитать только 64-байтные
   `.vgo`-заголовки каждой записи, проверить их длины/digest/limits и сумму
   заявленных `uncompressed_length` против `max_total_decompressed_bytes`, а
   также wall-clock бюджет `max_validation_millis`. При превышении — типизированный
   `SizeLimitExceeded` до декомпрессии и выделения payload-буферов.
7. Прочитать каждый `.vgo`, проверить его digest, совпадение с индексом и с
   `entries[].digest`.
8. Проверить, что все корневые манифесты присутствуют, а все объекты,
   достижимые из них транзитивно по дескрипторам секций и ссылкам, содержатся в
   контейнере (полное замыкание).
9. Отклонять: усечённый footer, перекрывающиеся диапазоны, отсутствующие
   зависимости, дубли digest-ов, объекты сверх лимитов raw/Zstd/суммарного
   decompressed объёма, неизвестные обязательные секции/kinds, неподдерживаемый
   major.

Лимиты по умолчанию (настраиваемые, `VgsLimits::default()`): raw size объекта
≤ 64 MiB, Zstd window ≤ 64 MiB, `entry_count` ≤ 65 536, `root_count` ≤ 1024,
суммарный decompressed объём ≤ 512 MiB, контейнер ≤ 512 MiB, время валидации
≤ 10 s. Для недоверенного импорта доступен более строгий профиль
`VgsLimits::untrusted_import()` (128 MiB / 16 384 entries / 5 s).

### 5.6. Атомарность

- Экспорт: писать во временный файл-сосед, сделать sync, затем атомарный rename.
- Импорт: распаковывать/валидировать в staging до одной транзакции каталога;
  сохранять исходные ID; коллизии разрешать явно; head-ы существующих веток не
  перезаписывать без явного намерения.

## 6. Обязательные golden-фикстуры и тесты

В `tests/` (или `crates/vitagene-persistence/tests/fixtures/`) хранить
бинарные эталоны для:

- минимального мира, клеток, VM, связей, тайла поля, генома, RNG-состояния;
- манифеста и checkpoint-а с несколькими секциями;
- валидного `.vgs` с одним и несколькими корнями;
- повреждённых вариантов: плохой magic, неверная длина, trailing bytes, битый
  Zstd-фрейм, несовпадение digest, перекрывающиеся offset-ы, усечённый footer,
  отсутствующий объект, дубли digest, неизвестный required kind/flag,
  decompression bomb, превышение лимитов.

Тесты должны проверять детерминированность кодирования (независимость от порядка
вставки в ассоциативные структуры) и отсутствие паник/OOB на произвольных байтах
(фаззинг).

## 7. Версионирование

- `envelope_version` (`.vgo`), `schema_version` (на секцию), `major/minor`
  (`.vgs`) и `isa_version` версионируются независимо.
- v1 читается всегда; будущие версии добавляют явные миграции DTO → новый
  checkpoint с сохранением оригинала.
- Значения kind/opcode/flag не переиспользуются.
- Неизвестный major `.vgs` → отказ; неизвестный minor принимается только при
  понятных обязательных flags и схемах.

### Аддитивная v2 snapshot-схема (VIT-53)

В [правилах 7](../adr/0042-living-membrane.md) секция планировщика
сохраняет локальные следы удара и разрыва. Перед числом укреплений
в боевом состоянии вставляется `TIS1` и положительное число записей
`u32` в пределах лимита очередей. Записи по 32 байта строго упорядочены
по `cell_id` и содержат `cell_id:u64, impact_until:u64, gap_until:u64,
x:i32, y:i32`. Координаты в Q16.16. Отсутствие следа обозначено нулевым
сроком, без разрыва координаты нулевые. Если следов нет, весь блок опущен.
В правилах 1–6 байты прежние. При восстановлении проверяются владелец,
сроки и координаты. Следы участвуют в хеше симуляции.

- `ObjectKind 1..=14` и оболочка `.vgo` `VGO1` сохраняются. Логические секции
  снимка v2 имеют те же номера и `schema_version = 2` (начало `u16=2`,
  канонический little-endian без padding/usize) и `ManifestV1` с
  `snapshot_schema_version = 2`. Байты v1-манифеста и v1-секций не изменились;
  v1-лоадеры явно отвергают v2-снимки, а строгий `VersionRegistry::V1` остаётся
  v1-only (`VersionRegistry::V2` добавляет v2-секции).
- `.vgs` v1 (`major/minor`) остаётся v1-only контейнером и явно отвергает v2
  checkpoints.

### Аддитивные расширения v2 (VIT-111)

- `WorldConfigV2.offspring.fidelity_cost_per_full_raw: Option<i64>`: `None` —
  legacy default, байты конфига не меняются; `Some` кодируется extension v6
  (флаги существующих опциональных секций + значение; отрицательное значение
  отвергается).
- `SchedulerStateV2.mutation: Option<SchedulerMutationV2>`: `None` — байты не
  меняются; `Some` (extension v5) хранит `mutation_kind_counts[9]`,
  `crossover_mutations`, `fidelity_energy_spent_raw`.
- Секция `Genome` по-прежнему хранит канонические байты VGEN как opaque bytes;
  VGEN v2 (`format_version = 2` + блок `MUT1`) сохраняется и проверяется
  `GenomeStore`/`Genome::decode`. Контейнер `.vgs`/`.vgo` и schema_version 2 не
  меняются; v1 golden-фикстуры и байты читаются без изменений.
- v1→v2 миграция снимков переносит байты геномов без изменений; явная
  миграция отдельного VGEN v1→v2 — `Genome::migrate_v1_to_v2`.

### Аддитивные расширения v2 (VIT-112)

- `WorldConfigV2.conjugation: Option<ConjugationConfigV2>` (`enabled: bool`,
  `crossover_cost_raw: i32 >= 0`): `None` — disabled legacy default, байты не
  меняются; `Some` кодируется extension v7 (флаги опциональных секций,
  fidelity cost coefficient и блок конъюгации). Отрицательная стоимость
  отвергается.
- `SchedulerStateV2.conjugation: Option<SchedulerConjugationV2>` (`None` —
  байты не меняются): хранит `conjugation_crossovers: u64` и
  `conjugation_energy_spent_raw: i64 >= 0`; `Some` кодируется extension v6.
- `LineageStateV2` уже канонически хранит `event_id`, `parent_genome_ids`,
  типизированные `edges` и допускает повторные `genome_id` с различными
  `event_id` (строгий порядок по `event_id`); отдельного изменения схемы
  секции не требуется. `state_hash` покрывает повторные события и
  Crossover-рёбра additive-блоком `0x4c`, конфигурацию/счётчики конъюгации —
  блоком `0x58`, не меняя legacy-потоки.
- `.vgs`/`.vgo` конверты, `schema_version = 2` и golden-фикстуры не меняются;
  v1/v2 legacy payload-ы декодируются прежними ветками extension v1–v6/v1–v5.

### Аддитивные расширения v2 (VIT-110)

- `WorldConfigV2.differentiation: Option<DifferentiationConfigV2>` (`None` —
  legacy default): хранит `epigenome_inheritance: u8` (`0 Reset`, `1
  Symmetric`, `2 Asymmetric`), `oriented_division: bool`,
  `inheritance_cost_per_mark_raw: i32 >= 0`, доли
  `division_energy_child_share_q16`/`division_matter_child_share_q16` в
  `0..=65536`. `Some` кодируется extension v8 (флаги существующих
  опциональных секций, fidelity cost, optional conjugation и блок
  дифференцировки), при `None` байты прежних веток v1–v7 не меняются.
- `SchedulerStateV2.differentiation: Option<SchedulerDifferentiationV2>`
  (`None` — байты не меняются): хранит `epigenome_inheritance_events: u64`,
  `epigenome_inheritance_marks: u64`,
  `epigenome_inheritance_energy_spent_raw: i64 >= 0`, `oriented_divisions: u64`;
  `Some` кодируется extension v7 (флаги combat/surface/transmission/abiotic/
  mutation/conjugation и блок дифференцировки). В `state_hash` конфигурация и
  счётчики входят доменным блоком `0x44` только при не-default конфигурации
  или ненулевых счётчиках.
- Полярность/ось уже хранится в `SchedulerStateV2.headings` (Q16.16 обороты) и
  наследуется дочерью; маски дочерей лежат в `VmStateV2.epigenome`; per-cell
  схема `CellPageV2`/`VmPageV2` не меняется. `schema_version = 2` и golden
  фикстуры без новых полей читаются без изменений.

### Аддитивные расширения v2 (VIT-87 / VIT-88-VIT-89)

- `WorldConfigV2.phenotype: Option<PhenotypeMechanicsConfigV2>` (`None` —
  legacy default): хранит поля стенки (`version`, `envelope_full_mass_q_raw`,
  `envelope_build_rate_q16`, `envelope_build_energy_per_full_raw`,
  `envelope_maint_linear_raw`, `envelope_maint_quadratic_raw`,
  `envelope_decay_rate_q16`, `envelope_protect_k_q16`,
  `envelope_diffusion_penalty_k_q16`) и VIT-89 пигментные/фото-коэффициенты
  (`pigment_{warm,cool,dark}_maint_raw`, `pigment_warm_antenna_gain_q16`,
  `pigment_dark_shade_q16`, `pigment_{dark,cool}_protect_k_q16`,
  `photo_safe_threshold_q16`, `photo_damage_per_excess_raw`). Только поля
  стенки отличаются от defaults → extension v9 (байты прежних v1–v8 не
  меняются); любой пигментный/фото-коэффициент отличается → extension v10 с
  теми же флагами/секциями и дописывает новые поля после старых. Отрицательные
  стоимости/урон, `K <= 0`, порог вне `[0, 1]` отвергаются.
- `SchedulerStateV2.phenotype: Option<SchedulerPhenotypeV2>` (`None` — байты не
  меняются): счётчики стенки (`envelope_*`), VIT-89 счётчики
  (`pigment_maint_paid_raw`, `pigment_maint_unpaid_ticks`,
  `photodamage_applied_raw`, `toxin_damage_applied_raw`, `puncture_attempts`,
  `puncture_damage_applied_raw`, `digest_damage_applied_raw`) и отсортированный
  `cells: Vec<CellEnvelopeStateV2>` (`cell_id`, `envelope_q16`,
  `envelope_integrity_q16`, `phenotype_maintained`; Q16.16 в `[0, 1]`). Без
  VIT-89 счётчиков используется прежний layout v9/v10; при любом ненулевом
  VIT-89 счётчике — extension v11 (флаги и секции interleaved как в v10,
  расширенный phenotype и опциональный careers). Старые v9/v10 payload-ы
  декодируются с нулевыми VIT-89 счётчиками.
- `state_hash`: блок `0x50` (`vitagene-phenotype-v1`) для стенки и
  дополнительный `0x51` (`vitagene-phenotype-v2`) для VIT-89 коэффициентов и
  счётчиков; `0x51` добавляется только при не-default пигментном конфиге или
  новых ненулевых счётчиках, поэтому neutral/legacy потоки не меняются.
  `PhenotypeMechanicsConfig` входит в `ruleset_hash` через канонический
  `WorldConfigV2`. Ставки урона/цен VIT-107 остаются в `CombatConfig` и уже
  покрыты его extension/`ruleset_hash`.
- `schema_version = 2`, `.vgo`/`.vgs` конверты и v1/v2 golden-фикстуры не
  меняются; миграция v1→v2 оставляет `phenotype: None` и получает нейтральные
  дефолты при чтении.

### Аддитивные расширения v2 (VIT-157, ADR-0026)

- `WorldConfigV2.kin: Option<KinRecognitionConfigV2>` (`None` — legacy
  defaults: `relatedness_threshold_q16 = 32768`, `mutation_probability_ppm =
  5000`): хранит `relatedness_threshold_q16: i32` в `0..=65536` и
  `mutation_probability_ppm: u32` в `0..=1_000_000`. `Some` кодируется
  extension **v11**: маркер `11`, флаги/секции всех существующих опциональных
  секций в каноническом порядке v10 (5 флагов signaling/combat/surface/
  transmission/abiotic + payloads, затем флаги/секции offspring fidelity,
  conjugation, differentiation, `phenotype_kind` `0/1/2` = отсутствует/v9/v10
  extended + payload), затем флаг `kin` и секция. При `None` байты v1..v10 не
  меняются; v1..v10 payload-ы декодируются с дефолтами `32768`/`5000`.
- `state_hash`: при не-дефолтном пороге эмитится блок `0x4b` (уже в VIT-156),
  при не-дефолтной вероятности — блок `0x59` (`u32` ppm). Оба блока
  аддитивны и отсутствуют при дефолтах; `KIN1` хранится в `noncoding` генома
  и уже покрыт каноническими байтами генома/`StateRootHash v2`.
- `SchedulerStateV2` не меняется (авторитетного kin-состояния/счётчиков нет;
  `KIN1` пересчитывается из восстановленных геномов).

### Миграция v1→v2 и переносимый `.vgs` v2 (VIT-103)

- `WorldRepository::load_checkpoint_unified` выбирает схему строго по
  `ManifestV1.snapshot_schema_version` (`LoadedSnapshot::V1/V2`); неизвестная
  будущая версия отвергается `UnsupportedSnapshotSchemaVersion` до чтения секций.
- Явная lossless-миграция `migrate_v1_to_v2` / `WorldRepository::migrate_v1_to_v2`:
  dry-run, CAS staging + одна catalog-транзакция, новая ветка с parent-link,
  pin/tag policy только на новом checkpoint, provenance sidecar, canonical
  roundtrip и сверка `state_hash`; невыполнимость — typed `LosslessImpossible`,
  повтор идемпотентен, исходный checkpoint/pins/tags/ветка не меняются.
- Понижение v2→v1 запрещено (`DowngradeNotSupported`) без мутаций; v1-reader
  отвергает v2.
- `.vgs` major `2` (`VGIX` v2): сохраняет checkpoint id, манифест, journal
  segments и branch metadata; roots могут быть v1 или v2 по манифесту; v1
  golden-фикстуры и байты не меняются. Неизвестный major отвергается; неизвестный
  minor принимается только при `flags == 0` и понятных схемах; любой ненулевой
  required flag отвергается.

### Совместимость с viewport capture (VIT-101)

Кадры вьюпорта (`SimFrameV1` Full и проектный v2
[sim-protocol-v2-viewport.md](sim-protocol-v2-viewport.md)), лимиты bounded
capture и `FrameGap` — производные/неавторитетные данные: они не входят в
`WorldSnapshot`/`ManifestV1`/`ObjectKind`, не сохраняются в `.vgo`/`.vgs` и не
меняют `state_hash`. Формат сохранений v1/v2 и golden-байты не затрагиваются;
измерения 100k snapshot/persistence churn — в
[research/scalability-100k-1m-path.md](../research/scalability-100k-1m-path.md)
(§5).

### Аддитивное расширение v2 (VIT-34, ADR-0022)

- `SchedulerStateV2.long_state: Option<SchedulerLongStateV2>` — additive
  extension v12; при `None` байты v1..v11 не меняются. Layout v12: маркер
  `u8 = 12`, затем те же флаги/секции `combat`, `surface`, `transmission`,
  `abiotic`, `mutation`, `conjugation`, `differentiation`, `action_state`,
  `phenotype` (с явным флагом extended-layout), `careers`, затем
  `external_matter_input_raw: i64`,
  `vm_instructions_u128: u128 LE`, `count u32 + [cell_id u64, instructions u128]`
  (строго по `cell_id`). Legacy-захват `Simulation::to_snapshot_v2` оставлен
  байт-идентичным (`long_state = None`); новый `to_snapshot_v2_complete`
  пишет v12 только при значениях, отличных от начальных. Полный захват
  используется по умолчанию в хосте и CLI. При наличии v12 новая точка
  имеет другой идентификатор. Уже выпущенные архивы и их идентификаторы
  сохраняются. Для записи в старом формате служит профиль CLI
  [`legacy-v11`](../../apps/headless/README.md). Старые версии отклоняют
  расширение 12 типизированной ошибкой, новая версия читает v1..v12.
- Привязка генезиса `genesis_binding_v1` хранится во внешних JSONL и JSON.
  При загрузке двоичного снимка привязка вычисляется по конфигурации,
  первому интернированному геному и записи генезиса. Формула приведена
  в [спецификации сохранений](../persistence-spec.md).
- `StateRootHash` v2 — новый отдельный домен
  `vitagene-state-root-v2` (`algorithm_version = 2`,
  `.../leaf`, `.../collection`), не меняющий `VGSTATE1`, `ManifestV1`,
  `state_hash`, `CheckpointId` и `.vgo`/`.vgs` v1/v2. Корень считается API
  `vitagene_protocol::state_root_v2` по логическим коллекциям (полный состав,
  ключи, слои полей и правила — в [ADR-0022](../adr/0022-state-root-hash-v2-and-authoritative-schema.md));
  `chunk_size`, `sim_state_hash`, derived surface markers и replay/journal в
  корень не входят. `schema_version` каждой коллекции равен 1.
- Миграция v1→v2 без изменений остаётся lossless-only (`age u32→u64`,
  отклонение phantom-полей); старые v2-снимки без v12 читаются с
  документированными defaults (external matter fallback из replay, global
  `u128` из legacy `u64`, пустые scoped-счётчики). Golden-векторы
  `SRH2-00..08`: `crates/vitagene-protocol/tests/fixtures/state_root_v2_vectors.json`.

### Круговорот газов в конфигурации мира v2 (VIT-217)

Для правил 4–6 обязателен байт версии расширения 12 в `WorldConfigV2`.
Правила 5 и 6 включают [окисление токсина на свету](../adr/0037-sunlit-refuge.md).
Его скорость задаётся номером правил, дополнительных полей в снимке нет.
Правила 6 также включают [сезоны и жеребьёвку](../adr/0038-tidal-archipelago.md).
Для продолжения достаточно сохранённых полей, конфигурации, такта и
идентификаторов клеток. На загрузке свет и начальные пятна заново не рисуются.
Домен хеша симуляции — `vitagene-sim-state-v6`. Летопись и отчёт о выбросах
не управляют будущим и в хеш не входят.

[Правила 8](../adr/0046-living-straits.md) используют домен
`vitagene-sim-state-v8` и обязательную газовую конфигурацию. Текущие
векторы течения и оба буфера питания входят в поля снимка. Контур
рифов полностью задаётся номером правил и размерами сетки. Загрузка
отклоняет центр клетки внутри рифа. Программа навигации сохраняет курс
в штатной памяти GeneVM. Контейнер и схема разделов не изменились.
У секции планировщика своя нумерация версий. После номера следует
прежняя последовательность расширения 11 вплоть до флага родства и
необязательной записи параметров родства. Далее обязательно идут два
описания пятен в порядке O₂, CO₂. Каждое начинается с одного байта
присутствия. За нулём нет данных. За единицей следуют `seed:u64`,
`count:u32`, `radius:u32`, `inside_raw:i32`, `outside_raw:i32` в обычном
порядке байтов формата. Разрешены 1–64 пятна на газ, радиус от 1 до
2³¹−1 и неотрицательные уровни. Равномерное заполнение представлено
нулевым флагом и уровнем из раздела абиотики.

Отсутствующее обязательное поле, иной флаг и несовпадение профиля с
версией правил прерывают загрузку. Старый читатель отклоняет расширение.
Правила 1–3 записываются в прежнем виде. Скорости обмена хранятся в
разделе химии, оба буфера газов в полях. Восстановление проверяет оба
буфера на отрицательные значения. Пятна используются только в генезисе.
Промежуток наблюдения после восстановления начинается с текущего тика.
Вычисленная статистика отсутствует в журнале и хеше. См. [ADR-0034](../adr/0034-breathing-lagoon.md).

### Страницы в снимках v2 (VIT-209)

[ADR-0033](../adr/0033-paged-checkpoint-sections.md) вводит обязательные
страницы схемы 3 только для видов 6, 9 и 14. Манифест по-прежнему имеет
`snapshot_schema_version = 2`. До 67 108 864 байт включительно секция остаётся
цельной со старым пустым ключом, кроме расширения 13. Сверх границы данные
секции делятся без дополнения на фрагменты по 4 194 304 байта. Предельная
длина одной такой секции 268 435 456 байт. Сжатие следует за разбиением.

| Смещение | Тип | Значение |
| --- | --- | --- |
| 0 | `u16` | 3 |
| 2 | `u64` | Длина всей исходной секции вместе с её версией 2 |
| 10 | `u32` | Индекс с нуля, совпадает с четырьмя байтами ключа |
| 14 | байты | Фрагмент секции, на последней странице точный остаток |

Все числа записаны младшим байтом вперёд. Внешний отпечаток объекта учитывает
вид, схему 3 и все байты таблицы. Дескрипторы обязательны и идут подряд
с нуля. Длина одинакова на всех страницах. Число страниц равно длине,
делённой на 4 194 304 с округлением вверх. Смесь схем 2 и 3 внутри одного
вида запрещена. После сборки проверяется весь исходный поток, в том числе
записи, пересекающие границы страниц.

Расширение 12 планировщика допускает до 1 048 576 счётчиков. При большем
числе пар обязателен маркер 13 с тем же порядком полей и пределом 8 388 608.
Он допустим только внутри страниц, даже если исходный поток короче 64 МиБ.
Номера клеток строго возрастают по всей истории. Потеря страницы или
незнакомая обязательная версия прерывает загрузку.

Старый снимок, записанный при повышенном лимите одного объекта, проверяется
в исходном размещении. Для чтения из локального хранилища и проверки его
целостности по умолчанию допускаются цельные секции схемы 2 видов 6, 9 и 14
до 256 МиБ. Явные ограничения хранилища имеют приоритет. Запись новых
объектов и обмен через VGS сохраняют пределы из §2 и §5. Для экспорта
старого снимка со слишком большой секцией нужно повторно сохранить мир.
`VGSTATE1` связывает физические дескрипторы.
`StateRootHash` v2 по-прежнему описывает логическое состояние.

## 8. Внешние ссылки

- [persistence-spec.md](../persistence-spec.md) — архитектура, retention, GC,
  restore, план P0–P4.
- [ADR-0005](../adr/0005-persistence-cas-and-vgs.md) — принятое решение.
- [02-architecture.md](../02-architecture.md) — место persistence в системе.
- [ADR-0020](../adr/0020-100k-viewport-capture-and-gpu-field-compute.md) — bounded capture и viewport v2 (не персистентность).

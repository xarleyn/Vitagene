# vitagene-protocol

**Слой:** L0 · **Статус:** реализовано (P0 + базовый P1, golden/fuzz-тесты)

Версионируемые контракты обмена между ядром, UI, CLI и внешним сервером.

## Ответственность

- DTO `SimCommand`, `SimQuery`, `SimEvent`, `SimFrame`, snapshot DTO и метаданных checkpoint-ов.
- Реестр типов/версий и каноническое кодирование (little-endian, стабильный порядок).
- Конверт `.vgo` и wire-схемы v1 (совместно с `vitagene-persistence`).
- Аддитивная v2 snapshot-схема (`snapshot_v2`), явная lossless-only миграция
  DTO v1→v2 с `MigrationError::LosslessImpossible` и разделением
  структурной/поведенческой совместимости (`migration_v2`).
- Аддитивные расширения v2 для VIT-87 (функциональная стенка, ADR-0013):
  `PhenotypeMechanicsConfigV2` в `WorldConfigV2` (extension v9; только при
  не-default конфиге) и `SchedulerPhenotypeV2` в `SchedulerStateV2`
  (extension v9: счётчики стенки и `CellEnvelopeStateV2` для клеток с
  отличием от `(0, Q, false)`). При отсутствии расширения payload-байты и
  `state_hash` v1/v2 golden-фикстур не меняются; default-миры без `PHN1`
  сохраняют прежние байты снимков. Для будущего `StateRootHash v2` конфиг
  фенотипа, поля стенки клеток и счётчики стенки обязательны в логических
  коллекциях/листьях, а производные `PhenotypeV1`/`VisualPhenotypeV1` и
  неявная масса стенки `M_env(e)` в корень не входят.
- Аддитивное расширение журнала карьеры (VIT-138, ADR-0021): модуль `career`
  (`CellCareerSummary`, `CareerCounters`, `CareerSnapshotV1`) и extension v10
  в `SchedulerStateV2.careers` (версия `CAREER_VERSION = 1`, границы
  `DEFAULT_ARCHIVE`/`MAX_ARCHIVE`, живые записи censored и упорядочены по
  `cell_id`, архив — по тику смерти, partial при `observed_from > birth_tick`,
  коды причин смерти `1..=7`). Без `careers` кодирование прежних секций и
  байты legacy-снимков не меняются; содержимое журнала влияет на адрес
  секции/снимка, но не на воспроизводимый `state_hash` симуляции и RNG.
- Portable `.vgs` v2 wire types: `VgsHeader::v2()`, `VgsIndexV2` с branch
  metadata, политика major/minor/required-flags (`VGS_MAJOR_V1/V2`,
  `VGS_KNOWN_FLAGS_MASK_*`); v1 golden-байты и константы не изменены.
- Аддитивное v2.1-расширение read-only запросов (`sim_v2_queries`, ID
  `0x4001..=0x400A`, результаты `0x5001..=0x500A`), включая VIT-83:
  `VisualPhenotypeV1` (schema/palette version, `rgb8`, Q16.16 толщина/форма,
  `shape_class`, `phenotype_digest`), `GetPhenotype` (`0x4009`) по
  `GenomeRefV1` или `SnapshotRefV1 + cell_id`, и `GetPhenotypeTable`
  (`0x400A`) с плотными palette/genome-слотами и маппингом всех живых клеток;
  v1 wire-байты, ID-реестры и golden-фикстуры не изменены. Спецификация:
  [docs/protocol/sim-protocol-v2-queries.md](../../../docs/protocol/sim-protocol-v2-queries.md).
- Аддитивное v2.2-расширение рейтингов (VIT-140, ADR-0021; protocol minor 2):
  `LeaderboardQueryV1` (группа Cells/Genomes/Lineages, фильтры
  жизни/клетки/генома/линии/времени/возраста/наблюдений, сортировка по
  `RankingMetric`, оси Pareto `pareto_x`/`pareto_y` по умолчанию
  Efficiency+Reproduction, страница с 36-байтным курсором-привязкой),
  `ScorecardV1`, `FitnessMetricsV1`, `LeaderboardPageV1` и запросы
  `GetCellScorecard` (`0x400B`), `GetGenomeLeaderboard` (`0x400C`),
  `GetGenomeScorecard` (`0x400D`) с результатами `0x500B..=0x500D`.
  `SIM_V2_QUERY_ID_IMPLEMENTED_END=0x400D`,
  `SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END=0x500D`; v2.1/v2.0/v1 байты,
  реестры и golden-фикстуры не изменены.
- Аддитивные эфемерные VFX-события (VIT-162, ADR-0025): постоянные
  `EventType` `0x200C..=0x2012` (`CellAttack`, `CellDamage`, `CellTransfer`,
  `TransmissionImpulse`, `TransmissionFire`, `TransmissionPlasticity`,
  `SignalEmit`) с отдельной `SIM_EVENT_SCHEMA_VERSION_V3 = 3` и payload-кодеком
  `CellAttackEventV1`/`CellDamageEventV1`/`CellTransferEventV1`/
  `TransmissionImpulseEventV1`/`TransmissionFireEventV1`/
  `TransmissionPlasticityEventV1`/`SignalEmitEventV1`. Старые события v1 и
  `MutationEventV2` schema 2 сохраняют прежние байты; неверная версия схемы
  для новых типов — `UnsupportedMessageSchemaVersion`, неизвестный
  `event_type` — `UnknownMessageType`. Строгая валидация enum-тегов,
  ненулевых id/bond, диапазонов/разбивки урона и `substance/channel`
  описана в [docs/protocol/sim-protocol-v1.md](../../../docs/protocol/sim-protocol-v1.md).
  Побайтовая неизменность старых v1/v2 событий закреплена golden-фикстурами
  `tests/fixtures/legacy_event_batch_v1.bin` и
  `legacy_event_batch_v2.bin` (`tests/vfx_event_extension.rs`, перегенерация —
  `UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-protocol --test vfx_event_extension`).
- Канонический архивный снимок рейтинга (VIT-143, ADR-0021): модуль
  `leaderboard_archive` (`LeaderboardSnapshotV1`,
  `LeaderboardSnapshotQueryV1`, `LeaderboardSnapshotSummaryV1`,
  `LeaderboardSnapshotRowV1`/`LeaderboardCareerRefV1`,
  `LeaderboardVersionsV1`, `LeaderboardSnapshotQueryV1`, константы
  `LEADERBOARD_SNAPSHOT_SCHEMA`, `LEADERBOARD_EXPORT_SCHEMA`,
  `HALL_OF_FAME_SCHEMA`). Снимок связывает `world_id`/`branch_id`/`tick`/
  `state_hash`/`SnapshotRefV1`, версии ruleset/ISA/palette/phenotype/
  fitness/protocol minor, фильтры/сортировку/top-N, агрегаты и явные
  career refs. Канонический JSON — pretty-print с фиксированным порядком
  полей и завершающим `\n`; `digest` — BLAKE3 hex канонического тела с пустым
  `digest`, проверяется при импорте (`ProtocolError::DigestMismatch`) вместе
  с побайтовой каноничностью и `deny_unknown_fields`. Снимок не входит в
  `ObjectKind`, `ManifestV1`, `.vgo`/`.vgs` и `state_hash`; хранится только
  как JSON-артефакт исследовательского хранилища. Для DTO добавлены
  `serde::Serialize`/`Deserialize` derive и hex-сериализация `Digest`/
  `WorldId`/`BranchId` без изменения бинарных кодеков.

## Границы

- **Не зависит** от `vitagene-persistence` и крейтов симуляции.
- Не содержит типов GPUI и внутренних ECS/VM-структур.

Спецификация: [docs/persistence-spec.md](../../../docs/persistence-spec.md),
[docs/protocol/save-format-v1.md](../../../docs/protocol/save-format-v1.md).

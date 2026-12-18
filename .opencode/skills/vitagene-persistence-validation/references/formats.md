# Форматы персистентности v1: указатели и границы

Нормативные таблицы не дублируются:
[docs/protocol/save-format-v1.md](../../../../docs/protocol/save-format-v1.md),
[docs/persistence-spec.md](../../../../docs/persistence-spec.md),
[ADR-0005](../../../../docs/adr/0005-persistence-cas-and-vgs.md),
[ADR-0010](../../../../docs/adr/0010-distribution-ready-invariants.md).

## `.vgo` — объект (краткая карта)

- Заголовок 64 байта: `magic "VGO1"`, `envelope_version=1`, `codec=1` (Zstd),
  `flags=0` (неизвестные биты — ошибка), `object_kind`, `schema_version`,
  `reserved=0`, `uncompressed_length u64`, `compressed_length u64`,
  `content_digest [u8;32]`.
- `content_digest = BLAKE3(b"VGO1" || kind_le_u16 || schema_le_u16 || canonical_payload)`;
  Zstd-параметры в digest не входят; digest — не MAC/подпись. Лимиты: raw size
  ≤ 64 MiB, Zstd window ≤ 64 MiB; trailing bytes и несоответствие длин — ошибка.
  Кодирование: little-endian без padding, порядок по ID/ключу, длины у
  массивов/строк; неизвестные обязательные секции — ошибка.

## Реестр `ObjectKind` без изменений

`1 Manifest`, `2 WorldConfig`, `3 CellPage`, `4 VmPage`, `5 BondPage`,
`6 FieldTile`, `7 Genome`, `8 RngState`, `9 SchedulerState`,
`10 LineageSegment`, `11 JournalSegment`, `12 AnalyticsSegment`,
`13 PhysicsState`, `14 EvolutionState`. Диапазон закрыт `1..=14`; ID не
переиспользуются, расширение — только новый ADR/схема.

`Manifest` (kind 1): `world_id`, `branch_id`, `tick`, `sim_time`, `reasons`,
`parent_checkpoint_id?`, `engine_build_id`, `ruleset_hash`, `isa_version`,
`snapshot_schema_version`, `determinism_profile`, `generation_metrics`,
`journal_cursor`, `state_hash` и отсортированные дескрипторы секций;
`CheckpointId = digest манифеста`; метаданные каталога в манифест и `state_hash`
не входят.

## `.vgs` — portable-контейнер (краткая карта)

- Заголовок 32 байта: `magic "VITASAVE"`, `major=1`, `minor=0`, `flags=0`,
  16 байт reserved.
- Далее полные `.vgo`-конверты, каждый объект ровно один раз (без путей/имён).
- Индекс `VGIX` перед footer: version 1, `root_count`, `entry_count`,
  `root_digests`, записи по 48 байт, отсортированные по digest
  (`digest`, `offset u64`, `record_length u64`).
- Footer 64 байта: `magic "VGSEND01"`, `index_offset`, `index_length`,
  `total_file_length`, `BLAKE3(индекс)`; индекс и footer не сжимаются.
- Валидация: magic/версии/reserved → footer и границы → digest индекса →
  сортировка/дубли/перекрытия → digest каждого `.vgo` → транзитивное замыкание
  от корней → лимиты. Экспорт — временный файл + sync + rename.

## Фикстуры, тесты, команды

- `crates/vitagene-protocol/tests/fixtures/`: `vgo_header_v1.bin`,
  `manifest_v1.bin`, `world_config_v1.bin`, `cell_page_v1.bin`,
  `rng_state_v1.bin`, `scheduler_state_v1.bin`, `sim_*.bin`.
- `crates/vitagene-persistence/tests/fixtures/`: `world_config_v1.vgo`,
  `fixture_checkpoint.vgs`, `fixture_checkpoint.id`.
- Тесты: `crates/vitagene-protocol/tests/golden_and_fuzz.rs`,
  `crates/vitagene-persistence/tests/{golden_fixtures,repository,vgs}.rs`
  (`golden_vgs_fixture_validates_and_matches_protocol_manifest`,
  `unchanged_snapshot_creates_no_new_section_objects`,
  `changing_one_page_creates_only_changed_section_object`,
  `missing_or_corrupt_object_fails_load_cleanly`,
  `reader_rejects_malformed_containers`, proptest-фаззинг).
- Команды:
  `cargo test -p vitagene-protocol -p vitagene-persistence --offline`;
  `cargo fmt -p vitagene-protocol -p vitagene-persistence -- --check`;
  `cargo clippy -p vitagene-protocol -p vitagene-persistence --all-targets --offline -- -D warnings`.

## Ограничения текущей реализации

- Есть P0/P1: протокол/фикстуры, CAS `.vgo`, SQLite-каталог, commit/load/
  verify/pins/tags, базовый `.vgs` (`export_vgs`, `read_vgs_file`/`read_vgs_bytes`,
  `ValidatedVgs::store_objects_in_cas`).
- Нет P2–P4: живой интеграции checkpoint/restore с `Simulation`/scheduler
  commit barrier, восстановления ID/очередей, milestone и retention/GC,
  standalone-импорта `.vgs` в каталог/ветки с транзакцией, crash-injection,
  replay-проверки P3 и бенчмарков P4; `repository.rs` оставляет orphans для GC.
- `SimFrameV1` не персистится; `snapshot_token` в wire v1 непрозрачен без
  семантики leases; агентские/исследовательские артефакты — sidecar, не
  `ObjectKind` (ADR-0011).

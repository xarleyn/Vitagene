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
  [docs/protocol/sim-protocol-v2-queries.md](../../docs/protocol/sim-protocol-v2-queries.md).

## Границы

- **Не зависит** от `vitagene-persistence` и крейтов симуляции.
- Не содержит типов GPUI и внутренних ECS/VM-структур.

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md),
[docs/protocol/save-format-v1.md](../../docs/protocol/save-format-v1.md).

# vitagene-protocol

**Слой:** L0 · **Статус:** реализовано (P0 + базовый P1, golden/fuzz-тесты)

Версионируемые контракты обмена между ядром, UI, CLI и внешним сервером.

## Ответственность

- DTO `SimCommand`, `SimQuery`, `SimEvent`, `SimFrame`, snapshot DTO и метаданных checkpoint-ов.
- Реестр типов/версий и каноническое кодирование (little-endian, стабильный порядок).
- Конверт `.vgo` и wire-схемы v1 (совместно с `vitagene-persistence`).

## Границы

- **Не зависит** от `vitagene-persistence` и крейтов симуляции.
- Не содержит типов GPUI и внутренних ECS/VM-структур.

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md),
[docs/protocol/save-format-v1.md](../../docs/protocol/save-format-v1.md).

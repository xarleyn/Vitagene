---
name: vitagene-persistence-validation
description: Валидация персистентности Vitagene v1 — checkpoint/ManifestV1, .vgo/.vgs, CAS, SQLite-каталог, golden-фикстуры и границы P0/P1 против P2–P4. Использовать перед правками форматов, схемы состояния, checkpoint-репозитория и при разборе сохранений/восстановления.
---

# Vitagene persistence validation

## Когда использовать

- Проверка/изменение checkpoint-ов, snapshot DTO, `ManifestV1`, `.vgo`/`.vgs`,
  CAS, SQLite-каталога, фикстур и тестов персистентности.
- Нужно понять, что реализовано (P0/P1), а чего ещё нет (P2–P4); перед
  предложением «добавить поле/тип объекта» в формат v1.

## Сначала канонические документы и ADR

- [docs/persistence-spec.md](../../../docs/persistence-spec.md) — архитектура,
  retention, GC, restore, ветвление, фазы P0–P4;
  [docs/protocol/save-format-v1.md](../../../docs/protocol/save-format-v1.md) —
  форматы `.vgo`/`.vgs`, `ObjectKind 1..=14`, манифест;
  [docs/protocol/sim-protocol-v1.md](../../../docs/protocol/sim-protocol-v1.md) —
  `JobStatusV1`, `CheckpointSummaryV1`, Save/Restore/Fork.
- ADR: [0005](../../../docs/adr/0005-persistence-cas-and-vgs.md),
  [0010](../../../docs/adr/0010-distribution-ready-invariants.md),
  [0011](../../../docs/adr/0011-synapse-agent-access-and-skills.md),
  [docs/15-synapse-decisions.md](../../../docs/15-synapse-decisions.md).

## Ключевые инварианты и ловушки

- **Реализовано (P0/P1):** канонический кодек и DTO протокола, `ManifestV1`,
  golden-фикстуры, CAS `.vgo` (Zstd), checkpoint-репозиторий (commit/load/
  verify/list/pins/tags/filters), SQLite-каталог, базовый `.vgs`
  (export/read/validate и `store_objects_in_cas`).
- **Ещё нет (P2–P4):** scheduler commit barrier и живой checkpoint/restore из
  `Simulation`, milestone-детекторы, retention/GC/квоты, standalone-импорт
  `.vgs` в каталог/ветки, crash-injection, replay-интеграция P3, бенчмарки P4.
- **Форматы v1 не меняются на месте:** `ManifestV1`, `state_hash`,
  `ObjectKind 1..=14`, `.vgo`/`.vgs` v1. Новый `ObjectKind`/схема/версия —
  только новый ADR + реестр/фикстуры/тесты совместимости.
- **Exact Persistence:** checkpoint самодостаточен (без replay от генезиса),
  дескрипторы секций отсортированы по `(kind, logical_key)`,
  `CheckpointId = digest манифеста`; метаданные каталога (label/pin/tags) не
  входят в манифест и `state_hash`.
- **Границы:** `.vgo` digest — целостность/идентичность, не аутентификация;
  `.vgs` не экспортирует секреты. Агентские audit/policy/квоты/исследовательские
  артефакты — sidecar, не `ObjectKind`/`state_hash`/`.vgs` без нового ADR; у них
  свои retention/pin/GC/квоты. `SimFrameV1` не сохраняется.
- **Кодирование:** little-endian, без padding, длины и checked-арифметика;
  повреждённые байты — типизированная ошибка без паники/OOB/больших аллокаций.

## Workflow

1. Прочитать `persistence-spec.md` и `save-format-v1.md`; сверить изменение с
   ADR-0005/0010/0011.
2. Прогнать тесты:
   `cargo test -p vitagene-protocol -p vitagene-persistence --offline`.
3. Проверить golden-фикстуры в `crates/vitagene-protocol/tests/fixtures/` и
   `crates/vitagene-persistence/tests/fixtures/`; не переписывать эталоны под
   новое поведение без версии схемы/ADR.
4. Для новых/изменённых путей добавить roundtrip, повреждённые входы
   (magic/длина/digest/перекрытия/усечённый footer/лимиты), детерминизм
   кодирования и proptest без паник.
5. Зафиксировать, относится ли работа к P0/P1 (есть) или P2–P4 (бэклог VIT-23).

## Проверка и отчёт

Указать команды и результат, затронутые kind/версии/фикстуры, проверку
`state_hash`/roundtrip и незакрытые пункты P2–P4. Не менять `ManifestV1`/
`state_hash` «по мелочи». Раскладка v1 и ограничения —
[references/formats.md](references/formats.md).

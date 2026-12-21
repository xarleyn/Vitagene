# vitagene-replay

**Слой:** L5 · **Статус:** реализовано (foundation + first-divergence helper + hash-check report, тесты в `compat` и `hash_report`)

Журнал внешних входов и проверка воспроизводимости.

## Ответственность

- Журнал только внешних недетерминированных входов: правки мира, команды,
  изменения сценария — с тиком, фазой и стабильным порядковым номером.
- Sealed-сегменты журнала, курсор, канонический экспорт/импорт снимка,
  детерминированная сводка по типам/фазам.
- Канонический JSONL `vitagene.replay-journal` v1:
  `export_replay_jsonl`/`import_replay_jsonl` (заголовок со схемой/версией,
  лимитами сегментов, курсором и счётчиками, затем по строке на запись с
  `segment`/`seq`/`tick`/`phase`/`kind`/`other_tag`/`payload_hex`);
  импорт валидирует схему/счётчики/hex и восстанавливает `ReplayLog` через
  `ReplayLog::restore` (сегменты, active-записи, курсор).
- Проверка совместимости engine/ruleset/ISA и маркировка snapshot-only режимов.
- Периодические state-hash проверки (по умолчанию каждые 1000 тиков),
  сравнение `StateHashCheck` и поиск первого расхождения
  `find_first_divergence` → `FirstDivergence` (тик, expected/actual hash,
  опциональные phase/cell/field детали для диагностики).
- Hash-check файлы (`HashCheckFile`, schema `vitagene.hash-checks` v1:
  `interval_ticks`, `checks: [{tick, hash(hex64)}]`, строгая валидация
  схемы/версии/возрастания тиков/hex) и честный отчёт сравнения
  `HashCheckComparisonReport` (`compare_hash_check_sequences`,
  `compare_hash_check_files`, JSON `to_json_pretty` и text `Display`/`to_text`):
  - сравнение выравнивается по тику, использует `compare_state_hashes` для
    общих тиков и `find_first_divergence` для справки
    (`positional_first_divergence`);
  - `first_mismatching_check`: `kind` (`hash_mismatch`, `missing_in_actual`,
    `extra_in_actual`), `tick`, `prior_matching_check_tick`,
    `interval_start_tick`, `interval_end_tick`, `expected_hash`, `actual_hash`;
  - счётчики `expected/actual/compared/matching/hash_mismatch/
    missing_in_actual/extra_in_actual`, списки недостающих/лишних проверок,
    `compatible`/`status` и `reasons` (`hash_mismatch`,
    `missing_checks_in_actual`, `extra_checks_in_actual`,
    `hash_check_interval_mismatch`, `no_checks_compared`, `all_checks_match`);
  - `honesty_caveat` (в JSON и text): `first_mismatching_check` — первая
    несовпавшая выборка, **не обязательно** первый тик расхождения;
    state-hash — немонотонная точечная проба, расхождение может быть между
    проверками, а совпадение после расхождения не доказывает реконвергенцию.
    Отчёт ограничивает интервал `[prior_matching_check_tick, mismatch_tick]` и
    ничего сверх этого не утверждает.

## Границы

- Replay — дополнение к checkpoint-ам, а не замена; одного seed недостаточно.
- Не логирует каждое действие клетки по умолчанию.
- Точный откат к произвольному тику — только при полном совместимом журнале.
- Хранение журнала/CAS и протокольные DTO — вне этого крейта.

Спецификация: [docs/persistence-spec.md](../../../docs/persistence-spec.md) (раздел 10),
[docs/07-evolution-analytics.md](../../../docs/07-evolution-analytics.md).

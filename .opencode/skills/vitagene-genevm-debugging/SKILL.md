---
name: vitagene-genevm-debugging
description: Отладка исполнения генома и GeneVM v1 в Vitagene — трасса, breakpoints, faults/топливо, Live Debugger и честные пробелы DTO. Использовать при разборе поведения клетки, вопросов к трассе/отладчику и перед правками ISA, ассемблера, GeneVM или debugger-запросов.
---

# Vitagene GeneVM debugging

## Когда использовать

- Клетка ведёт себя неожиданно: fault, остановка по топливу, странные намерения,
  деление/смерть или расхождение генома с наблюдаемым поведением.
- Нужно объяснить, что реально показывает Live Debugger v1 (и чего не может);
  перед изменением ISA/ассемблера/VGEN, GeneVM или полей trace/breakpoints.

## Сначала канонические документы и ADR

- [docs/04-cell-and-genevm.md](../../../docs/04-cell-and-genevm.md) — GeneVM/ISA/
  топливо/отладчик; [docs/13-debugger-contract.md](../../../docs/13-debugger-contract.md) —
  контракт Genome Debugger v1;
  [docs/protocol/sim-protocol-v1.md](../../../docs/protocol/sim-protocol-v1.md) —
  DTO, лимиты, `TraceEntryV1`, `BreakpointSpecV1`.
- ADR: [0007](../../../docs/adr/0007-isa-v1-kept-and-semantics.md) (45-op ISA v1,
  faults, стоимость в `u`), [0008](../../../docs/adr/0008-simulation-gateway-v1.md),
  [0009](../../../docs/adr/0009-economy-v1.md),
  [0011](../../../docs/adr/0011-synapse-agent-access-and-skills.md).
- Источник истины ISA — `crates/vitagene-genome/src/isa.rs`; VGEN v1 —
  `genome.rs`/`asm.rs`; VM — `crates/vitagene-genevm/src/`.

## Ключевые инварианты и ловушки

- **Live Debugger — только на границе тика.** Breakpoint совпадает во время VM,
  но мир останавливается после завершённого базового тика; `Step` двигает мир
  на базовые тики. Intra-instruction stepping в Live запрещён; stepping одной
  инструкции — только sandbox (в v1 wire-команд sandbox нет).
- **7 видов breakpoint v1** (cell-scoped): `GeneEntry`, `Ip`, `Opcode`,
  `RegisterChange`, `Fault`, `IntentFormed`, `DivisionOrDeath`; условий,
  watchpoints, genome-scope и hit count нет.
- **Трасса:** по умолчанию выключена (`trace_capacity = 0`); фильтр — ≤16
  клеток и ≤128 генов; кольцо default 16 384, max 262 144. Переполнение теряет
  старейшие записи, растёт `dropped_count`, приходит `TraceDropped` с
  `oldest_available_sequence` (пропуск, не непрерывная история); `GetTrace`
  читает страницами (default 256, max 4096).
- **VM-такт атомарен:** бюджет 32 инструкции, активные гены по приоритету (при
  равенстве — по индексу), каждый ген стартует с `IP 0`; незавершённые гены
  между тактами не продолжаются.
- **Faults и OOB безопасны:** faults не фатальны; выход за границу памяти даёт
  `InvalidAddress` без изменения регистров и памяти; топливо не уходит в долг.
  Единицы: Q16.16, `1u = 256 raw`, `1E = 65536 raw`.
- **Только реальные поля `TraceEntryV1`:** `sequence`, `tick`, `cell_id`,
  `genome`, `gene_index`, `ip_before`, `instruction_word`, `flags_before/after`,
  `fuel_before/after`, `energy_before/after_q16_16`, `register_deltas` (≤32),
  `memory_deltas` (≤64), `intent?`, `fault?` (только id). Нет `ip_after`,
  бюджета, полного intent payload, причины промотора, hit count — показывать
  `Unavailable`. `GetCellVm`/sensors/actions в v1 отсутствуют; `Unavailable` ≠ 0;
  трасса не заменяет replay.

## Workflow

1. Прочитать docs/ADR и сверить реальные типы в `vitagene-protocol`.
2. Воспроизвести через headless (`--seed`, `--ticks`, `--scenario`, `--genome`),
   зафиксировать `state_hash` до/после наблюдения.
3. Снять узкую трассу (`cell_ids`, при необходимости `only_faults`), сопоставить
   с `DisassembleGenome`/`GetGenome` и `CellDetailsV1`.
4. Классифицировать: fault, топливо/бюджет, регуляция, намерение, смерть/деление
   или пробел DTO (`Unavailable`).
5. Проверить: `cargo test -p vitagene-genevm` и
   `cargo test -p vitagene-protocol sim_protocol --offline`.

## Проверка и отчёт

Указать seed/ticks/геном, поля трассы, классификацию и команды тестов. Если
данных нет в v1 — назвать пробел DTO, а не выдумывать значение; подтвердить,
что отладка не изменила `state_hash`/RNG. Детали и файлы/тесты —
[references/v1-evidence.md](references/v1-evidence.md).

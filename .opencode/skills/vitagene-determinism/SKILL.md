---
name: vitagene-determinism
description: Расследование детерминизма и расхождений state_hash в Vitagene — seed/конфиг, журнал внешних входов, replay-совместимость, FirstDivergence и честные границы текущих тестов. Использовать при hash mismatch, вопросах к replay/потокам и перед правками RNG, порядка обхода, хеша или планировщика.
---

# Vitagene determinism

## Когда использовать

- Два прогона с одинаковыми seed/конфигом дали разный `state_hash`, или нужно
  доказать, что изменение не ломает детерминизм.
- Вопросы про replay, журнал внешних входов, число потоков, `world_epoch`,
  `FirstDivergence`, golden-тесты; перед правками RNG-потоков, порядка
  обхода/редукций, `Simulation::state_hash`, планировщика или checkpoint.

## Сначала канонические документы и ADR

- [docs/02-architecture.md](../../../docs/02-architecture.md) §2.7 —
  детерминизм, RNG-потоки, порядок обхода, коммиты;
  [docs/08-roadmap-and-quality.md](../../../docs/08-roadmap-and-quality.md) —
  ворота и тесты; [docs/persistence-spec.md](../../../docs/persistence-spec.md) §10 —
  restore/replay; [docs/15-synapse-decisions.md](../../../docs/15-synapse-decisions.md).
- ADR: [0002](../../../docs/adr/0002-headless-deterministic-simulation.md),
  [0006](../../../docs/adr/0006-simulation-contract.md) (tick 0/1, Q16.16,
  stateful RNG, ID),
  [0010](../../../docs/adr/0010-distribution-ready-invariants.md)
  (plan-independent `state_hash`),
  [0008](../../../docs/adr/0008-simulation-gateway-v1.md),
  [0011](../../../docs/adr/0011-synapse-agent-access-and-skills.md).

## Ключевые инварианты и ловушки

- **Одинаковые seed, `WorldConfig`, версии ruleset/ISA/engine и журнал внешних
  входов `(tick, phase, sequence)` ⇒ одинаковый `state_hash`** при любом плане
  исполнения (потоки, порядок чанков/пар, бэкенд). Контракт ADR-0010 проверяет
  VIT-32 на 1/2/4/8 потоках штатного планировщика и тестового пула Rayon.
  Запуск `cargo test --locked -p vitagene-scheduler -p vitagene-physics --lib -- execution_plan --nocapture`.
  Два раздела используют общий снимок в одном процессе. Границы проверки
  описаны в [сценариях](references/fixtures.md#vit-32).
- **Журнал replay хранит только внешние недетерминированные входы**
  (`JournalSegmentV1`). Наблюдение, запросы, UI, трасса, breakpoints и будущие
  MCP/LLM не пишутся в него, не потребляют RNG мира и не меняют `state_hash`;
  replay никогда не требует повторного вызова LLM.
- **`FirstDivergence` — первая несовпавшая проверка** (или первый пропуск
  проверки) в списке `StateHashCheck`, а не гарантированно первый тик
  расхождения. Проверки идут с шагом `HashCheckCadence` (default 1000 тиков);
  сузьте окно меньшим шагом или checkpoint-ами.
- **`world_epoch`, `revision`, `ActorId`, `ProposalId` и пр.** — эфемерная
  сессионная/агентская метаинформация; не входят в `state_hash`, checkpoint,
  RNG и replay payload.
- **Авторитетная арифметика — целочисленная/Q16.16** (`f32`/`f64` недопустимы в
  состоянии мира); итерации по `HashMap`/`HashSet` без сортировки запрещены;
  RNG stateful `Pcg32`, потоки привязаны к каноническим сущностям, не к worker.
- **`SimFrameV1` — производный кадр**, не авторитетное состояние и не часть
  `state_hash`/`ObjectKind`; `tick_commit` ≠ `durable_commit`. Одного seed
  недостаточно без журнала внешних входов, версий правил/ISA и конфига.

## Workflow

1. Зафиксировать вход: seed, `WorldConfig`/scenario, genome, версии ruleset/ISA/
   engine, внешние вмешательства (если были).
2. Воспроизвести двумя прогонами через headless:
   `cargo run -p vitagene-headless -- --seed 42 --ticks 120 [--scenario ...]`
   (при необходимости `--bench`); сравнить финальный `state_hash`.
3. Запустить точечные тесты планировщика/replay/протокола (см.
   [references/fixtures.md](references/fixtures.md)).
4. При расхождении сузить окно: уменьшить `HashCheckCadence`, снять checkpoint
   до/после подозрительного тика, проверить `FirstDivergence.tick`,
   `expected_hash`/`actual_hash` и audit массы/энергии.
5. Проверить гипотезы: RNG-поток/порядок, нестабильный порядок обхода, float,
   неподтверждённое внешнее воздействие, несохранённое состояние.

## Проверка и отчёт

Указать команды, seed/scenario, tick и хеши, `FirstDivergence` (если есть),
реально проверенные варианты потоков/плана и границы проверки распределённого
исполнения. Не заявлять детерминизм по одному запуску. Шпаргалка по
файлам/командам/фикстурам — [references/fixtures.md](references/fixtures.md).

# ADR-0024. Автономный локальный MCP-контур лаборатории (control mode)

- **Статус:** Accepted
- **Дата:** 2026-12-19
- **Связанные документы:** [02-architecture.md](../02-architecture.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md),
  [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [protocol/sim-protocol-v2-queries.md](../protocol/sim-protocol-v2-queries.md),
  [persistence-spec.md](../persistence-spec.md),
  [ADR-0008](0008-simulation-gateway-v1.md),
  [ADR-0011](0011-synapse-agent-access-and-skills.md),
  [ADR-0012](0012-external-interventions-and-provenance.md).

## Контекст

Read-only MCP-адаптер (`vitagene-mcp`) позволяет агентам наблюдать один
детерминированный in-process мир, но не даёт вести эксперименты: мир всегда
стоит на паузе, основатель зашит как `G0_PHOTOTROPH_ASM`, а v2-интервенции
требуют человеческого approval из доверенного локального UI (ADR-0012).

Агентам нужен локальный лабораторный контур, в котором они **без участия
человека** могут создавать/сбрасывать миры из сценариев и inline-геномов,
управлять временем, собирать и внедрять геномы, менять среду, сохранять и
сравнивать ветки через checkpoints и следить за живым миром существующими
read-only запросами. При этом нельзя нарушать инварианты: единый владелец мира
(`SimHost`/`Simulation`), детерминизм, провенанс внешних вмешательств,
отсутствие скрытых источников массы/энергии и read-only режим по умолчанию.

## Решение

### 1. Два явных режима адаптера

- **По умолчанию (без флагов):** поведение не меняется — только 14 read-only
  tools/resources, `read_only=true`, мир создаётся на паузе и не двигается через
  MCP. Золотые схемы и тесты read-only поверхности сохраняются.
- **`--control`:** включает лабораторный control-режим и дополнительные
  tools: `reset_world`, `step_world`, `play_world`, `pause_world`,
  `set_speed`, `get_state_hash`, `assemble_genome`, `inject_genome`,
  `replace_genome_reset_vm`, `edit_environment`, `save_checkpoint`,
  `list_checkpoints`, `get_checkpoint`, `restore_checkpoint`, `fork_branch`,
  `get_job`. `get_capabilities` явно отражает `read_only=false`,
  `control.enabled=true`, список tools и наличие committed `state_hash`.
- **`--auto-approve` (только вместе с `--control`):** явный operator opt-in,
  разрешающий локальному MCP-авторитету автоматически одобрять v2-интервенции
  **только для миров, созданных этим MCP-процессом**. Без флага intervention
  tools возвращают `PolicyDenied`.
- **`--data-dir <path>` (опционально с `--control`):** корень для
  `WorldRepository` (checkpoints, sidecar провенанса, идемпотентность); по
  умолчанию используется временный каталог процесса. Сетевой listener не
  создаётся; транспорт остаётся локальным stdio.

### 2. Единый владелец мира и жизненный цикл

- MCP остаётся тонким клиентом: он не мутирует `Simulation`/ECS/`WorldState`
  напрямую, а отправляет команды/запросы `SimHost` через Simulation Gateway
  v1 и v2. `reset_world` собирает детерминированный `Simulation` общим
  scenario-парсером/ассет-резолвером (как headless/desktop), открывает свежий
  `WorldRepository`, поднимает новый `SimHost` на паузе и атомарно заменяет
  активный gateway адаптера.
- В одном процессе MCP активен один лабораторный мир; ветвление и сравнение
  экспериментов выполняются через `save_checkpoint`/`restore_checkpoint`/
  `fork_branch`, а не через скрытое множество миров.
- `reset_world` принимает `scenario` (путь/имя/embedded), `scenario_json`
  (inline), `genome` (путь) или `genome_asm` (inline-текст) плюс явные
  override-поля конфигурации (`seed`, `pre_run_ticks`, размеры мира, свет,
  nutrients, mutation, ruleset).

### 3. Время и мониторинг

- `step_world { ticks }` использует Gateway v1 `Step` (детерминированно,
  пауза→шаги→пауза, с честным `completed_count`/`stop_reason`).
- `play_world`/`pause_world`/`set_speed` используют Gateway v1
  `Play`/`Pause`/`SetSpeed`; скорость меняет только wall-clock pacing, не
  `dt`, порядок фаз, RNG или `state_hash`.
- Наблюдение идёт существующими read-only tools (`get_world_summary`,
  `get_cells`, `get_cell_vm`, `get_field`, `get_organism`, `get_lineage`,
  `get_analytics`, `get_milestones`, `get_branches`) и новым
  `get_state_hash`; подтверждение/провенанс доступны через checkpoint/job
  ответы.

### 4. Геномы и интервенции без обхода протокола

- `assemble_genome` только собирает и валидирует текст генома локально, не
  меняя мир.
- `inject_genome`, `replace_genome_reset_vm` и `edit_environment` проходят
  полный двухфазный v2-поток `ProposeIntervention → ApproveProposal →
  ExecuteIntervention` через `SimHost::request_v2*`. Мир должен быть на паузе;
  хост валидирует payload/preconditions/лимиты и сохраняет durable
  checkpoint-before/after, идемпотентность и запись провенанса; внешние
  дельты массы/энергии явные, `counts_as_natural_mutation=false`.
- `edit_environment` принимает только allowlist типовых операций
  (`SetLightChunk`, `ApplyMatterPulse`) и обязательный
  `declared_external_delta`; универсальных setters нет.

### 5. Политика локальной автономии

- В `--auto-approve` режиме адаптер выдаёт principal-актору сессии capability
  grants `intervention.propose`/`intervention.execute` на контекст текущей
  ветки и автоматически выпускает approval через
  `SimHost::request_v2_trusted_ui` с локальным approver-актором
  `mcp-local-autonomy`.
- Это продолжение ADR-0012 для **изолированного локального headless мира
  MCP-процесса**, а не для живого desktop-мира и не для удалённых клиентов:
  оператор заранее авторизует автономию флагом запуска; каждый вызов всё равно
  проходит хост-проверку approval binding/expiry/single-use, пишет провенанс и
  не считается естественной мутацией.
- Промпты, выводы модели и секреты в sidecar/провенанс не пишутся.

### 6. Вне рамок этой ADR

- Удалённый/сетевой MCP, mTLS, multi-user auth, UI approval inbox для MCP.
- Управление уже запущенным desktop-миром или его `SimHost` из MCP.
- Trace/breakpoint/frame subscription tools (в control-режиме они пока не
  выставлены; `get_trace_v2` остаётся честно `Unavailable`) и несколько
  одновременных лабораторных миров в одном процессе.

## Последствия

- Read-only режим и его golden-схемы не ломаются; control-режим добавляет
  отдельный набор строгих tools и тестов (включая end-to-end stdio).
- v1/v2 wire-форматы, `state_hash`, checkpoint-формат и `ObjectKind` не
  меняются: control-режим лишь вызывает уже существующие команды/запросы.
- [Пример конфигурации MCP](../../.opencode/opencode.example.json) запускает адаптер с
  `--control --auto-approve`, чтобы агенты могли вести эксперименты
  самостоятельно; при необходимости автономию можно отключить, убрав флаги.
- Follow-up: trace/breakpoint tools, multi-world registry экспериментов, отчёт
  об экспериментах (bundle/manifest) поверх control-режима.

# ADR-0011: Synapse — доступ внешних агентов через Simulation Gateway и проектные skills

- **Статус:** Accepted
- **Дата:** 2026-12-18
- **Связанные документы:** [02-architecture.md](../02-architecture.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [12-big-research-decisions.md](../12-big-research-decisions.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md),
  [persistence-spec.md](../persistence-spec.md),
  [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [ADR-0008](0008-simulation-gateway-v1.md),
  [ADR-0010](0010-distribution-ready-invariants.md)

## Контекст

`Vitagene mcp.md` (5242 строки, «Vitagene Synapse — MCP & Agent Intelligence
Architecture») — черновик внешнего доступа AI-агентов к Vitagene через MCP,
Agent Skills, policy engine и «Application API». Он написан без доступа к
репозиторию и предлагает собственные крейты, сервер, реестр 50 skills,
удалённый транспорт, вмешательства в живой мир и MCP Apps.

Шесть срезов ревью (итог — [15-synapse-decisions.md](../15-synapse-decisions.md))
показали: **Synapse — north-star для внешнего AI-доступа, а не текущая
программа** (тот же статус, что у Nexus после [ADR-0010](0010-distribution-ready-invariants.md)).
В репозитории уже есть авторитетный контур: headless-ядро, `vitagene-scheduler`,
`apps/headless`, `SimBridge` в `apps/desktop`, Simulation Gateway v1
(`vitagene-protocol::sim`, [ADR-0008](0008-simulation-gateway-v1.md)) и контракт
отладчика ([13-debugger-contract.md](../13-debugger-contract.md)). Нельзя
создавать второй «Application API» или новые крейты/приложения ради черновика.

## Решение

### 1. Единый владелец мира и тонкий MCP-адаптер

- Авторитетный владелец мира один — sim worker/scheduler host. GPUI, CLI и
  будущий MCP — **равноправные клиенты** версионированного протокола
  (`SimRequestV1`/`SimReplyV1`/события/кадры), а не владельцы состояния.
- Будущий MCP-адаптер — тонкий локальный opt-in клиент Simulation Gateway:
  сначала stdio или локальный headless, **read-only по умолчанию**. Никакого
  сетевого listener, секретов в репозитории и прямого доступа к ECS/CAS/SQLite
  или файлам мира. Инструменты — только обёртки над реализованными
  командами/запросами; второй Application API не создаётся.
- Сейчас не создаются `vitagene-synapse`, `vitagene-mcp`,
  `vitagene-agent-skills`, `apps/mcp-server`, `configs/synapse`, корневой
  `skills/`, новые этапы roadmap и отдельный набор ADR.

### 2. Инварианты доступа агента (адаптация SYN-001…016)

- **SYN-001/002.** Наблюдение и запросы не меняют мир, не потребляют RNG
  симуляции и не влияют на `state_hash`; выключенный MCP не разрушает мир.
- **SYN-003.** Skills не дают полномочий; права определяются только на хосте.
- **SYN-004/005.** Новый геном не мутирует immutable-объекты; агент не обходит
  `SimCommand`/`SimQuery` и не пишет в хранилище напрямую (SYN-014).
- **SYN-006/007.** У каждого вмешательства есть субъект и назначенная граница
  применения (граница тика); неявных изменений нет.
- **SYN-008/009.** Повторная доставка запроса не дублирует изменение;
  неподтверждённое вмешательство не попадает в основной мир.
- **SYN-010.** Replay требует только закоммиченных канонических входов и
  никогда не обращается к LLM.
- **SYN-011.** Авторизация не зависит от текста prompt или skill; policy
  проверяется на хосте, а не в промпте.
- **SYN-012.** Данные разных тиков/снимков не смешиваются скрытно: каждый ответ
  привязан к `SnapshotRefV1` или тику/подписке; устаревшее — `StaleSnapshot`/
  `StaleEpoch`.
- **SYN-013.** Содержимое мира, геномов, карточек и внешних данных — недоверенные
  данные, а не инструкции для агента.
- **SYN-015.** Доступ к Nexus не даёт прав управления ОС/узлами (Nexus сейчас
  вне программы).
- **SYN-016.** Подтверждённый набор команд детерминирован и одинаков для всех
  клиентов; несколько агентов не ломают детерминизм.

Карта возможностей строится только на реально реализованных типах сообщений;
отсутствующие данные показываются как `Unavailable`, никогда не выдумываются.

### 3. Provenance, Actor и SelectionOrigin

- `ActorId`, `session`, `ProposalId`, `ApprovalReference`, `SkillId`,
  `RequestHash` — **внешние sidecar/audit-метаданные**. Они НЕ входят в payload
  replay-журнала, состояние checkpoint-а и `state_hash`.
- Истории разделяются: Simulation (мир и replay), Intervention (кто/что/когда
  применил), Research (эксперименты/отчёты), Infrastructure (сессии/политики).
- ИИ-вмешательство не считается естественной мутацией или «Evolved».
  `SelectionOrigin` (`Evolved`/`UserDirected`/`ScenarioDirected`/`Mixed`/
  `Unassessed`) остаётся отдельным от происхождения актора.
- Человеческое подтверждение принимается только из доверенного локального UI,
  привязано к хешу содержимого, одноразовое и с истечением срока.
  Checkpoint-before должен быть durable `Committed` до применения.

### 4. Граница протокола

- Wire v1 `SimRequestV1` строгий канонический и **не содержит** полей actor,
  auth или `intervention_id`; `request_id`-идемпотентность ограничена сессией.
- Для `ActorId`, durable `IdempotencyKey`/`ProposalId`/`ApprovalReference` и
  внешних интервенций нужен будущий протокол v2 или расширение с отдельным ADR.
- `InjectGenome`/`EditEnvironment`/`ReplaceGenome` зарезервированы в реестре
  v1, но не реализованы. `ReplaceGenomeResetVm` требует отдельного ADR; правка
  регистров/IP живой клетки запрещена; пошаговое исполнение одной инструкции —
  только sandbox (в v1 wire-команд sandbox нет).

### 5. Skills

- Проектные developer-skills живут в `.opencode/skills/` как компактные
  markdown-файлы с progressive disclosure (`SKILL.md` + `references/`).
- Skills никогда не выдают полномочий и ссылаются на канонические docs/ADR
  вместо копирования таблиц ISA и контрактов; при расхождении приоритет у ADR
  и docs.
- Никаких автоисполняемых скриптов при загрузке skill и установки/скачивания
  skills из внешних источников. Недоверенные данные мира/инструментов помечаются
  как данные.

### 6. Persistence

- Агентские audit/policy/квоты/исследовательские артефакты хранятся в отдельных
  sidecar-хранилищах, а не в `ManifestV1`, `state_hash`, `ObjectKind 1..=14`
  или `.vgs` без нового ADR/схемы.
- `.vgs` не экспортирует секреты. У исследовательских артефактов собственные
  правила retention, pin, GC и квот; их удаление не должно вредить checkpoint-ам.
- Форматы v1 (`ManifestV1`, `state_hash`, `.vgo`/`.vgs`, `ObjectKind 1..=14`)
  не меняются на месте.

### 7. Anti-goals / out-of-scope сейчас

Удалённый HTTP/QUIC/mTLS-сервер, Nexus Gateway, MCP Apps, Skill Registry и
trust-install, 50 skills, живые mutation tools, универсальные setters,
`event_query` как durable-история, AI Activity Panel/MCP Server Online UI,
многоагентная лаборатория, новые крейты/приложения/конфиги, отдельный набор
ADR.

> **Актуализация (ADR-0024):** локальный read-only адаптер реализован; отдельный
> opt-in локальный лабораторный режим `--control`/`--auto-approve` для
> MCP-owned headless миров описан в
> [ADR-0024](0024-mcp-autonomous-lab-control.md). Read-only остаётся режимом по
> умолчанию; удалённый доступ и управление живым desktop-миром по-прежнему вне
> границ.

## Последствия

- Канонические docs: [15-synapse-decisions.md](../15-synapse-decisions.md),
  три проектных skill в `.opencode/skills/`, ссылки в `docs/README.md`,
  `README.md`, `AGENTS.md` и краткая заметка в `docs/08`.
- Реализация read-only MCP-адаптера возможна только позже (после этапа 3 и
  расширений query/DTO) и потребует отдельного плана; сейчас фиксируются
  границы, а не код.
- Возможные маленькие проверки: наблюдение не меняет `state_hash`/RNG;
  идемпотентность `request_id` в пределах сессии; `TraceDropped` честен; ссылки
  skills ведут на существующие docs.

## Рассмотренные альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Создать `vitagene-synapse`/`vitagene-mcp` и второй Application API | Дублирует Simulation Gateway v1 и создаёт альтернативного владельца мира |
| Включить MCP/агентов в симуляцию или дать прямой доступ к ECS/CAS/SQLite | Нарушает единого владельца, детерминизм и границы Headless First |
| Хранить ActorId/ProposalId в checkpoint/`state_hash` | Загрязняет биологическое состояние и ломает replay/форматы v1 |
| Удалённый сервер, MCP Apps, реестр 50 skills сейчас | Преждевременно до этапа 3, протокола v2 и реальных query/DTO |
| Живые mutation tools/универсальные setters | Обходят явные интервенции, подтверждение, аудит и экономику |

## Follow-up

- Read-only MCP после этапа 3: тонкий локальный адаптер поверх реализованных
  `SimQuery`; недостающие DTO (`GetCellVm`, sensors, actions, fields, analytics)
  — через расширения протокола и backlog.
- Отдельный ADR на протокол интервенций (v2/extension) и `ReplaceGenomeResetVm`;
  после persistence P2–P4 — durable checkpoint-before и подтверждение из UI.
- Позже: Virtual Cluster/replay proof, local-first Research Grid; внешние
  агенты не являются частью текущей программы.

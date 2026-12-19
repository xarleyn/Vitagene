# 15. Разбор `Vitagene mcp.md`: решения Synapse, карта SYN и границы v1

`Vitagene mcp.md` (5242 строки, «Vitagene Synapse — MCP & Agent Intelligence
Architecture») — предложение внешнего AI-доступа через MCP, Agent Skills,
policy engine и «Application API», написанное без доступа к репозиторию. Его
разбор проведён шестью срезами против кода и принятых ADR. **Вердикт: Synapse —
north-star для внешнего AI-доступа, а не текущая программа** (аналогично Nexus:
[14-nexus-decisions.md](14-nexus-decisions.md) и [ADR-0010](adr/0010-distribution-ready-invariants.md)).
Принятые границы зафиксированы в
[ADR-0011](adr/0011-synapse-agent-access-and-skills.md).

## 15.1. Что принято сейчас

- **ADR-0011** — единый владелец мира, тонкий локальный MCP-адаптер поверх
  Simulation Gateway только позже, provenance sidecar, протокол v2 для
  интервенций, skills без полномочий, sidecar-хранение артефактов.
- **Три проектных developer-skill** в `.opencode/skills/` (компактные, с
  `references/`): `vitagene-genevm-debugging`, `vitagene-determinism`,
  `vitagene-persistence-validation`. Они не заменяют docs/ADR и не дают прав.
- **Правила docs**: `README.md`, `docs/README.md`, `AGENTS.md` и заметка в
  [08-roadmap-and-quality.md](08-roadmap-and-quality.md) ссылаются на ADR-0011
  и этот документ; новых крейтов/приложений/конфигов/реестра skills нет.
- **Маленькие проверки на будущее**: наблюдение (запросы/трасса/подписки) не
  меняет `state_hash` и не потребляет RNG; `request_id` идемпотентен только в
  сессии; `TraceDropped`/`FrameGap` честны; относительные ссылки skills валидны.

> **Актуализация (VIT-41/104/153):** локальный read-only MCP адаптер реализован в
> `crates/vitagene-mcp` и расширен на v2.1 запросы (14 read-only tools;
> capability filtering, ingress limits, opt-in sidecar policy/quota).
> `GetTraceV2` честно `Unavailable` без read-only подписки; mutation/network
> tools по-прежнему не входят в режим по умолчанию. Отдельный явный локальный
> лабораторный режим `--control` (+ operator opt-in `--auto-approve`) с
> управлением временем, сценариями, v2-интервенциями и checkpoints зафиксирован
> в [ADR-0024](adr/0024-mcp-autonomous-lab-control.md); сетевой listener,
> удалённый доступ и управление живым desktop-миром не добавлены.
>
> **Актуализация (VIT-173):** в том же явном `--control` режиме добавлены
> session-scoped event subscriptions/watchers (`subscribe_events`,
> `list_event_subscriptions`, `unsubscribe_events`, `poll_events`,
> `wait_events`) с событиями `SimHost::drain_events()`/`lost_event_count()`
> (мутации, рождения/деления, смерти, `StateChanged`, VFX/checkpoint-события),
> синтетическими `extinction`/`world_change`/`event_gap` и порогами
> популяции (edge-triggered, `cooldown_ticks`, per-tick реконструкция `cells`).
> Очереди подписок — только in-memory, bounded и session-scoped: durable
> истории событий нет; `event_query` как durable-история по-прежнему
> отклонён. Проактивные push идут кастомным MCP-уведомлением
> `notifications/vitagene/event` (best-effort; `poll_events`/`wait_events`
> авторитетны). Подписки наблюдательны и не меняют мир, RNG или
> `state_hash`.

## 15.2. Карта SYN-0…SYN-7 → существующие этапы и бэклог

| Этап Synapse | Решение | Где в Vitagene |
| --- | --- | --- |
| **SYN-0** Agent-ready Application API | В основном уже покрыт Simulation Gateway v1; второй Application API не создаётся | `vitagene-protocol::sim`, [sim-protocol-v1.md](protocol/sim-protocol-v1.md), ADR-0008 |
| **SYN-1** Read-only MCP | Отложен до этапа 3 и расширений query/DTO; тогда — тонкий локальный stdio/local-headless адаптер, read-only по умолчанию | После этапа 3; запросы `0x100B..` из бэклога, новые DTO — отдельными задачами |
| **SYN-2** Skill Pack v1 | Вместо 50 skills и реестра — три проектных developer-skill сейчас | `.opencode/skills/vitagene-*` |
| **SYN-3** Developer Diagnostics | Существующие тесты/CLI + conformance ISA; отдельный диагностический сервис не нужен | `cargo test`, `vitagene-headless`, `vitagene-genome::isa`, skill `vitagene-genevm-debugging` |
| **SYN-4** Genome Lab & Intervention | После протокола v2 и persistence P2; черновики/ревизии уже в docs/13, команды зарезервированы | [13-debugger-contract.md](13-debugger-contract.md), backlog VIT-18/VIT-23, отдельный ADR |
| **SYN-5** Scientific Automation | Не новая программа: научный протокол и local-first Research Grid | VIT-20 (`docs/11`), VIT-36 (Research Grid) |
| **SYN-6** Interactive AI Interfaces (MCP Apps) | Отложено/отклонено сейчас | Не входит в UI-границы docs/06 |
| **SYN-7** Nexus & Autonomous Research | Припарковано после этапа 8 вместе с Nexus | VIT-37, [14-nexus-decisions.md](14-nexus-decisions.md) |

## 15.3. Отложено и отклонено

Отклонено сейчас: удалённый HTTP/QUIC/mTLS-сервер и always-on сервер, Nexus
Gateway, MCP Apps, Skill Registry/trust-install, 50 skills, живые mutation tools,
универсальные setters, `event_query` как durable-история, AI Activity Panel и
«MCP Server Online», многоагентная лаборатория, новые крейты/приложения
(`vitagene-synapse`, `vitagene-mcp`, `vitagene-agent-skills`, `apps/mcp-server`),
`configs/synapse`, корневой `skills/` и новый набор ADR.

Отложено: `snapshot_token`/leases и семантика курсоров v1; `ActorId`, durable
`IdempotencyKey`/`ProposalId`/`ApprovalReference` (протокол v2); внешние
интервенции (`InjectGenome`/`EditEnvironment`/`ReplaceGenome`;
`ReplaceGenomeResetVm` — отдельный ADR); sandbox-команды и single-instruction
stepping; реестр skills/установка; хранение промптов (промпты не хранятся в
мире); удалённый стриминг `SimFrame`; Virtual Cluster/replay proof.

## 15.4. Закрытые Open Questions

| Вопрос черновика | Ответ по репозиторию |
| --- | --- |
| Есть ли Application API? | Да, Simulation Gateway v1 (`vitagene-protocol::sim`) + scheduler; отдельный «Application API» не создаётся |
| Есть ли snapshot-ссылки? | Да, `SnapshotRefV1 { world_epoch, branch_id, tick, revision, snapshot_token? }`; токен непрозрачен, leases/семантика — позже |
| Есть ли `ActorId` у команд? | Нет; в wire v1 отсутствует, появится только в протоколе v2/extension как внешний контекст |
| Есть ли ISA и ассемблер? | Да: `crates/vitagene-genome/src/isa.rs` (45-op ISA v1), `asm.rs`, VGEN v1; копировать таблицы в skills не нужно |
| Удалённый доступ сейчас? | Отклонён; только локальный адаптер позже |
| Хранить ли промпты? | Нет; промпты/сценарии не входят в checkpoint, replay или state_hash |
| Как подтверждаются live-интервенции? | Только доверенный локальный UI, привязка к content hash, одноразово и с истечением |
| Менять ли `.vgo`/`ObjectKind` под агентские данные? | Нет; audit/policy/квоты/артефакты — в sidecar-хранилищах |

## 15.5. Аудит чисел и терминов

- **Трасса:** 30 Гц × 32 инструкции × 1000 клеток = 960 000 записей/с; при
  ~64 Б/запись это ≈ 61.44 МБ/с (десятичных) — неограниченный поток невозможен.
  Нужны фильтры и кольцо: v1 `TraceFilterV1` — до 16 клеток и 128 генов; ring
  default 16 384, max 262 144; переполнение — `TraceDropped` (честно, без склейки);
  `GetTrace` — страницами.
- **Пагинация:** v1 `PageRequestV1` — default 256, max 4096 (в черновике MCP
  предлагались default 50 / max 500). Адаптер соблюдает лимиты v1.
- **Кадры:** `SimFrameV1` v1 — только `Full`, лимиты 32 MiB / 131 072 клетки
  (и 262 144 связей, 256 тайлов). Потоковая передача 1M клеток удалённо
  невозможна — отдельный ADR (Delta/пространственный стриминг).
- **Термины:** ISA v1 — **45 инструкций** (не 41 из черновика/C1); эфемерная
  эпоха шлюза — **`world_epoch`** (не `execution_epoch`), она не входит в
  `state_hash`/checkpoint/RNG.

## 15.6. Карта возможностей v1 → read-only инструменты

| Область | Реализовано в wire v1 | Что возможно read-only / пробел |
| --- | --- | --- |
| Discovery | `GetCapabilities` (версии, лимиты, `supports_*`) | Версии/лимиты — да; session/permissions/quota — sidecar, не в v1 |
| Мир | `GetWorldSummary` (state, counts, birth depth) | Сводка — да; config/seed/rules/fields/metrics/milestones/diff — `Unavailable` |
| Клетки | `GetCell`, `GetCells` (bounds + page) | Поля `CellDetailsV1` — да; VM state, sensors, actions/resolution, ledger, history, ancestry — `Unavailable` |
| Геномы | `GetGenome`, `DisassembleGenome` | Чтение/дизассемблер — да; библиотеки/мутации/история — backlog |
| Трасса/отладка | `SubscribeTrace`, `UnsubscribeTrace`, `GetTrace`, `SetBreakpoint`, `RemoveBreakpoint` | Наблюдение — да; gaps в `TraceEntryV1` (см. docs/13), `GetCellVm`/sensors, sandbox, single-step — `Unavailable` |
| Кадры | `SubscribeFrames`, `RequestKeyframe` (`Full`) | Наблюдение — да в лимитах 32 MiB/131 072 клеток; удалённый стриминг — отдельный ADR |
| Checkpoints | `GetCheckpoints`, `GetCheckpoint`, `GetJob` + `Save`/`Restore`/`Fork` | Чтение статусов — да; Save/Restore/Fork — управляющие, не read-only |
| Управление миром | `Play`, `Pause`, `Step`, `SetSpeed`, `CancelStep` | Не read-only; только через policy/подтверждение, не по умолчанию |
| Поля/аналитика/события | Нет `GetField`, `GetAnalytics`, `GetMilestones`, `GetLineage`, `GetOrganism`, `event_query` | `Unavailable`; durable-история событий отклонена (журнал — только внешние входы) |
| Интервенции/эксперименты | Команды зарезервированы, sandbox-команд нет | `Unavailable` до протокола v2 + ADR + persistence P2 |

## 15.7. Проверки и ссылки

- Канонические контракты: [protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md),
  [13-debugger-contract.md](13-debugger-contract.md),
  [persistence-spec.md](persistence-spec.md),
  [protocol/save-format-v1.md](protocol/save-format-v1.md).
- Решения: [ADR-0008](adr/0008-simulation-gateway-v1.md),
  [ADR-0010](adr/0010-distribution-ready-invariants.md),
  [ADR-0011](adr/0011-synapse-agent-access-and-skills.md).
- Проектные skills: [genevm-debugging](../.opencode/skills/vitagene-genevm-debugging/SKILL.md),
  [determinism](../.opencode/skills/vitagene-determinism/SKILL.md),
  [persistence-validation](../.opencode/skills/vitagene-persistence-validation/SKILL.md).
- При возврате к Synapse перепроверить актуальную редакцию MCP/Skills и не
  считать примеры из `Vitagene mcp.md` существующими типами протокола.

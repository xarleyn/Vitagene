# Матрица совместимости протоколов Vitagene

- **Статус:** исследовательский документ (не ADR и не нормативный контракт; не заменяет
  [docs/protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [docs/protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [docs/protocol/save-format-v1.md](../protocol/save-format-v1.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md) и
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md)).
- **Дата среза:** 2026-12-19.
- **Область:** совместимость клиентов, потребителей и продюсеров вокруг Simulation Gateway
  v1, расширения v2, форматов персистентности v1 (`.vgo`/`.vgs`/`ManifestV1`), Run
  Manifest, replay-журнала и границы MCP (VIT-41). Разбираются версии, handshake и
  capability negotiation, поведение при несовпадении major/minor, таблица совместимости
  сообщений, сценарии несовместимости, правила тестирования, открытые вопросы и
  зависимости.
- **Связанные канонические документы:**
  [02-architecture.md](../02-architecture.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [12-big-research-decisions.md](../12-big-research-decisions.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md),
  [16-game-modes-and-scenarios.md](../16-game-modes-and-scenarios.md),
  [persistence-spec.md](../persistence-spec.md),
  [ADR-0005](../adr/0005-persistence-cas-and-vgs.md),
  [ADR-0010](../adr/0010-distribution-ready-invariants.md),
  [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md).
- **Соседние исследования:**
  [mcp-and-agent-host.md](mcp-and-agent-host.md),
  [threat-model.md](threat-model.md),
  [agent-budget-quota-policy.md](agent-budget-quota-policy.md).

## 0. Обозначения статусов и границы анализа

В документе используются пометки:

| Пометка | Значение |
| --- | --- |
| **Есть** | Механизм, формат или проверка уже реализованы в репозитории и/или покрыты тестом |
| **План** | Отложенный/будущий контур, зафиксированный в ADR, доке или карточке (VIT-41, VIT-42, VIT-44, VIT-54, VIT-65 и т. п.), но ещё не реализованный |
| **Пробел** | Поведение не зафиксировано, не реализовано или проверяется только частично |
| **Предлагается** | Рекомендация этого документа; не выдаётся за существующую возможность |

Вне границ анализа: сетевой транспорт, аутентификация и удалённый сервер (отклонены
[ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)); детальное
устройство GeneVM/генома (только версии, влияющие на совместимость контрактов);
угрозы и политика доступа (см. [threat-model.md](threat-model.md)); бюджеты и квоты
(см. [agent-budget-quota-policy.md](agent-budget-quota-policy.md)).

Ключевое различие всего документа: **версия протокола/схемы** (несовпадение —
ошибка декодирования или `UnsupportedVersion`), **доступность операции** (сообщение
известно кодеку, но хост её не реализует или capability-флаг `false`) и **состояние
мира/сессии** (устаревшая эпоха, ревизия, снапшот, конфликт `request_id`). Эти три
оси не смешиваются.

## 1. Краткий вывод

1. **Сейчас в Vitagene один рабочий wire-протокол — Simulation Gateway v1**
   (`SimMessageV1`: kind `1..4`, schema `1`; конверт запроса `protocol_major=1`,
   `protocol_minor=0`). Реальные клиенты: GPUI `SimBridge` в `apps/desktop` и
   headless-инструменты/тесты; `apps/headless` пока использует планировщик напрямую,
   а не wire шлюза. **Есть**
2. **v2 extension (`SimV2Message`, `protocol_major=2`, kind `0x0201`/`0x0202`,
   request types `0x3001..=0x3003`) реализован только на уровне DTO/кодека,
   golden-фикстур и тестов `vitagene-protocol::sim_v2`.** Обработки в `SimHost`/
   `SimBridge`, sidecar/policy-хранилища, UI и MCP нет. **Есть** (кодек) / **План**
   (хост и клиенты, VIT-42/VIT-65)
3. **v1 и v2 намеренно несовместимы на одном wire:** v1-декодер отклоняет v2-кадры как
   `UnknownMessageKind`, v2-декодер отклоняет v1-кадры; общего мультиплексирования,
   переговоров версий или downgrade нет. **Есть**
4. **Строгая версионность v1:** любой `protocol_minor != 0`, `message_schema_version != 1`,
   неизвестный kind/тип сообщения, зарезервированный ID или trailing bytes дают
   типизированную ошибку. «Пропуск неизвестных опциональных полей по minor» в
   бинарном wire v1 не поддерживается. **Есть**
5. **Handshake отсутствует:** каждый запрос самодостаточен по версии; `GetCapabilities`
   — обычный запрос-ответ, а не предварительное рукопожатие. Клиент может узнать лимиты
   и флаги только отправив `GetCapabilities` (или зная их из спецификации). **Есть**
6. **`CapabilitiesV1` — не переговорный и не полный:** он не содержит сессий, прав,
   квот, v2-возможностей; флаги `supports_breakpoints`/`supports_trace` в stage-3
   `SimHost` честно возвращаются как `false`, хотя `CapabilitiesV1::v1()` объявляет
   `true`, а кодеки соответствующих сообщений существуют. **Пробел / требует
   дисциплины клиента**
7. **Бинарный кодек строгий позиционный, без serde:** все поля обязательны в
   фиксированном порядке; опциональность выражена явным тегом `option` (`0`/`1`);
   неизвестных «лишних» полей в бинарном формате нет — любая лишняя длина даёт
   `TrailingBytes`/`LengthMismatch`, неизвестный enum-вариант — `InvalidEnumValue`.
   **Есть**
8. **JSON-контуры неоднородны:** Run Manifest (`schema="vitagene.run-manifest"`,
   `schema_version=1`) только сериализуется и пока не имеет ридера; CLI-сценарий
   использует `serde(deny_unknown_fields)` и не версионирует схему; у Manifest
   `runtime` — опциональный хвостовой блок (опускается `--no-timing`, вывод
   побайтово детерминирован). **Пробел** (нет политики чтения Manifest и схемы
   сценария)
9. **Персистентность v1 уже разделяет обязательные и опциональные неизвестные
   секции:** неизвестный `required` kind или неподдерживаемая версия обязательной
   секции — ошибка; неизвестная опциональная секция или её неподдерживаемая версия
   пропускаются; `.vgo` strict-заголовок; `.vgs` reject-ит неизвестный major/flags.
   **Есть**
10. **Replay-совместимость — отдельная ось** (`ReplayCompatibility`: engine build,
    ruleset hash, ISA version, determinism profile → `ExactReplay` / `SnapshotOnly` /
    `Incompatible`), не привязанная к версии wire-протокола. **Есть** (механизм
    сравнения) / **Пробел** (связь с версиями протокола/схемы в журнале)
11. **MCP (VIT-41) — отдельный внешний протокол со своей date-версией и
    negotiation;** его версия `2026-07-28` и ошибки вроде
    `UnsupportedProtocolVersionError` (`-32022`) нельзя смешивать с `SimRequestV1`.
    Адаптер планируется read-only, через headless `SimHost`, с `Unavailable` для
    отсутствующих данных. **План**

## 2. Участники: клиенты, потребители, продюсеры

| Участник | Где находится | Роль | Что использует | Статус |
| --- | --- | --- | --- | --- |
| `SimHost` / планировщик | `crates/vitagene-scheduler/src/host.rs`, `SimBridge`/`SchedulerBackend` | Продюсер ответов, событий, кадров; авторитет состояния | `SimRequestV1` → `SimReplyV1`; `SimEventBatchV1`/`SimFrameV1`; `GetCapabilities` | **Есть** |
| GPUI desktop | `apps/desktop/src/sim_bridge.rs` (`SimBridge`, `SchedulerBackend`) | Клиент v1; потребитель кадров/результатов/ошибок | Команды `Play/Pause/Step/SetSpeed`, `SubscribeFrames/RequestKeyframe`; запросы `GetWorldSummary/GetCell/GetCells/GetGenome/DisassembleGenome/GetCapabilities`; `SimFrameV1` | **Есть** |
| Headless CLI + Run Manifest | `apps/headless/src/main.rs`, `manifest.rs` | Запуск мира, продюсер Run Manifest и replay-сводки; сейчас не wire-клиент шлюза | Прямой вызов планировщика/ядра; JSON-сценарий; `RunManifest` (`vitagene.run-manifest`, schema 1) | **Есть** (CLI/Manifest) |
| `vitagene-protocol` тесты и golden-фикстуры | `crates/vitagene-protocol/tests/` | Эталонный потребитель/производитель байтов для всех кодеков | `SimMessageV1`, `SimV2Message`, `ManifestV1`, `.vgo`/`.vgs`, фикстуры | **Есть** |
| Персистентность | `crates/vitagene-persistence`, форматы в `vitagene-protocol` | Продюсер/потребитель `.vgo`, `.vgs`, `ManifestV1`, `ObjectKind 1..=14` | Секции `schema_version=1`; `required`/optional | **Есть** (P0/P1); P2–P4 — **План** (VIT-23/53/59) |
| Replay | `crates/vitagene-replay` | Продюсер/потребитель журнала внешних входов и `ReplayCompatibility` | `InputRecord` (заголовок 32 Б оценки), `ReplayCompatibility`, `CompatibilityReport` | **Есть** (журнал/сравнение); runner — **План** |
| Read-only MCP adapter | Пока кода нет | Будущий клиент headless `SimHost` и MCP-сервер для агентов | Только read-only подмножество `SimQuery`; MCP `2026-07-28` | **План** (VIT-41) |
| ASP.NET server | `apps/server/` | Заглушка вне Cargo workspace; сейчас только `GET /health` | Будущая тонкая обёртка над `vitagene-protocol`/CLI; ядро остаётся Rust/headless | **План** |
| Genome Debugger/Lab UI | Будущий UI | Клиент v1 DTO/трассы и будущих DTO; честные `Unavailable` | v1 trace/breakpoint сообщения (хост пока не реализует) + будущие `GetCellVm`/`Sensors` | **План** (VIT-44, VIT-54) |
| Внешние интервенции/провенанс | Будущие потребители v2 | Продюсер/потребитель `SimV2Message`, sidecar-провенанса | `ProposeIntervention`/`ApproveProposal`/`ExecuteIntervention`; `ProvenanceRecordV1` | **План** (VIT-42/VIT-65) |
| Диагностика/read-only API | Будущие инструменты и тесты | Потребитель отчётов/`Unavailable`-контракта | Run Manifest, Semantic LOD, ISA conformance | **План** (VIT-43) |

**Топология сейчас:** desktop общается с `SimHost` через `SimBridge`
(`SchedulerBackend`, in-process транспорт); headless CLI запускает симуляцию и
пишет Run Manifest, не открывая сетевой/Gateway-канал; персистентность и replay
используются как библиотеки и файлы. Сетевого сервера и MCP-адаптера пока нет.

## 3. Независимые пространства версий

Версии намеренно независимы: изменение одной не обязано менять другую
([sim-protocol-v1.md §2](../protocol/sim-protocol-v1.md),
[save-format-v1.md §7](../protocol/save-format-v1.md)).

| Уровень / контракт | Константа или поле | Текущее значение | Где проверяется | Ошибка при несовпадении |
| --- | --- | --- | --- | --- |
| Кадрирование `SimMessageV1` | `kind: u16`, `schema_version: u16` | kind `1=Request, 2=Reply, 3=EventBatch, 4=Frame`; `SIM_MESSAGE_SCHEMA_VERSION_V1=1` | `SimMessageV1::decode` | `ProtocolError::UnknownMessageKind`; `UnsupportedMessageSchemaVersion { message: "sim.message", version }` |
| Протокол шлюза v1 | `SimRequestV1.protocol_major/minor` | `1.0` (`SIM_PROTOCOL_MAJOR_V1=1`, `SIM_PROTOCOL_MINOR_V1=0`) | энкодер/декодер запроса; `SimHost::handle_request` | кодек: `UnsupportedProtocolVersion { major, minor }`; хост: `Rejected` + `SimErrorCode::UnsupportedVersion` |
| Схема кадра | `SimFrameV1.schema_version` | `SIM_FRAME_SCHEMA_VERSION_V1=1` | decode/validate кадра | `UnsupportedMessageSchemaVersion { message: "sim.frame", version }` |
| Схема события | `event_schema_version` в каждом событии | `SIM_EVENT_SCHEMA_VERSION_V1=1` | decode события | `UnsupportedMessageSchemaVersion { message: "sim.event", version }` |
| Протокол v2 extension | `SimV2Request`/`SimV2Reply` major/minor; `SimV2Message` kind/schema | major `2`, minor `0`; kind `0x0201 Request`, `0x0202 Reply`; `SIM_V2_MESSAGE_SCHEMA_VERSION=1` | кодеки `sim_v2.rs` | `UnsupportedProtocolVersion`; `UnsupportedMessageSchemaVersion { message: "sim_v2.message", version }`; `UnknownMessageKind` |
| Схема провенанса v2 | `SIM_V2_PROVENANCE_SCHEMA_VERSION` | `1` (домен `VGV2PROP1`) | кодек/валидация `ProvenanceRecordV1` | типизированная ошибка кодека |
| `.vgo` конверт | `envelope_version`, `codec`, `flags`, `object_kind` (`u16`), `schema_version` секции | envelope `1`, codec `1` (Zstd), flags `0`, `ObjectKind 1..=14`, schema `1` | `vgo.rs`, `manifest.rs`, `snapshot.rs`, `VersionRegistry::V1` | `UnsupportedEnvelopeVersion`, `UnsupportedCodec`, `UnsupportedFlags`, `UnknownObjectKind`, `UnknownRequiredSectionKind`, `UnsupportedSchemaVersion { kind, version }`, `InvalidSchemaVersionZero` |
| `ManifestV1` снапшота | `schema_version`, `snapshot_schema_version` | оба `1` (`V1_SCHEMA_VERSION`) | `ManifestV1::validate`, decode | `UnsupportedSchemaVersion`, `UnsupportedSnapshotSchemaVersion` |
| `.vgs` контейнер | `major`, `minor`, `flags`; `VGIX` index version; footer | major `1`, minor `0`, flags `0`; index version `1`; footer `VGSEND01` | `VgsHeader::decode`, `VgsIndex::decode`, reader | `ProtocolError::InvalidVgs` (неизвестный major/flags/index version) |
| Run Manifest | `schema`, `schema_version`; `engine.protocol_schema_version`, `engine.sim_protocol` | `"vitagene.run-manifest"`, `1`; `"sim-protocol-v1"`, `1` | только сериализация (`serde::Serialize`); ридера нет | **Пробел:** политика чтения не зафиксирована (см. §5.3) |
| Replay-совместимость | `ReplayCompatibility { engine_build_id, ruleset_hash, isa_version, determinism_profile }` | значения конкретного запуска; ISA v1 | `ReplayCompatibility::compare` | `CompatibilityReport` с `ReplayMode::Incompatible`/`SnapshotOnly`/`ExactReplay` и списком `CompatibilityMismatch` |
| Геном / ISA | `GenomeRefV1.isa_version`, `isa_version` в `ReplayCompatibility` | ISA v1 | хост ищет геном по `isa_version` + digest; replay сравнивает `isa_version` | `NotFound` (геном с другой ISA не найден), `IsaVersion` mismatch в replay |
| MCP (внешний) | date-версия спецификации MCP | `2026-07-28` (предыдущая `2025-11-25`) | MCP-клиент/сервер, `server/discover`, `_meta` | `UnsupportedProtocolVersionError` (`-32022`); **не связано** с версиями Vitagene |

## 4. Матрица «клиент × версия/сообщение»

### 4.1. Сводная матрица по контрактам

| Клиент / участник | Gateway v1 (запросы/ответы) | Gateway v1 events/frames | v2 extension | Persistence v1 (`.vgo`/`.vgs`/Manifest) | Run Manifest JSON | Replay compat | MCP `2026-07-28` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GPUI desktop `SimBridge` | **Есть:** Play/Pause/Step/SetSpeed, SubscribeFrames/RequestKeyframe; GetWorldSummary/GetCell/GetCells/GetGenome/DisassembleGenome/GetCapabilities | **Есть:** `SimFrameV1` Full, проверка валидности/идентичности/монотонности, `FrameGap` → `RequestKeyframe`; Delta отклоняется | Нет | Нет: Save/Restore/Fork/Save-команды не подключены, хост отвечает отказом | Не читает | Не использует | Нет |
| Headless CLI / Run Manifest | Прямой вызов планировщика, не wire v1 | Не использует | Нет | Косвенно: replay-сводка в Manifest; `.vgo/.vgs` — через крейты | **Продюсер** (`Serialize`); ридера нет | **Продюсер** сводки журнала; сравнение — библиотека | Нет |
| `vitagene-protocol` тесты/harness | **Есть:** roundtrip/golden/negative для всех v1 типов | **Есть:** `EventBatch`, `Frame`; `Mutation` отклоняется | **Есть:** `SimV2Message`, все DTO, 3 golden-фикстуры, proptest | **Есть:** `ManifestV1`, `.vgo`/`.vgs` фикстуры и валидация | Косвенно (JSON тесты CLI) | Не основной предмет | Нет |
| Read-only MCP adapter (VIT-41) | **План:** только read-only `SimQuery`, состав в VIT-41; мутирующие команды исключены | **План:** без push-канала; отсутствующие данные — `Unavailable` | Нет (до VIT-42 и отдельного ADR) | Только через разрешённые read-only запросы, без прямого доступа к файлам/CAS/SQLite | **План:** может использовать как источник диагностики (VIT-43) | Нет | **План:** stdio, сервер MCP |
| ASP.NET server (`apps/server`) | Нет; заглушка `GET /health` | Нет | Нет | Нет | Нет | Нет | Нет |
| Genome Lab/Debugger UI (VIT-44) | **План:** v1 DTO/трасса + будущие `GetCellVm`/`Sensors`/`GetField` (VIT-54) | **План:** trace/breakpoint потоки; хост пока не реализует | Нет (до одобрения UI/диффа) | План | План | Нет | Нет |
| Внешние интервенции (VIT-42/VIT-65) | Нет | Нет | **План:** `SimV2Message`/`SimV2Request`/`SimV2Reply` | План: durable checkpoint-before/after, sidecar | Нет | Нет | Нет (запрещены как мутирующие до отдельного решения) |
| Будущие диагностические инструменты (VIT-43) | **План:** read-only запросы/отчёты | План | Нет | План | **План:** чтение и проверка `schema_version` | План | План/через MCP |

### 4.2. Матрица по группам сообщений v1

| Группа | ID | Сообщения | Desktop `SimBridge` | Headless/Manifest | Protocol tests | MCP VIT-41 (план) | ASP.NET server |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Управление воспроизведением | `0x0001..=0x0005` | `Play`, `Pause`, `Step`, `SetSpeed`, `CancelStep` | **Есть** для `Play`/`Pause`/`Step`/`SetSpeed`; `CancelStep` поддержан кодеком и хостом, но публичного метода bridge нет | Не использует | **Есть** | Нет (мутирующие) | Нет |
| Персистентность/ветки | `0x0006..=0x0008` | `Save`, `Restore`, `Fork` | Нет; хост отклоняет (`InvalidState`/`Busy`/`CheckpointUnavailable`) | Не использует | **Есть** (кодек) | Нет (мутирующие) | Нет |
| Кадры | `0x0009..=0x000A` | `SubscribeFrames`, `RequestKeyframe` | **Есть** | Не использует | **Есть** | Нет | Нет |
| Трасса/брейкпоинты | `0x000B..=0x000E` | `SubscribeTrace`, `UnsubscribeTrace`, `SetBreakpoint`, `RemoveBreakpoint` | Нет; хост отклоняет (`InvalidState`) | Не использует | **Есть** (кодек) | Нет (только чтение) | Нет |
| Сводка/клетки/геном | `0x1001..=0x1005` | `GetWorldSummary`, `GetCell`, `GetCells`, `GetGenome`, `DisassembleGenome` | **Есть** | Не использует | **Есть** | **План** (read-only) | Нет |
| Чекпоинты/задания | `0x1006..=0x1008` | `GetCheckpoints`, `GetCheckpoint`, `GetJob` | Нет | Не использует | **Есть** (кодек) | **План** (с честными `Unavailable` при отсутствии) | Нет |
| Возможности | `0x1009` | `GetCapabilities` | **Есть** (тест/инспекция bridge) | Не использует | **Есть** | **План** (read-only) | Нет |
| Трасса (чтение) | `0x100A` | `GetTrace` | Нет | Не использует | **Есть** (кодек); хост отвечает `NotFound` | **План** (при появлении трассы) | Нет |
| События | `0x2001..=0x200B` | `CellBorn`…`StateChanged`; `Mutation=0x2003` зарегистрирован без кодека | События не являются основным каналом bridge; кадры идут отдельно | Не использует | **Есть** (payload-ы; `Mutation` → `UnsupportedMessageType`) | Нет (push-канал не планируется) | Нет |
| Кадры/батчи | kind `3`, `4` | `SimEventBatchV1`, `SimFrameV1` (Full) | **Есть** (кадры) | Не использует | **Есть** | Нет | Нет |
| Резерв v1 | `0x000F..=0x0FFF`, `0x100B..=0x1FFF`, `0x200C..=0x2FFF` | Не реализованы | Не отправляет | — | **Есть** (отклоняются) | Нет | Нет |
| v2 extension | kind `0x0201/0x0202`, request types `0x3001..=0x3003` | `ProposeIntervention`, `ApproveProposal`, `ExecuteIntervention` | Нет | Нет | **Есть** (кодек/тесты/фикстуры) | Нет | Нет |
| Резерв v2 | `0x3004..=0x3FFF` | — | — | — | **Есть** (`UnknownMessageType`) | — | — |

**Артефакты (продюсер → потребители):**

| Артефакт | Продюсер | Потребители |
| --- | --- | --- |
| `SimRequestV1` / `SimReplyV1` | клиент / `SimHost` | `SimHost` / клиент (`SimBridge`, будущий MCP) |
| `SimFrameV1` / `SimEventBatchV1` | `SimHost` | `SimBridge`, будущие UI/инструменты |
| `SimV2Request`/`SimV2Reply`/`ProvenanceRecordV1` | будущий v2-хост/агент | будущие клиенты/аудит (VIT-42/VIT-65) |
| `.vgo`/`.vgs`/`ManifestV1` | `vitagene-persistence` | `vitagene-persistence`, replay/checkpoint-раннер (VIT-23) |
| Run Manifest JSON | `apps/headless` | человек, будущие диагностические инструменты (VIT-41/43) |
| Replay-журнал и `ReplayCompatibility` | `vitagene-replay`/планировщик | replay-раннер, CI-проверки, человек |
| MCP JSON-RPC | будущий MCP adapter | внешние агенты/клиенты MCP |

## 5. Поля сообщений: обязательные, опциональные, версионируемые; неизвестные поля

### 5.1. Бинарный wire: строгий позиционный кодек

- Кодирование каноническое: little-endian, фиксированная ширина целых (включая `u128`
  через `Encoder::write_u128`/`Decoder::read_u128`), `option` — тег `0`/`1`, строки и
  массивы — `u32` длина/количество, без padding; trailing bytes отклоняются.
- **serde в wire-форматах не используется:** нет `#[serde(default)]`, нет
  `skip_serializing_if`, нет «неизвестных полей» как категории. Если в сообщение
  добавили байты, старый декодер их не пропустит: он прочитает следующее поле не там
  или вернёт `TrailingBytes`/`LengthMismatch`/`InvalidPayload`.
- Опциональные поля явные: `expected_tick: Option<u64>`, `expected_revision:
  Option<u64>`, `accepted_at_tick/applied_at_tick/effective_from_tick: Option<u64>`,
  `snapshot_token: Option<…>`, `skill: Option<SkillRefV1>` и т. д. Отсутствие
  кодируется тегом `0`, а не пропуском поля.
- Неизвестные значения перечислений (`enum`) отклоняются (`InvalidEnumValue`) или
  `UnknownMessageType`/`UnknownMessageKind`; зарезервированные ID v1 (например,
  `0x000F`, `0x100B`, `0x200C`) явно не принимаются кодеком; `0x2003 Mutation`
  зарегистрирован, но его payload-кодек отсутствует и декодирование даёт
  `UnsupportedMessageType`.
- Ошибки кодека (`ProtocolError`) и доменные ошибки шлюза (`SimErrorV1` /
  `SimErrorCode`) разделены: первые означают «байты/версия/схема несовместимы»,
  вторые приходят в валидном `SimReplyV1` со статусом `Rejected`/`Failed`.

### 5.2. Конверты и поля с точки зрения совместимости

**`SimRequestV1`:**

| Поле | Тип | Присутствие | Роль для совместимости |
| --- | --- | --- | --- |
| `protocol_major`, `protocol_minor` | `u16`, `u16` | обязательные, фиксированы `1`, `0` | Версия шлюза; иной major/minor → ошибка кодека/хоста |
| `request_id` | `u128` | обязательное | Корреляция и идемпотентность; пара `(session_id, request_id)` кэшируется хостом |
| `session_id` | `u128` | обязательное | Идентификатор сессии клиента; входит в ключ идемпотентности |
| `world_id` | `[u8;16]` | обязательное | Неизвестный мир → `Rejected`/`NotFound` |
| `branch_id`, `world_epoch`, `revision` | `[u8;16]`, `u64`, `u64` | обязательные | Идентичность ветки/эпохи/ревизии; расхождение → `StaleEpoch` (retryable) |
| `expected_tick`, `expected_revision` | `Option<u64>` | опциональные | Оптимистичная проверка состояния → `StaleSnapshot`/`RevisionConflict` (retryable) |
| `message_type` + `payload` | `u16` + типизированный payload | обязательные | Определяют команду/запрос; неизвестный ID → `UnknownMessageType` |

**`SimReplyV1`:**

| Поле | Тип | Присутствие | Роль для совместимости |
| --- | --- | --- | --- |
| `request_id` | `u128` | обязательное | Эхо запроса; клиент обязан сопоставить с ожидающим запросом |
| `message_type` | `u16` | обязательное | Эхо типа; `Result` должен быть совместим с типом |
| `world_epoch`, `branch_id`, `revision` | `u64`, `[u8;16]`, `u64` | обязательные | `SimBridge` обновляет/сбрасывает локальную идентичность по ответу |
| `status` | `u16` (`SimStatus`) | обязательное | `Accepted=1`, `Applied=2`, `InProgress=3` (в v1 не порождается), `Completed=4`, `Rejected=5`, `Cancelled=6`, `Failed=7` |
| `accepted_at_tick`, `applied_at_tick`, `effective_from_tick` | `Option<u64>` | опциональные | Тики принятия/применения/вступления в силу |
| `body_tag` + `body` | `u8` (`0 Empty, 1 Result, 2 Error`) + тело | обязательные | `Rejected`/`Failed` обязаны нести `Error`; остальные — `Empty`/`Result`; несовместимый `Result` → `InvalidPayload` |

**`SimErrorV1`:** `code: SimErrorCode`, `retryable: bool`, `detail: String ≤512 Б`.
`detail` — человекочитаемый текст, **не контракт совместимости**; клиенты ветвятся по
`code`/`retryable`, а не по строке.

**`CapabilitiesV1`:** версии (`protocol_major/minor`, `message_schema_version`,
`frame_schema_version`, `event_schema_version` — обязаны быть v1), лимиты
(`max_step_count`, `default_page_limit`, `max_page_limit`, `max_trace_cells`,
`default_trace_ring_capacity`, `max_trace_ring_capacity`, `max_frame_cells`,
`max_frame_bytes`) и флаги (`supports_delta_frames`, `supports_intra_instruction_step`,
`supports_breakpoints`, `supports_trace`). `CapabilitiesV1::validate()` требует
v1-версии, согласованные границы и `delta=false`, `intra=false`.

**`SimV2Request`/`SimV2Reply`:** версии `2.0`/schema `1`; в запросе добавлены
`claimed_actor: ActorId` и `skill: Option<SkillRefV1>`; ошибка — `SimV2ErrorV1` с
пространством кода `Core(SimErrorCode)` или `Extension(SimV2ExtensionCode 1..=10)`.
Провенанс версионируется отдельно (`SIM_V2_PROVENANCE_SCHEMA_VERSION=1`, домен
`VGV2PROP1`). v2 не имеет `CapabilitiesV2`.

### 5.3. JSON-контуры

- **Run Manifest** (`apps/headless/src/manifest.rs`): `schema: "vitagene.run-manifest"`,
  `schema_version: 1`; побайтово детерминирован, кроме опционального хвостового
  `runtime` (опускается `--no-timing`). `engine` содержит `protocol_schema_version: 1`
  и `sim_protocol: "sim-protocol-v1"`; `replay` содержит сводку журнала. Сейчас это
  **только продюсер** (`serde::Serialize`); десериализатора/нормализатора нет, поэтому
  политика чтения неизвестных JSON-полей не проверена кодом. **Предлагается** для
  будущего ридера: (а) проверять `schema` и поддерживаемый `schema_version` (чужой
  major → явная ошибка, не молчаливый разбор); (б) игнорировать неизвестные
  **опциональные** поля (forward compatibility JSON); (в) неизвестные обязательные
  поля/структуры — ошибка; (г) не включать `runtime` в сравнение детерминизма.
  **Пробел**
- **CLI-сценарий** (`apps/headless/src/main.rs`): `ScenarioFile` использует
  `#[serde(deny_unknown_fields)]`; неизвестный ключ → ошибка; отсутствующие поля
  заполняются значениями по умолчанию из `SimConfig::default()`. Поля
  `schema_version`/`protocol_version` нет — сценарий не версионирован. **Пробел**
- **MCP** — JSON-RPC по stdio, но это внешний протокол со своими правилами версий и
  `_meta` (см. [mcp-and-agent-host.md](mcp-and-agent-host.md)); не путать с JSON
  Run Manifest и с бинарным wire шлюза.

### 5.4. Сводка «неизвестное значение / неизвестное поле»

| Контекст | Неизвестное опциональное | Неизвестное обязательное | Неизвестный тип/ID | Неизвестная версия/схема |
| --- | --- | --- | --- | --- |
| Биновый wire v1/v2 (`sim`, `sim_v2`) | Не применимо: опциональность только явным тегом `0`/`1`; лишние байты → `TrailingBytes` | Ошибка декодирования | `UnknownMessageType` / `UnknownMessageKind` / `UnsupportedMessageType` | `UnsupportedProtocolVersion` / `UnsupportedMessageSchemaVersion` |
| `.vgo` секции | Неизвестный `required=false` kind или версия секции пропускаются; `required` — флаг в `SectionDescriptorV1` | `UnknownRequiredSectionKind` / `UnsupportedSchemaVersion` | `UnknownObjectKind` | `UnsupportedEnvelopeVersion`, `UnsupportedSchemaVersion`, `UnsupportedSnapshotSchemaVersion` |
| `.vgs` контейнер | По спецификации: неизвестный minor допустим только при понятных обязательных flags/схемах; текущий кодек v1 отвергает неизвестный flags и major как `InvalidVgs` | Ошибка (`InvalidVgs`/`ProtocolError`) | — | Неизвестный major/flags/`VGIX` version → `InvalidVgs` |
| Run Manifest JSON | **Предлагается:** игнорировать (ридера пока нет) | **Предлагается:** ошибка | — | **Предлагается:** проверять `schema`/`schema_version`; **Пробел** |
| CLI-сценарий JSON | Нет: `deny_unknown_fields` отвергает любой лишний ключ | Ошибка serde | — | Поля версии нет — **Пробел** |
| MCP | По спецификации MCP (`_meta`, capabilities) | По JSON Schema инструмента | JSON-RPC method not found / tool error | `UnsupportedProtocolVersionError` (`-32022`) |

## 6. Handshake, versioning и capability negotiation

### 6.1. Как это устроено в v1 сейчас

- **Предварительного handshake нет.** Ни `Hello`, ни `NegotiateVersion` в реестрах v1
  нет. Каждый `SimRequestV1` несёт `protocol_major=1`, `protocol_minor=0`; кодек
  отказывается кодировать/декодировать запрос с другой версией, а `SimHost` повторно
  проверяет версию и отвечает `Rejected` с `SimErrorCode::UnsupportedVersion`,
  `retryable=false`.
- **`GetCapabilities` — обычный query** (`0x1009`) в том же конверте и с теми же
  правилами версии. Его ответ — `SimReplyResultV1::Capabilities(CapabilitiesV1)`.
  Никакого обязательного «сначала GetCapabilities, потом работа» контракта нет;
  клиент может вызвать его в любой момент (в тестах `SimBridge` так и делает).
- **Флаги возможностей — честный источник истины о поддержке операций.**
  `CapabilitiesV1::v1()` объявляет `supports_breakpoints=true`, `supports_trace=true`,
  но stage-3 `SimHost` возвращает их `false` (трасса/брейкпоинты не реализованы).
  Клиент не должен выводить поддержку из наличия типа в кодеке или из
  `CapabilitiesV1::v1()`; он должен читать фактический ответ `GetCapabilities` и
  обрабатывать `Rejected`/`Unavailable`.
- **Лимиты** (`max_step_count`, page limits, trace ring, frame cells/bytes) — тоже
  только из `CapabilitiesV1`/спецификации; хост может быть строже глобальных
  констант.
- **Чего в `CapabilitiesV1` нет:** сессии/прав/квот (см. [threat-model.md](threat-model.md)),
  информации о v2, о поддержке конкретных query/команд по отдельности, о durable
  checkpoint/restore, о формате `snapshot_token`. Это **Пробел** для будущих
  клиентов (MCP, внешние интервенции).

### 6.2. v2, MCP и будущее

- **v2:** собственных `CapabilitiesV2`/handshake в коде нет; версия строгая (major 2).
  До появления host-исполнения v2 клиенты не должны отправлять v2-сообщения живому
  stage-3 `SimHost` (он их не принимает). **План** (VIT-42/VIT-65).
- **MCP:** версия и возможности клиента/сервера передаются средствами MCP
  (`2026-07-28`: `_meta` `io.modelcontextprotocol/protocolVersion`/
  `clientCapabilities` на каждом запросе, обязательный `server/discover`,
  `UnsupportedProtocolVersionError` `-32022`; в legacy-редакции — `initialize`).
  Это **отдельный слой**: адаптер может поддерживать MCP-версию, не имея v2
  Gateway; и наоборот. Не смешивать коды ошибок и переговоры. **План** (VIT-41)
- **Предлагается для будущих minor/v2:** не вводить неявный «minor-ignore» в
  существующий v1 wire; если понадобится 1.x, зафиксировать явную политику в ADR и
  тестах (что именно можно игнорировать, какие поля опциональны, какой
  capability-флаг это объявляет). Для v2 добавить отдельный capability/query до
  включения host-исполнения.

## 7. Политика несовместимости по слоям

| Слой | Ситуация | Поведение сейчас | Кто обнаруживает | Код/ошибка | Действие клиента |
| --- | --- | --- | --- | --- | --- |
| Wire `SimMessageV1` | Неизвестный kind (например, `9` или v2 `0x0201`) | Отказ декодирования | Кодек получателя | `ProtocolError::UnknownMessageKind` | Не ретраить как есть; зафиксировать несовместимость версий/канала |
| Wire `SimMessageV1` | `schema_version != 1` | Отказ | Кодек | `UnsupportedMessageSchemaVersion { message: "sim.message", version }` | То же; не пытаться угадать layout |
| Wire `SimMessageV1` | Trailing bytes / лишние байты | Отказ | Кодек | `TrailingBytes(n)` (или `LengthMismatch`/`InvalidPayload` по контексту) | Не игнорировать хвост; это признак другой схемы/порчи |
| Конверт v1 | `protocol_major != 1` или `protocol_minor != 0` | Кодек не кодирует/декодирует; `SimHost` отвечает отказом | Кодек / `SimHost` | `UnsupportedProtocolVersion { major, minor }` / `Rejected` + `UnsupportedVersion` (`retryable=false`) | Сообщить о несовместимой версии; не долбить повтором того же запроса |
| Тип сообщения v1 | Неизвестный/зарезервированный command/query ID (`0x000F`, `0x100B`, …) | Отказ декодирования | Кодек | `UnknownMessageType` | Не отправлять; операция недоступна в v1 |
| Событие v1 | `Mutation` (`0x2003`) | Зарегистрирован, но кодека payload нет | Кодек | `UnsupportedMessageType` | Считать событие неподдерживаемым в v1 |
| Событие v1 | Неизвестный event ID (`0x200C..`) | Отказ | Кодек | `UnknownMessageType` | Будущее событие: несовместимый отправитель/версия |
| Ответ v1 | `Rejected`/`Failed` без `Error`, либо `Result` несовместим с `message_type` | `validate()` отклоняет | Кодек/валидация; `SimBridge` при сыром ответе подставляет внутреннюю ошибку | `InvalidPayload` | Не использовать ответ; логировать как нарушение контракта |
| Домен v1 | Устаревшая ветка/эпоха | `SimHost` отвечает `Rejected` | `SimHost` | `StaleEpoch` (`retryable=true`) | Пересинхронизироваться (обновить epoch/branch/revision), повторить с новым `request_id` |
| Домен v1 | `expected_revision` не совпал | `Rejected` | `SimHost` | `RevisionConflict` (`retryable=true`) | Перечитать состояние, повторить при необходимости |
| Домен v1 | `expected_tick`/`SnapshotRefV1` не совпал с текущим состоянием | `Rejected` | `SimHost` | `StaleSnapshot` (`retryable=true`) | Дождаться следующего кадра/паузы и повторить с новым `SnapshotRefV1` |
| Домен v1 | Неизвестный `world_id` | `Rejected` | `SimHost` | `NotFound` (`retryable=false`) | Не ретраить |
| Домен v1 | Повтор `(session_id, request_id)` с тем же запросом | Возвращается кэшированный ответ | `SimHost` | Успех/тот же ответ | Идемпотентный ретрай разрешён |
| Домен v1 | Повтор `(session_id, request_id)` с другим запросом | `Rejected` | `SimHost` | `RequestIdConflict` (`retryable=false`) | Ошибка клиента; новый запрос — новый `request_id` |
| Доступность v1 | Операция известна кодеку, но не реализована хостом (`Save`/`Restore`/`Fork`, trace/breakpoint, `GetCheckpoints`/`GetJob`/`GetTrace`) | `Rejected` с доменным кодом; `GetTrace`/`GetJob`/`GetCheckpoints` — `NotFound`; `GetCheckpoint` — `CheckpointUnavailable` | `SimHost` | `InvalidState` / `Busy` / `CheckpointUnavailable` / `NotFound` | Не считать это версионной несовместимостью; UI показывает `Unavailable`/честный статус |
| Frame v1 | `schema_version != 1` или невалидный кадр | `SimBridge` отклоняет, считает `invalid_frames` | `SimBridge`/кодек | `UnsupportedMessageSchemaVersion` / `ProtocolError` | Не отображать; ждать валидный кадр/пересинхронизация |
| Frame v1 | Пропуск кадра / разрыв последовательности | Публикуется `FrameGapEventV1`, счётчик `frame_gap_count`, запрос `RequestKeyframe` | `SimBridge` | `FrameGapEventV1` + `RequestKeyframe` | Дождаться keyframe; не строить дельту на разрыве |
| Frame v1 | `FrameKindV1::Delta` | v1 Full-only; capability `supports_delta_frames=false`; подписка на Delta отклоняется `InvalidPayload` | `SimBridge`/`SimHost` | `InvalidPayload` | Использовать Full |
| v1 ↔ v2 | v1-клиент шлёт/получает v2-кадр или наоборот | Взаимное отклонение декодерами | Кодек | `UnknownMessageKind` | Не мультиплексировать без явного роутера/ADR |
| v2 | Неизвестный `request_type` (`0x3004` …) | Отказ декодирования | Кодек v2 | `UnknownMessageType` | Не отправлять до появления типа |
| v2 | Несовпадение major/minor | Отказ кодека/хоста (когда появится) | Кодек v2 | `UnsupportedProtocolVersion` | Сообщить о несовместимости |
| Persistence `.vgo` | Неизвестная обязательная секция/версия | Ошибка | `ManifestV1`/`snapshot.rs` | `UnknownRequiredSectionKind` / `UnsupportedSchemaVersion` | Не открывать checkpoint как v1; нужна миграция |
| Persistence `.vgo` | Неизвестная опциональная секция или её версия | Пропуск | `snapshot.rs` | — (секция игнорируется) | Допустимо; проверить, что обязательные данные на месте |
| Persistence `ManifestV1` | `snapshot_schema_version != 1` | Ошибка | `ManifestV1::validate`/decode | `UnsupportedSnapshotSchemaVersion` | Не открывать; нужна версия/миграция |
| Persistence `.vgs` | Неизвестный major или flags | Ошибка | `VgsHeader::decode` | `InvalidVgs` | Отказать в чтении; не угадывать layout |
| Persistence `.vgs` | Неизвестный minor | Политика: допустим только при понятных обязательных flags/схемах; текущий кодек v1 flags проверяет строго | будущий reader / спецификация | **Пробел/План:** явная проверка minor в reader | Читать только если все обязательные части понятны |
| Run Manifest JSON | `schema_version` не поддержан | Ридера нет; политика не закреплена | — | **Пробел** | **Предлагается:** явная ошибка при чтении |
| CLI-сценарий JSON | Лишний ключ | serde отвергает | `apps/headless` | ошибка аргументов/JSON | Исправить сценарий |
| Replay | Расхождение `engine_build_id`, `ruleset_hash`, `isa_version` или `determinism_profile` | `CompatibilityReport` с `ReplayMode::Incompatible` и перечнем mismatch в фиксированном порядке | `ReplayCompatibility::compare` | `CompatibilityReport` (не `ReplayError`) | Не запускать exact replay; сообщить, какие поля не совпали |
| Replay | Всё совпало, но профиль `SnapshotOnly` (хотя бы один из expected/actual) | `ReplayMode::SnapshotOnly` | `compare()` | — | Разрешён только restore снапшота, не побитовый replay |
| Replay | Всё совпало, оба профиля bit-exact | `ReplayMode::ExactReplay` | `compare()` | — | Exact replay разрешён |
| MCP | Неподдерживаемая версия MCP | Сервер MCP возвращает ошибку со списком версий | MCP-сервер/адаптер | `UnsupportedProtocolVersionError` (`-32022`) | Согласовать версию MCP; это не ошибка Gateway |
| MCP ↔ Gateway | Нужных v1 query/DTO нет | `Unavailable`/tool error, не выдумывать | Адаптер | `isError`/`Unavailable` по контракту MCP | Показать `Unavailable` |

### 7.1. Три независимые оси отказа (не смешивать)

1. **Версия/схема:** `ProtocolError::{UnsupportedProtocolVersion,
   UnsupportedMessageSchemaVersion, UnknownMessageKind, UnknownMessageType,
   UnsupportedMessageType, TrailingBytes, InvalidPayload, InvalidEnumValue,
   InvalidOptionTag, …}`; для `.vgo`/`.vgs` — соответствующие `ProtocolError`.
   Обычно означает: другой мажор, будущая схема или повреждённые байты.
2. **Доступность/возможность:** сообщение валидно, но хост/АПИ не реализует операцию
   или capability-флаг `false` → `SimReplyV1` со статусом `Rejected` и доменным
   `SimErrorCode` (`InvalidState`, `CheckpointUnavailable`, `NotFound`, …), либо UI
   показывает `Unavailable`. Это не ошибка версии.
3. **Состояние/предусловия:** эпоха/ветка/ревизия/тик/снапшот/`request_id` →
   `StaleEpoch`, `RevisionConflict`, `StaleSnapshot`, `RequestIdConflict`,
   `InvalidState`, `Busy` с `retryable` true/false. Клиент действует по `retryable`
   и коду, а не по тексту `detail`.

## 8. Таблица совместимости сообщений v1 и v2

### 8.1. Команды `SimCommandV1` (запросы клиента → ответ `SimReplyV1`)

Все команды: версия `1.0`, top-level kind `Request=1`/`Reply=2`, schema `1`.
Колонка «Host v1» — stage-3 `SimHost`; `Deserialize`/кодек есть для всех перечисленных.

| ID | Команда | Назначение | Desktop `SimBridge` | Host v1 (текущее поведение) | Примечание совместимости |
| --- | --- | --- | --- | --- | --- |
| `0x0001` | `Play` | Запуск/возобновление | **Есть** | **Есть** | `Applied`/`Control`, тики в ответе |
| `0x0002` | `Pause` | Пауза | **Есть** | **Есть** | Проверка состояния |
| `0x0003` | `Step` | Шаг на `count` тиков | **Есть** | **Есть** | Асинхронный: `Accepted` → окончательный `Completed`/`Cancelled`/`Failed`; промежуточного `InProgress` в v1 нет |
| `0x0004` | `SetSpeed` | Скорость | **Есть** | **Есть** | Валидация numerator/denominator |
| `0x0005` | `CancelStep` | Отмена шага | Не основной UI-путь | **Есть** | `Cancelled` при незавершённом шаге |
| `0x0006` | `Save` | Чекпоинт | Нет | `Rejected` (`InvalidState`/`Busy`) | Сообщение известно, операция не реализована |
| `0x0007` | `Restore` | Восстановление | Нет | `Rejected` (`InvalidState` в Running/Stepping, `Busy` в Restoring, `CheckpointUnavailable` в Paused/Error) | То же |
| `0x0008` | `Fork` | Ветка | Нет | `Rejected` (`InvalidState`/`Busy`/`CheckpointUnavailable`) | То же |
| `0x0009` | `SubscribeFrames` | Подписка на кадры | **Есть** | **Есть** (только `Full`) | `Delta` → `InvalidPayload` |
| `0x000A` | `RequestKeyframe` | Запрос полного кадра/пересинхронизация | **Есть** | **Есть** | Неизвестная подписка → `NotFound` |
| `0x000B` | `SubscribeTrace` | Подписка на трассу | Нет | `Rejected` (`InvalidState`) | Host не реализует; capability `supports_trace=false` |
| `0x000C` | `UnsubscribeTrace` | Отписка трассы | Нет | `Rejected` (`InvalidState`) | То же |
| `0x000D` | `SetBreakpoint` | Брейкпоинт | Нет | `Rejected` (`InvalidState`) | Capability `supports_breakpoints=false` |
| `0x000E` | `RemoveBreakpoint` | Снятие брейкпоинта | Нет | `Rejected` (`InvalidState`) | То же |
| `0x000F..=0x0FFF` | Резерв | `InjectGenome`, `EditEnvironment`, `ReplaceGenome`, `CancelJob`, `Recover`, … | Нет | Не декодируется v1 | Неизвестный ID → `UnknownMessageType`; v2 делает интервенции отдельным пространством |

### 8.2. Запросы `SimQueryV1` (запросы клиента → ответ `SimReplyV1`)

| ID | Запрос | Desktop `SimBridge` | Host v1 | Примечание совместимости |
| --- | --- | --- | --- | --- |
| `0x1001` | `GetWorldSummary` | **Есть** | **Есть** (проверка `SnapshotRefV1`) | `StaleSnapshot` возможен во время Running; в паузе/шаге стабильно |
| `0x1002` | `GetCell` | **Есть** | **Есть** (проверка `SnapshotRefV1`) | Отсутствующая клетка → `NotFound` |
| `0x1003` | `GetCells` | **Есть** | **Есть** (bounds + page, непрозрачный курсор) | Курсор — непрозрачные байты шлюза; клиент не конструирует его сам |
| `0x1004` | `GetGenome` | **Есть** | **Есть** (поиск по `isa_version` + digest) | Несовпадение `isa_version` → геном не найден (`NotFound`) |
| `0x1005` | `DisassembleGenome` | **Есть** | **Есть** | Невалидный геном в хранилище → `InvalidGenome` |
| `0x1006` | `GetCheckpoints` | Нет | `NotFound` | Каталог не реализован |
| `0x1007` | `GetCheckpoint` | Нет | `CheckpointUnavailable` | Персистентность не реализована в host |
| `0x1008` | `GetJob` | Нет | `NotFound` | Задания чекпоинтов не реализованы |
| `0x1009` | `GetCapabilities` | **Есть** | **Есть** (`CapabilitiesV1{v1(), supports_breakpoints:false, supports_trace:false}`) | Единственный штатный способ узнать лимиты/флаги; не handshake |
| `0x100A` | `GetTrace` | Нет | `NotFound` | `supports_trace=false`; трасса не реализована |
| `0x100B..=0x1FFF` | Резерв (`GetField`, `GetAnalytics`, `GetMilestones`, `GetLineage`, `GetOrganism`, `GetCellVm`, `Sensors`, `ActionResolution`, …) | Нет | Не декодируется v1 | `UnknownMessageType`; UI/адаптер показывают `Unavailable` |

### 8.3. События `SimEventBatchV1` (поток host → клиент)

Схема события `1`; `Mutation` (`0x2003`) зарегистрирован, но его payload-кодек
отложен и декодирование даёт `UnsupportedMessageType`.

| ID | Событие | Статус кодека/совместимости |
| --- | --- | --- |
| `0x2001` | `CellBorn` | **Есть** (кодек/DTO) |
| `0x2002` | `CellDied` | **Есть** (кодек/DTO) |
| `0x2003` | `Mutation` | Зарегистрирован; payload-кодек отложен → `UnsupportedMessageType` |
| `0x2004` | `BreakpointHit` | **Есть** (кодек/DTO); host не генерирует (трасса/брейкпоинты не реализованы) |
| `0x2005` | `CheckpointStarted` | **Есть** (кодек/DTO); host не генерирует |
| `0x2006` | `CheckpointCompleted` | **Есть** (кодек/DTO); host не генерирует |
| `0x2007` | `CheckpointFailed` | **Есть** (кодек/DTO); host не генерирует |
| `0x2008` | `TraceDropped` | **Есть** (кодек/DTO); трасса не реализована |
| `0x2009` | `SimulationError` | **Есть** (кодек/DTO) |
| `0x200A` | `FrameGap` | **Есть** (кодек/DTO); `SimBridge` обрабатывает разрывы и запрашивает keyframe |
| `0x200B` | `StateChanged` | **Есть** (кодек/DTO); host публикует изменения состояния |
| `0x200C..=0x2FFF` | Резерв | Не декодируется v1 → `UnknownMessageType` |

### 8.4. Кадры и батчи

| Kind (top-level) | Сообщение | Схема | Статус | Примечание |
| --- | --- | --- | --- | --- |
| `1` Request | `SimRequestV1` | `1` | **Есть** | См. §8.1–8.2 |
| `2` Reply | `SimReplyV1` | `1` | **Есть** | См. §5.2 |
| `3` EventBatch | `SimEventBatchV1` | `event_schema_version=1`, ≤1024 событий | **Есть** | Событийный поток наблюдательный, не durable-лог |
| `4` Frame | `SimFrameV1` | `frame_schema_version=1` | **Есть** | Только `Full`; `Delta` отложена; лимиты `cells≤131072`, `bonds≤262144`, `field_tiles≤256`, `bytes≤32 МиБ` |

### 8.5. v2 extension

| Kind / ID | Сообщение | Схема/версия | Статус | Примечание |
| --- | --- | --- | --- | --- |
| `0x0201` Request | `SimV2Request` | protocol `2.0`, message schema `1` | **Есть** (кодек/DTO/тесты) | Хост не обрабатывает — **План** |
| `0x0202` Reply | `SimV2Reply` | `2.0`, `1` | **Есть** (кодек/DTO/тесты) | Хост не обрабатывает — **План** |
| `0x3001` | `ProposeIntervention` | `2.0` | **Есть** (кодек); исполнение — **План** (VIT-42/65) | Требует провенанс/approval/checkpoint-before по ADR-0012 |
| `0x3002` | `ApproveProposal` | `2.0` | **Есть** (кодек); исполнение — **План** | `single_use=true`, `expires_at_tick > issued_at_tick` |
| `0x3003` | `ExecuteIntervention` | `2.0` | **Есть** (кодек); исполнение — **План** | Ошибки: core + extension `1..=10` |
| `0x3004..=0x3FFF` | Резерв | — | Отклоняется v2-кодеком | `UnknownMessageType` |
| Провенанс | `ProvenanceRecordV1` | `SIM_V2_PROVENANCE_SCHEMA_VERSION=1`, домен `VGV2PROP1` | **Есть** (кодек/фикстура) | Sidecar/policy-хранилище — **План** |

## 9. Сценарии несовместимости

| # | Сценарий | Ожидаемое поведение | Текущее покрытие/статус |
| --- | --- | --- | --- |
| 1 | Клиент v1 отправляет запрос хосту, который умеет только v2 (или наоборот) | Взаимное отклонение: v1-декодер не принимает v2-kind, v2-декодер — v1-kind; на уровне запроса несовместимая версия → `UnsupportedProtocolVersion`/`UnsupportedVersion` | **Есть** в тестах кодеков (`tests/sim_v2_protocol.rs`); реального v2-хоста нет |
| 2 | Клиент шлёт v1.1 (minor `1`) при v1.0 | Строгий отказ: кодек — `UnsupportedProtocolVersion { 1, 1 }`; хост — `Rejected`/`UnsupportedVersion` | **Есть** в тестах (`request_envelope_strict_versioning_and_unknown_types`, host) |
| 3 | Клиент шлёт major `2` в v1-конверте | `UnsupportedProtocolVersion { 2, 0 }`; хост — `UnsupportedVersion` | **Есть** |
| 4 | Клиент шлёт неизвестную команду `0x000F` | `UnknownMessageType`; зарезервированные диапазоны v1 не декодируются | **Есть** в тестах реестров/строгой версионности |
| 5 | Клиент шлёт будущий query `0x100B` (`GetField` и т. п.) | `UnknownMessageType`; UI/адаптер показывают `Unavailable`, а не выдумывают данные | **Есть** (кодек/тесты); DTO — **План** (VIT-54) |
| 6 | Отправитель шлёт будущее событие `0x200C` | `UnknownMessageType` на декодере v1 | **Есть** по реестру/кодеку (тесты реестров) |
| 7 | Отправитель шлёт `Mutation` `0x2003` | `UnsupportedMessageType` | **Есть** (тест `sim_protocol.rs`) |
| 8 | Кадр/сообщение со `schema_version=2` | `UnsupportedMessageSchemaVersion`; `SimBridge` отклоняет кадр, считает `invalid_frames` | **Есть** (тесты протокола и `SimBridge::accept_frame` с `bad_schema`) |
| 9 | Подписка на `Delta`-кадры в v1 | `InvalidPayload` (v1 Full-only); `GetCapabilities` сообщает `supports_delta_frames=false` | **Есть** (host/кодек); Delta — **План** |
| 10 | Ответ с `Rejected` без `Error` или несовместимым `Result` | `InvalidPayload` при валидации; `SimBridge` трактует как внутреннюю ошибку | **Есть** (тесты reply validation) |
| 11 | Устаревшая эпоха/ветка после восстановления/рестарта | `Rejected`/`StaleEpoch`, `retryable=true`; клиент обновляет epoch/branch | **Есть** (host) |
| 12 | `expected_revision`/`SnapshotRefV1` устарел во время Running | `RevisionConflict`/`StaleSnapshot`, `retryable=true`; `GetCell` повторяется на следующем кадре | **Есть** (host + `SimBridge`) |
| 13 | Повтор `request_id` с тем же телом запроса | Хост отдаёт кэшированный ответ (идемпотентный ретрай) | **Есть** (host cache) |
| 14 | Повтор `request_id` с другим телом/конвертом | `Rejected`/`RequestIdConflict`, `retryable=false` | **Есть** (host) |
| 15 | Клиент вызывает `Save`/`SubscribeTrace`/`SetBreakpoint` на stage-3 host | Не версионная ошибка: `Rejected` с `InvalidState`/`Busy`/`CheckpointUnavailable`; capabilities говорят `false` | **Есть**; UI должен показывать `Unavailable`, а не «нет данных = ноль» |
| 16 | Чекпоинт содержит неизвестную обязательную секцию | `UnknownRequiredSectionKind`/`UnsupportedSchemaVersion` — отказ | **Есть** (snapshot/manifest) |
| 17 | Чекпоинт содержит неизвестную опциональную секцию | Пропуск секции без ошибки; остальные секции читаются | **Есть** (snapshot.rs) |
| 18 | `ManifestV1.snapshot_schema_version = 2` | `UnsupportedSnapshotSchemaVersion` | **Есть** |
| 19 | `.vgo` с `envelope_version=2` / кодеком≠1 / flags≠0 / trailing bytes | `UnsupportedEnvelopeVersion`/`UnsupportedCodec`/`UnsupportedFlags`/`TrailingBytes` | **Есть** (vgo tests) |
| 20 | `.vgs` с неизвестным major/flags | `InvalidVgs` | **Есть** (vgs header tests) |
| 21 | `.vgs` с будущим minor | По спецификации: принять только если обязательные flags/схемы понятны; текущий кодек v1 проверяет flags строго; явной проверки minor в reader нет | **Пробел/План** (P2–P4, VIT-23/53/59) |
| 22 | Чтение Run Manifest с `schema_version=2` или лишним полем | Ридера нет; **Предлагается** проверять `schema`/`schema_version` и игнорировать неизвестные опциональные поля | **Пробел** |
| 23 | CLI-сценарий JSON с неизвестным полем | `deny_unknown_fields` → ошибка запуска | **Есть** (serde); отсутствие версии сценария — **Пробел** |
| 24 | Replay с другим `isa_version`/`ruleset_hash`/`engine_build_id`/`determinism_profile` | `CompatibilityReport { mode: Incompatible, mismatches: [...] }` в фиксированном порядке; exact replay запрещён | **Есть** (сравнение); интеграция в runner — **План** |
| 25 | Replay с совпавшей метаинформацией, но профилем `SnapshotOnly` | `ReplayMode::SnapshotOnly`: только restore снапшота | **Есть** (compare) |
| 26 | `SimBridge` получает разрыв последовательности кадров | Публикует `FrameGapEventV1`, увеличивает `frame_gap_count`, шлёт `RequestKeyframe` | **Есть** (тесты bridge) |
| 27 | MCP-клиент с неподдерживаемой версией MCP | Ошибка MCP `UnsupportedProtocolVersionError` (`-32022`), не ошибка Gateway | **План** (VIT-41); поведение зафиксировано в исследовании MCP |
| 28 | MCP-инструмент запрашивает `GetField`/`GetCellVm`/сенсоры/трассу до их реализации | `Unavailable` или tool error; не выдумывать значения | **План** (VIT-41/VIT-44/VIT-54) |
| 29 | Клиент получает событие/поле, добавленное в будущем minor v1 | В v1 несовместимо: неизвестный ID/лишние байты отклоняются; политика minor для будущего — открытый вопрос | **Пробел** (см. §11) |

## 10. Правила тестирования совместимости

**Есть сейчас (обязательный минимум):**

- **Golden-фикстуры и roundtrip** для каждого реализованного сообщения/варианта:
  `sim_request_step_v1.bin`, `sim_reply_restore_v1.bin`, `sim_frame_v1.bin`,
  `sim_v2_propose_inject_request.bin`, `sim_v2_approve_reply.bin`,
  `sim_v2_provenance_v1.bin`, `manifest_v1.bin` и др.
- **Strict negatives** для каждого уровня: неизвестный kind/тип, неверные major/minor,
  неподдерживаемая schema, trailing bytes, зарезервированные ID/диапазоны,
  `Mutation` (`UnsupportedMessageType`), несовместимый статус/тело ответа.
- **Реестры ID:** тесты фиксируют значения и запрет переиспользования/reserved
  диапазонов (v1 и v2).
- **Хост-тесты:** `UnsupportedVersion` на уровне запроса, идемпотентный повтор
  `(session_id, request_id)`, `RequestIdConflict`, `StaleEpoch`, `RevisionConflict`,
  `StaleSnapshot`, `NotFound`; честные capability-флаги.
- **Клиентские проверки (`SimBridge`):** валидация кадра, проверка
  identity/epoch/branch, монотонность `frame_id`/`revision`/`tick`, отклонение
  `Delta`, `FrameGap` → `RequestKeyframe`, отклонение `bad_schema`.
- **Persistence:** golden `.vgo`/`.vgs`/`ManifestV1`, неизвестная обязательная секция →
  ошибка, неизвестная опциональная → пропуск, проверка magic/version/codec/flags/
  reserved/digest/trailing, `VgsHeader` reject major/flags.
- **Replay:** тесты порядка `CompatibilityMismatch` и выбора `ReplayMode`
  (`ExactReplay`/`SnapshotOnly`/`Incompatible`).
- **Команды проверки** (из документации протокола/персистентности):
  `cargo test -p vitagene-protocol -p vitagene-persistence --offline`,
  `cargo test -p vitagene-replay --offline`,
  `cargo fmt -p vitagene-protocol -p vitagene-persistence -- --check`,
  `cargo clippy -p vitagene-protocol -p vitagene-persistence --all-targets --offline -- -D warnings`.

**Правила для будущих изменений (обязательные к соблюдению):**

1. Любое новое сообщение/поле/ID: сначала ADR/спецификация и golden-фикстура, затем
   код; ID не переиспользуются; зарезервированные диапазоны не занимаются без
   обновления реестра/спеки.
2. Изменение существующего wire-сообщения v1 запрещено; совместимое расширение — только
   новый kind/schema/версия или новое поле, для которого явно определено поведение
   старого декодера (в v1 — отказ, не «молчаливый пропуск»).
3. Каждый новый клиент/адаптер обязан иметь тесты: (а) golden/roundtrip используемых
   сообщений; (б) поведение при несовместимой версии/схеме; (в) поведение при
   неизвестном типе/ID; (г) обработку `Rejected`/`Failed` и `retryable`;
   (д) для UI/MCP — `Unavailable` вместо выдуманных данных; (е) отсутствие доступа
   к глобальному состоянию в обход протокола.
4. Каждый новый контракт чтения (Manifest reader, scenario schema, `.vgs` minor)
   обязан иметь тесты на неизвестные опциональные/обязательные поля и чужую версию.
5. Не смешивать в одном тесте/коде ошибку версии, отсутствие возможности и
   устаревшее состояние; для каждой оси — отдельный тест.
6. MCP-адаптер тестируется отдельно на версию MCP и на маппинг ошибок Gateway;
   тесты не должны требовать сетевого транспорта (stdio).

## 11. Открытые вопросы и зависимости

| # | Вопрос | Контекст | Предлагаемое направление / зависимость |
| --- | --- | --- | --- |
| 1 | Может ли существовать v1 minor > 0 и какая политика совместимости? | Сейчас строгий отказ; «пропуск неизвестных опциональных полей по minor» в v1 не поддерживается | **Предлагается:** не менять v1 wire; новое поведение — v2/новая schema; если minor всё же вводится — ADR + явные capability-флаги + тесты. Связано с ADR-0008 |
| 2 | Нужен ли предварительный handshake (hello/negotiate) для v1/v2? | Сейчас `GetCapabilities` — обычный query; версия проверяется на каждом запросе | **Предлагается:** оставить строгую проверку версии в каждом запросе; не вводить handshake без нужды; для v2 определить `CapabilitiesV2`/доступность до включения host-исполнения |
| 3 | Кто и когда реализует host-исполнение v2, sidecar/approval/checkpoint-before и client-поддержку? | Кодек/DTO/тесты готовы; хоста, sidecar, UI и MCP нет | **План:** VIT-42/VIT-65; зависит от персистентности P2–P4 (VIT-23/53/59) и ADR-0012 |
| 4 | Как сосуществуют v1 и v2 на одном транспорте/хосте? | Кодеки взаимно отклоняют кадры; роутера нет | Требует решения в VIT-42/ADR: отдельный канал/процесс или явный router по kind до декодирования; не считать `UnknownMessageKind` ошибкой клиента |
| 5 | Нужен ли ридер Run Manifest и версия JSON-схемы сценария? | Manifest только сериализуется; сценарий без `schema_version` | **Пробел:** завести контракт чтения (VIT-43/41 или отдельная карточка); правила unknown fields — см. §5.3/5.4 |
| 6 | Достаточен ли `CapabilitiesV1` для MCP/агентов (сессии, права, квоты, доступность query)? | В `CapabilitiesV1` нет сессий/прав/квот; флаги лишь для delta/intra/breakpoints/trace | **Пробел:** sidecar/политика — [threat-model.md](threat-model.md), [agent-budget-quota-policy.md](agent-budget-quota-policy.md); VIT-41/VIT-42/VIT-65; не расширять v1 wire несовместимо |
| 7 | Почему `CapabilitiesV1::v1()` объявляет `breakpoints/trace=true`, а host возвращает `false`? | В коде есть расхождение между «возможностями кодека по умолчанию» и фактическим хостом | **Предлагается:** считать авторитетным ответ `GetCapabilities`; зафиксировать тестом, что stage-3 host возвращает `false`; в документации не выдавать trace/breakpoints за реализованные |
| 8 | Как маппить отсутствующие v1 DTO/трассу в MCP? | VIT-41/44/54: `GetCellVm`, `Sensors`, `GetField`, `GetAnalytics` и др. отсутствуют; trace-поля неполны (docs/13 §13.13) | **План:** `Unavailable`/tool error, никогда не выдумывать; состав read-only `SimQuery` фиксировать в VIT-41 |
| 9 | Должна ли версия протокола/схемы входить в `ReplayCompatibility`? | Сейчас tuple: `engine_build_id`, `ruleset_hash`, `isa_version`, `determinism_profile`; payload записей — opaque bytes | **Пробел/вопрос:** journal payloads могут зависеть от протокола/формата; решить в VIT-23/53/59, добавив поле только новой версией формата журнала (не ломая существующие) |
| 10 | Как проверять `.vgs` minor и будущие миграции при чтении? | Спецификация допускает minor при понятных обязательных flags/схемах; текущий `VgsHeader` строг к major/flags, но reader-политика minor не выделена | **План:** VIT-23/53/59; тесты на minor + обязательные флаги; неизвестный major — всегда отказ |
| 11 | Нужно ли ограничивать/версионировать JSON-сценарий `apps/headless`? | `deny_unknown_fields` уже отвергает лишние поля, но версии схемы нет | **Пробел:** при стабилизации сценариев добавить `schema_version` и правило для неизвестных опциональных полей (сейчас их нет) |
| 12 | Каким будет контракт будущего `apps/server` (ASP.NET)? | Сейчас только `GET /health`; ядро остаётся Rust/headless | **План:** тонкая обёртка над `vitagene-protocol`/CLI; не переносить симуляцию в .NET; отдельный ADR/задача при старте |
| 13 | Нужна ли версия/капабилити для будущей трассы/брейкпоинтов/intra-instruction step? | Capability-флаги уже есть (`supports_*`), но реализация отложена; intra-instruction требует отдельного ADR | **План:** не менять v1 wire; включать флаги только вместе с реализацией и тестами; intra-instruction — отдельный ADR |
| 14 | Кто владеет контрактом MCP-инструментов и маппингом ошибок? | MCP-адаптера нет; исследование `mcp-and-agent-host.md` даёт топологию A (stdio, read-only) | **План:** VIT-41; не смешивать MCP date-версию и версии Gateway; ошибки Gateway маппить в MCP tool errors/`Unavailable` |
| 15 | Что делать при неизвестном событии/поле, полученном клиентом в будущем? | В v1 строго: неизвестное → ошибка; для JSON — предлагается ignore optional | **Пробел:** закрепить политику в ADR/спеке до первого реального расширения; не оставлять на усмотрение клиента |

## 12. Сводные правила для участников

1. **Версию — в каждом сообщении; handshake не обязателен.** Не рассчитывать на
   скрытую договорённость; `GetCapabilities` — полезный запрос, но не замена
   проверке версии.
2. **Кодек строгий.** Никаких «попробуем пропустить» в бинарном wire; неизвестное —
   типизированная ошибка. Для JSON-контрактов (будущий ридер Manifest) —
   явная политика из §5.3.
3. **`code` и `retryable` важнее `detail`.** Не парсить текст ошибки; не считать
   `Rejected` признаком несовместимости версии без проверки `SimErrorCode`.
4. **Возможность ≠ наличие типа в кодеке.** Уважать `CapabilitiesV1` и честно
   показывать `Unavailable`.
5. **Состояние — отдельно.** После `StaleEpoch`/`RevisionConflict`/`StaleSnapshot`
   обновлять локальную идентичность/снапшот и использовать новый `request_id`.
6. **ID и байты v1 заморожены.** Изменения — через новые версии/сообщения и ADR;
   golden-фикстуры и тесты обновляются вместе со спецификацией.
7. **v2 не подменяет v1.** Отдельные kind/версии/реестры; до появления хоста —
   только кодек/тесты.
8. **MCP — отдельный слой.** Своя версия и negotiation; только read-only
   `SimQuery`; `Unavailable` вместо догадок.

## 13. Ссылки

- [docs/README.md](../README.md)
- [02-architecture.md](../02-architecture.md)
- [06-interface-gpui.md](../06-interface-gpui.md)
- [08-roadmap-and-quality.md](../08-roadmap-and-quality.md)
- [12-big-research-decisions.md](../12-big-research-decisions.md)
- [13-debugger-contract.md](../13-debugger-contract.md)
- [14-nexus-decisions.md](../14-nexus-decisions.md)
- [15-synapse-decisions.md](../15-synapse-decisions.md)
- [16-game-modes-and-scenarios.md](../16-game-modes-and-scenarios.md)
- [persistence-spec.md](../persistence-spec.md)
- [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md)
- [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md)
- [protocol/save-format-v1.md](../protocol/save-format-v1.md)
- [ADR-0005](../adr/0005-persistence-cas-and-vgs.md)
- [ADR-0008](../adr/0008-simulation-gateway-v1.md)
- [ADR-0010](../adr/0010-distribution-ready-invariants.md)
- [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)
- [ADR-0012](../adr/0012-external-interventions-and-provenance.md)
- [mcp-and-agent-host.md](mcp-and-agent-host.md)
- [threat-model.md](threat-model.md)
- [agent-budget-quota-policy.md](agent-budget-quota-policy.md)
- [../isa-v1.md](../isa-v1.md)

# ADR-0012: Внешние интервенции и провенанс агентов — расширение протокола v2

- **Статус:** Accepted
- **Дата:** 2026-12-19
- **Связанные документы:** [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [07-evolution-analytics.md](../07-evolution-analytics.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [persistence-spec.md](../persistence-spec.md),
  [12-big-research-decisions.md](../12-big-research-decisions.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md),
  [ADR-0008](0008-simulation-gateway-v1.md),
  [ADR-0010](0010-distribution-ready-invariants.md),
  [ADR-0011](0011-synapse-agent-access-and-skills.md)

## Контекст

ADR-0011 зафиксировал северную звезду Synapse и границы внешнего доступа:
единый владелец мира — sim worker/Simulation Gateway, будущий MCP-адаптер —
тонкий локальный клиент; `ActorId`, durable `IdempotencyKey`/`ProposalId`/
`ApprovalReference` и внешние интервенции `InjectGenome`/`EditEnvironment`/
`ReplaceGenome` отложены до протокола v2 и отдельного ADR. В v1 эти команды
зарезервированы в реестре, но не реализованы; wire v1 не содержит полей actor/
auth/`intervention_id`; `request_id`-идемпотентность ограничена сессией.

Карточки VIT-18 и VIT-42 требуют версионированного расширения протокола для
внешних интервенций и агентского провенанса так, чтобы:
- не сломать v1 wire, реестры, фикстуры, `ManifestV1`, `state_hash` и
  `ObjectKind 1..=14`;
- сохранить детерминизм: одинаковые seed, конфиг и журнал внешних входов дают
  одинаковый `state_hash`, а наблюдение никогда не мутирует мир/RNG;
- исключить живые правки GeneVM-регистров/памяти/IP и «тихие» изменения мира;
- отделить биологическую атрибуцию (`SelectionOrigin`) от провенанса акторов;
- не хранить промпты/секреты и не смешивать audit-метаданные с checkpoint-ом.

## Решение

### 1. Область и версионирование

1. **Версионированное расширение к Simulation Gateway v1, а не замена v1.**
   Новый модуль `vitagene-protocol::sim_v2` вводит отдельный верхнеуровневый
   кадр `SimV2Message` (kind `0x0201 Request`, `0x0202 Reply`, schema `1`) и
   `SimV2Request`/`SimV2Reply` с `protocol_major=2`, `protocol_minor=0`.
   v1-типы, layout, ID-реестры и поведения не меняются; v1-декодер отклоняет
   v2-кадр как `UnknownMessageKind`, v2-декодер отклоняет v1-кадр.
2. **Единственный авторитетный хост.** Внешние агенты, локальный UI и CLI —
   равноправные клиенты Simulation Gateway; у них нет прямого доступа к ECS,
   CAS, SQLite или файлам мира. Все мутации идут только через авторизованные
   запросы хосту и применяются на границе закоммиченного тика (в `Paused` —
   немедленно с ростом `revision`, по ADR-0008). Наблюдение/запросы не
   мутируют состояние и не потребляют RNG симуляции.
3. **Локальный доверенный хост в первой версии.** Аутентификация/транспорт и
   удалённый доступ (HTTP/QUIC/mTLS, сетевые policy engine) в этот ADR не
   входят. Доверенность UI-сессии и verified-идентичность определяются хостом,
   а не полями wire-запроса.
4. **Строгая каноническая кодировка.** Переиспользуются `Encoder`/`Decoder` и
   лимиты v1; неизвестные kind/request type/enum теги, неподдерживаемые версии
   и trailing bytes — типизированные `ProtocolError`.

### 2. Семантика внешних интервенций

1. **`InjectGenome`** создаёт **новую** клетку/основателя из валидированного
   неизменяемого генома (`GenomeV1` payload: схема 1, `isa_version≠0`, непустые
   байты; парсинг/проверка ISA — на стороне genome/GeneVM, не протокола).
   Существующие клетки не мутируются. Предусловия: `world_id/branch_id/
   world_epoch/expected_tick/expected_revision` (+ опциональный
   `expected_state_hash`) совпадают с закоммиченным состоянием, геном валиден,
   есть место и ресурсы. Предложение задаёт `placement`, `initial_matter_raw`,
   `initial_energy_raw` (`1..=i64::MAX`) и `selection_origin` только
   `UserDirected|Mixed`. Новая масса/энергия учитываются как **явный внешний
   вход** в аудите сохранения (`external_delta > 0`, источник и audit-запись);
   `provenance_kind=ArtificialGenomeInjection`. Клетка получает новый `CellId`
   и собственную линию; геном интернируется как новый `GenomeId`.
2. **`ReplaceGenomeResetVm`** заменяет геном существующей живой клетки новым
   валидированным неизменяемым геномом и сбрасывает её GeneVM-состояние.
   Предусловия: клетка жива, её текущий геном совпадает с
   `expected_current_genome` (`GenomeRefV1 { isa_version, digest }`), ISA
   совместима с движком, нет незавершённого жизненного цикла (репликация/
   деление/резервы/ожидающие намерения) — иначе расширенная ошибка
   `TARGET_BUSY_WITH_PENDING_LIFECYCLE` (`TargetBusyWithPendingLifecycle`);
   новый геном валиден. Сохраняются `CellId`, позиция, ориентация, возраст,
   идентичность/глубина рождения, линия, связи (в пределах совместимости) и
   остающиеся валидные ресурсы/масса/энергия; внешний delta массы/энергии
   равен нулю. Сбрасывается/переинициализируется только GeneVM-состояние
   (регистры, память, IP, faults, эпигеном, активный ген, VM-топливо/снимки
   исполнения; топливо VM привязано к сохранённой энергии клетки) с повторной
   проверкой ёмкостей/лимитов. Создаётся новый интернированный `GenomeId`,
   старый геном остаётся в истории. `provenance_kind=ArtificialGenomeReplacement`,
   `selection_origin` только `UserDirected|Mixed`; это **не** естественная
   мутация: не входит в статистику мутаций и не помечается `Evolved`.
   Обязательны checkpoint-before и checkpoint-after. Живой `EditGenome`
   (правка регистров/памяти/IP исполняющейся клетки) запрещён.
3. **`EditEnvironment`** допускает только типизированные allowlist-операции с
   явным объявленным внешним delta массы/энергии и `audit_label`, без
   универсальных field setters и без произвольного `apply-any`. Минимальный
   каталог v1: `SetLightChunk` (равномерная цель на световом чанке) и
   `ApplyMatterPulse` (знаковый источник/сток материи на чанке, delta≠0);
   1..=64 операций. `selection_origin`: `UserDirected|Mixed|ScenarioDirected`;
   `provenance_kind=EnvironmentEdit`. Расширение каталога — только новыми
   версионированными тегами/кодами, без обратной несовместимости. Исполнение
   операций средой относится к будущей реализации scheduler.
4. **Anti-goals (запрещено в этом ADR/версии):** живые правки GeneVM-регистров/
   памяти/IP; прямые setters состояния; обобщённый apply-any-intervention;
   sandbox через v1 (sandbox остаётся отдельным изолированным движком);
   удалённый транспорт/аутентификация; изменения `ManifestV1`, `state_hash`,
   `.vgo`/`.vgs` v1 и `ObjectKind 1..=14`; хранение акторской/агентской
   метаинформации в авторитетном состоянии мира.

### 3. Модель акторов и провенанса

1. **Wire-контекст:** `ActorId` (bounded UTF-8, без control-символов),
   `session_id` (v1-совместимый `u128`), необязательные `SkillRefV1
   { skill_id, version }`; `ClientIdentityV1` различает `Claimed(actor)` и
   `Verified { actor, verifier }`. В запросе передаётся только
   `claimed_actor` + skill-метаданные; verified-личность назначает хост.
   Skills не дают полномочий.
2. **Идентификаторы:** `ProposalId` (16 байт, назначает хост), `ApprovalId`
   (16 байт), `ApprovalReferenceV1 { approval_id, proposal_id, content_hash }`,
   durable `IdempotencyKey` (1..=128 байт), отдельный от session-scoped
   `request_id` v1. `ApprovalV1` привязан к `(proposal_id, content_hash)`,
   всегда `single_use=true` и имеет `expires_at_tick > issued_at_tick`.
3. **Канонический хеш содержимого предложения:** BLAKE3 по домену
   `VGV2PROP1` и каноническим байтам `preconditions || idempotency_key ||
   intervention`; `proposal_id` в хеш не входит. Любое изменение содержимого
   меняет хеш; approval и execute связываются с ним.
4. **Провенанс — sidecar.** `ProvenanceRecordV1` (schema 1) хранит
   `provenance_kind`, актора и `ClientIdentityV1`, skill-метаданные, сессию,
   proposal/approval/idempotency/content-hash, world/branch/epoch/tick/revision,
   `selection_origin`, `external_delta`, `counts_as_natural_mutation=false`.
   Записи провенанса **не** входят в payload replay-журнала, checkpoint,
   `ManifestV1`, `state_hash` или `ObjectKind`; для них нужны отдельные
   sidecar/policy-хранилища и собственные правила retention/квот. Промпты,
   секреты и свободный текст модели не хранятся.
5. **Разделение историй и атрибуции.** Истории Simulation (мир/replay),
   Intervention (кто/что/когда применил), Research (эксперименты/отчёты) и
   Infrastructure (сессии/политики) раздельны. `SelectionOriginV1`
   (`Evolved`/`UserDirected`/`ScenarioDirected`/`Mixed`/`Unassessed`) остаётся
   отдельным от `ActorKindV1`/происхождения актора; AI/User-интервенции никогда
   не считаются естественными мутациями и `Evolved`.
6. **Человеческое подтверждение.** Approval выпускается только доверенным
   локальным UI после показа диффа/предложения пользователю, привязан к
   `content_hash`, одноразовый и с истечением; агент не может его подделать
   или выпустить. Хост проверяет trusted origin, binding, expiry и
   одноразовость (потребление) при execute.

### 4. Двухфазный поток и checkpoint-и

1. **Propose:** клиент отправляет `ProposeInterventionV1` (preconditions,
   idempotency key, intervention). Хост валидирует/dry-run, назначает
   `proposal_id`, считает `content_hash`, сохраняет предложение вне мира и
   возвращает `ProposalReceiptV1`. Авто-approval отсутствует.
2. **Approve:** доверенный локальный UI отправляет `ApproveProposalV1`;
   хост проверяет существование предложения и `content_hash`, выпускает
   `ApprovalV1` (single-use, expiry) и хранит его в policy/sidecar.
3. **Execute:** клиент отправляет `InterventionExecuteV1` с `proposal_id`,
   `content_hash`, `ApprovalReferenceV1`, durable `idempotency_key` и
   `expected` preconditions. Хост проверяет:
   - preconditions/world/branch/epoch/tick/revision/state hash (`StaleEpoch`,
     `RevisionConflict`, `StaleSnapshot`);
   - durable идемпотентность: та же пара key+content → кэшированный результат
     без повторного применения; тот же key с другим content →
     `IdempotencyConflict`;
   - approval: наличие/trusted origin/binding/expiry/одноразовость
     (`ApprovalRequired`, `ApprovalInvalid`, `ApprovalExpired`,
     `ApprovalAlreadyUsed`); proposal не истёк (`ProposalExpired`);
   - доменные предусловия клетки/генома/среды (`NotFound`,
     `TargetBusyWithPendingLifecycle`, `GenomeIsaIncompatible`,
     `EnvironmentOperationUnsupported`, `InvalidPayload`, `InvalidGenome`,
     ресурсы/квоты);
   - **checkpoint-before должен быть durable `Committed`** (объекты + манифест +
     CAS + SQLite, `CheckpointReason::UserIntervention`; иначе
     `CheckpointBeforeNotDurable` / `PersistenceFailure` /
     `CheckpointUnavailable`).
   Затем интервенция применяется на границе закоммиченного тика (в `Paused` —
   немедленно с ростом `revision`), расходует approval, фиксирует durable
   idempotency-результат, создаёт post-user-intervention checkpoint
   (`CheckpointReason::UserIntervention`) и отвечает `Applied` с
   `InterventionAppliedV1` (`checkpoint_before`, `checkpoint_after`,
   `counts_as_natural_mutation=false`, outcome, external delta). Любой отказ/
   сбой оставляет мир и ветку неизменными; approval не расходуется.
4. **Replay и журнал:** в журнал внешних входов попадает только применённый
   канонический вход (с тиком/фазой/sequence); sidecar-провенанс и
   proposal/approval-метаданные в журнал и checkpoint не входят. Наблюдение,
   dry-run и отклонённые запросы не меняют журнал, RNG и `state_hash`.
5. **Ошибки:** переиспользуются v1 `SimErrorCode` везде, где есть подходящий
   смысл; `SimV2ErrorV1` несёт `SimV2ErrorCode::Core(SimErrorCode)` либо
   `Extension(SimV2ExtensionCode)`. Расширение добавляет только 10 кодов,
   которых нет в v1: `TargetBusyWithPendingLifecycle`,
   `GenomeIsaIncompatible`, `ApprovalRequired`, `ApprovalInvalid`,
   `ApprovalExpired`, `ApprovalAlreadyUsed`, `IdempotencyConflict`,
   `CheckpointBeforeNotDurable`, `EnvironmentOperationUnsupported`,
   `ProposalExpired`. Параллельной 23-кодовой таксономии в ядре нет; ошибки
   кодека (`ProtocolError`) отделены от доменных.

### 5. Реализация протокола

- Новый модуль `crates/vitagene-protocol/src/sim_v2.rs`, экспорт
  `pub mod sim_v2`; v1-модуль `sim` не изменяется по layout/ID/поведению.
- Реализованы: `SimV2Message`/`SimV2Request`/`SimV2Reply`, типы запросов
  `ProposeIntervention`/`ApproveProposal`/`ExecuteIntervention`, DTO
  `InjectGenomeProposalV1`, `ReplaceGenomeResetVmProposalV1`,
  `EditEnvironmentProposalV1` с минимальными операциями,
  `InterventionProposalV1`, `ApprovalV1`/`ApprovalReferenceV1`,
  `InterventionExecuteV1`, `InterventionAppliedV1`, `SimV2ErrorV1`/коды,
  `SelectionOriginV1`, `ActorKindV1`, `ProvenanceKindV1`, `ProvenanceRecordV1`,
  `ClientIdentityV1`, `SkillRefV1`, `ActorId`/`ProposalId`/`ApprovalId`/
  `IdempotencyKey`, `compute_proposal_content_hash`, лимиты и валидация.
- Golden-фикстуры: `tests/fixtures/sim_v2_propose_inject_request.bin`,
  `sim_v2_approve_reply.bin`, `sim_v2_provenance_v1.bin`; тесты
  `tests/sim_v2_protocol.rs` (roundtrip, golden, хеш, лимиты/ошибки, strict
  versioning v1↔v2, proptest без паник). Все существующие v1-тесты и
  фикстуры остаются зелёными.

> **Актуализация (ADR-0024):** для изолированного локального headless-мира,
> созданного MCP-адаптером, оператор может явно включить `--auto-approve`
> (только вместе с `--control`); в этом режиме MCP-адаптер выпускает approval
> через `SimHost::request_v2_trusted_ui` от локального approver-актора. Для
> живого desktop-мира и удалённых клиентов человеческое подтверждение через
> доверенный UI остаётся обязательным.

## Последствия

- [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md)
  фиксирует точные wire-поля, реестры, лимиты, state machine и границу
  «реализовано в протоколе / отложено».
- Ближайшая реализация в `vitagene-scheduler`/`SimHost`/`SimBridge` добавит
  диспетчеризацию `SimV2Request`: dry-run/хранение предложений, trusted-UI
  approval, durable идемпотентность, checkpoint-before/after, применение
  `InjectGenome`/`ReplaceGenomeResetVm`/`EditEnvironment`, запись sidecar
  провенанса и внешний аудит массы/энергии.
- Sidecar/policy-хранилище (proposal/approval/idempotency/provenance) получит
  отдельную схему/задачу персистентности (P2+) без изменения `ManifestV1`,
  `state_hash`, `ObjectKind 1..=14` и `.vgo`/`.vgs` v1.
- UI получит trusted-панель approve с диффом предложения; MCP-адаптер позже
  сможет вызывать v2-запросы через хост, оставаясь тонким клиентом.

## Рассмотренные альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Расширить `SimRequestV1` полями actor/approval/intervention на месте | Ломает строгий позиционный v1 wire, фикстуры и совместимость; v1 остаётся неизменным |
| Применять интервенции сразу по одному запросу без approval | Нарушает ADR-0011 (подтверждение доверенным UI, single-use, привязка к content hash) и требование двухфазности |
| Живой `EditGenome` (правка регистров/памяти/IP) | Обходит GeneVM-семантику, энергию инструкций и детерминизм; разрешён только сброс VM с новым геномом через `ReplaceGenomeResetVm` |
| Универсальный setter полей/`apply-any` | Открывает произвольные мутации среды в обход allowlist, аудита массы/энергии и экономики |
| Хранить провенанс в `ManifestV1`/`state_hash`/checkpoint | Загрязняет биологическое состояние, ломает replay/форматы v1 и инварианты ADR-0010/0011 |
| Дублировать полный набор ошибок в v2 | Создаёт параллельную таксономию; v1 `SimErrorCode` переиспользуется, версионируются только новые коды |
| Включить удалённый транспорт/аутентификацию в этот ADR | Не нужен для локального trusted-хоста и не входит в текущую программу |

## Follow-up

- Реализация исполнения v2 в scheduler/SimHost/SimBridge (отдельные карточки):
  dry-run предложений, sidecar/policy-хранилище, durable идемпотентность,
  checkpoint-before/after, применение трёх интервенций, внешний аудит
  массы/энергии, запись `ProvenanceRecordV1` и replay-журнал применённых входов.
- Доверенная UI-панель approve с диффом; проверка trusted origin на хосте.
- Персистентность sidecar-артефактов (Research/Intervention/Infrastructure) с
  собственными retention/квотами — отдельная схема/ADR, без изменения v1
  форматов.
- Расширение каталога `EnvironmentOperationV1` и операций — только новыми
  версионированными тегами/кодами; sandbox и read-only MCP-адаптер — позже.

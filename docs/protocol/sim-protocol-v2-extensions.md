# Протокол Simulation Gateway v2 extension: интервенции и провенанс

- **Статус:** принятая спецификация расширения v2 (реализация DTO/кодека —
  `vitagene-protocol::sim_v2`; исполнение хостом отложено, см. §10)
- **Связанные документы:** [ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [sim-protocol-v1.md](sim-protocol-v1.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md),
  [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
  [persistence-spec.md](../persistence-spec.md),
  [13-debugger-contract.md](../13-debugger-contract.md)

## 1. Область и совместимость с v1

Расширение версионирует внешние интервенции и провенанс агентов, не меняя wire v1:
`SimMessageV1`, `SimRequestV1`, `SimReplyV1`, ID-реестры v1, фикстуры v1,
`ManifestV1`, `state_hash`, `ObjectKind 1..=14` и `.vgo`/`.vgs` v1 остаются
неизменными. v1-команды/запросы `InjectGenome`/`EditEnvironment`/`ReplaceGenome`
по-прежнему не реализованы.

| Уровень | v1 | v2 extension |
| --- | --- | --- |
| Верхний кадр | `SimMessageV1`: kind `1..4`, schema `1` | `SimV2Message`: kind `0x0201 Request`, `0x0202 Reply`, schema `1` |
| Конверт запроса | `protocol_major=1, minor=0`, `request_id`/`session_id` | `protocol_major=2, minor=0`, `request_id`/`session_id` + actor/skill |
| Типы запросов | `CommandId`/`QueryId` | `SimV2RequestType` `0x3001..=0x3003` |
| Ошибки | `SimErrorV1`/`SimErrorCode` | `SimV2ErrorV1`, `SimErrorCode` при reuse + `SimV2ExtensionCode` |

Версии независимы: `SIM_V2_PROTOCOL_MAJOR=2`, `SIM_V2_PROTOCOL_MINOR=0`,
`SIM_V2_MESSAGE_SCHEMA_VERSION=1`, `SIM_V2_PROVENANCE_SCHEMA_VERSION=1`.
Кодек строгий позиционный (little-endian, explicit limits, trailing bytes
отклоняются). `SimMessageV1::decode` отклоняет v2-кадры как `UnknownMessageKind`,
`SimV2Message::decode` отклоняет v1-кадры; v2-запрос с `request_type` вне
`0x3001..=0x3FFF` отклоняется как `UnknownMessageType`.

## 2. Реестры v2 (permanent, не переиспользуются)

- `SimV2MessageKindV1`: `0x0201 Request`, `0x0202 Reply`.
- `SimV2RequestType`: `0x3001 ProposeIntervention`, `0x3002 ApproveProposal`,
  `0x3003 ExecuteIntervention`; `0x3004..=0x3FFF` резерв.
- `SelectionOriginV1`: `1 Evolved`, `2 UserDirected`, `3 ScenarioDirected`, `4 Mixed`,
  `5 Unassessed`. Внешние интервенции используют только разрешённые значения (§7);
  `Evolved`/`Unassessed` для них запрещены.
- `ActorKindV1` (отдельно от `SelectionOriginV1`): `1 Human`, `2 AiAgent`, `3 Cli`,
  `4 Scenario`, `5 System`.
- `ProvenanceKindV1`: `1 ArtificialGenomeInjection`, `2 ArtificialGenomeReplacement`,
  `3 EnvironmentEdit`.
- `SimV2ExtensionCode`: `1 TargetBusyWithPendingLifecycle`, `2 GenomeIsaIncompatible`,
  `3 ApprovalRequired`, `4 ApprovalInvalid`, `5 ApprovalExpired`,
  `6 ApprovalAlreadyUsed`, `7 IdempotencyConflict`, `8 CheckpointBeforeNotDurable`,
  `9 EnvironmentOperationUnsupported`, `10 ProposalExpired`.

## 3. Конверт запроса (`SimV2Request`)

Порядок полей: `protocol_major:u16=2`, `protocol_minor:u16=0`, `request_id:u128`, `session_id:u128`,
`claimed_actor:ActorId`, `skill:option<SkillRefV1>`, `world_id:[16]`, `branch_id:[16]`,
`world_epoch:u64`, `revision:u64`, `request_type:u16`, `payload`. `request_id` — корреляция и
session-scoped идемпотентность по правилам v1 (`RequestIdConflict`); durable-идемпотентность
интервенции — отдельный `IdempotencyKey`, не `request_id`.

Строковые типы: `ActorId`, `SkillId`, `IdempotencyKey` — UTF-8 `u32 len + bytes`,
непустые, без control-символов, с явными лимитами (§9). `SkillRefV1`:
`skill_id:SkillId`, `version:option<String(1..=64)>`. Skills — только метаданные,
не источник полномочий.

`ProposeInterventionV1` (`0x3001`): `preconditions:PreconditionsV1`,
`idempotency_key:IdempotencyKey`, `intervention:InterventionKindV1`.
`PreconditionsV1`: `world_id:[16]`, `branch_id:[16]`, `world_epoch:u64`,
`expected_tick:u64`, `expected_revision:u64`, `expected_state_hash:option<[32]>`.
`world_id/branch_id/world_epoch` конверта обязаны совпадать с preconditions.

`ApproveProposalV1` (`0x3002`): `proposal_id:[16]`, `content_hash:[32]`,
`approver:ActorId`, `requested_expires_at_tick:option<u64>`. Отправляется только
доверенной локальной UI-сессией; провод не доказывает доверенность.

`InterventionExecuteV1` (`0x3003`): `proposal_id:[16]`, `content_hash:[32]`,
`approval:ApprovalReferenceV1`, `idempotency_key:IdempotencyKey`,
`expected:PreconditionsV1`. `ApprovalReferenceV1`:
`approval_id:[16]`, `proposal_id:[16]`, `content_hash:[32]`; привязка
`approval.proposal_id/content_hash` обязана совпадать с полями execute, а
`world_id/branch_id/world_epoch` `expected` — с конвертом.

## 4. Виды интервенций (`InterventionKindV1`, тег `u16`)

1. `InjectGenomeProposalV1`: `genome_payload` — length-prefixed канонический payload
   `GenomeV1` (`u32 len ≤ MAX_GENOME_BYTES+10`, schema 1, `isa_version≠0`, непустые
   байты), `placement { x_q16_16:i32, y_q16_16:i32, orientation_q16_16:i32 }`,
   `initial_matter_raw:u64`, `initial_energy_raw:u64` (`1..=i64::MAX`),
   `selection_origin:u16` (`UserDirected|Mixed`). Создаёт NEW клетку-основателя;
   существующие клетки не мутируются; масса/энергия — явный внешний вход.
2. `ReplaceGenomeResetVmProposalV1`: `cell_id:u64`,
   `expected_current_genome:GenomeRefV1 { isa_version:u32, digest:[32] }`,
   `replacement_genome` (в том же формате, что genome выше),
   `selection_origin:u16` (`UserDirected|Mixed`). Заменяет геном живой клетки и
   сбрасывает GeneVM; `CellId`/позиция/возраст/линия/связи/остатки ресурсов
   сохраняются, внешний delta массы/энергии равен нулю. Живые правки регистров/
   памяти/IP не выражаются.
3. `EditEnvironmentProposalV1`: `operations` — count `1..=64` + элементы
   `EnvironmentOperationV1` (`u16 tag` + поля), `declared_external_delta`
   (`matter_raw:i64`, `energy_raw:i64`), `audit_label` (1..=128 байт, непустой,
   без control), `selection_origin:u16` (`UserDirected|Mixed|ScenarioDirected`).
   Каталог v1: `1 SetLightChunk { field_id:u16, layer:u16, chunk_x:i32,
   chunk_y:i32, target_q16_16:i32 }`; `2 ApplyMatterPulse { field_id:u16,
   layer:u16, chunk_x:i32, chunk_y:i32, delta_q16_16:i64 ≠ 0 }`. Иных
   операций/универсальных setters нет; `field_id/layer` светового слоя
   проверяются хостом.

   До записи новой команды хост сверяет обе величины с расчётом по
   фактической площади чанка, включая край карты. Свет не даёт мгновенной
   прибавки вещества или энергии. Для импульса вещества масса равна сумме
   изменений по ячейкам. Энергия равна разности потенциалов всей массы мира
   после и до набора операций с округлением каждого потенциала отдельно.
   Например, по 1q токсина в 16×16 ячеек даёт `matter_raw = 16 777 216`
   и `energy_raw = 2 097 152`. Обратная операция меняет оба знака.
   Несовпадение отклоняет весь набор до изменения полей и журнала.
   При воспроизведении старых записей `VGV2INT1` хост сохраняет исходную
   декларацию, сверяет её с заголовком, проверяет массу и учитывает
   вычисленное изменение энергии. Старые записи могли содержать неверную
   энергетическую оценку при правильном физическом балансе.

## 5. Хеш содержимого предложения и DTO

`compute_proposal_content_hash(preconditions, idempotency_key, intervention)`:
`BLAKE3("VGV2PROP1" || canonical(PreconditionsV1) ||
canonical(IdempotencyKey как u32 len+bytes) || canonical(InterventionKindV1))`.
`proposal_id` — назначаемый хостом handle и в хеш не входит. `InterventionProposalV1`:
`proposal_id:[16]`, `content_hash:[32]`, `preconditions`, `idempotency_key`,
`intervention`; decode/encode пересчитывают хеш, расхождение —
`DigestMismatch`.

`ApprovalV1`: `approval_id:[16]`, `proposal_id:[16]`, `content_hash:[32]`,
`approver:ActorId`, `issued_at_tick:u64`, `expires_at_tick:u64`,
`single_use:bool`. Инварианты: `single_use=true`, `expires_at_tick >
issued_at_tick`; одноразовость расходуется хостом при execute.

## 6. Ответ (`SimV2Reply`) и результаты

Поля: `request_id:u128`, `message_type:u16` (эхо `request_type`),
`world_epoch:u64`, `branch_id:[16]`, `revision:u64`, `status:u16` (`SimStatus`
v1), `accepted_at_tick:option<u64>`, `applied_at_tick:option<u64>`,
`effective_from_tick:option<u64>`, `body_tag:u8` (`0 Empty`, `1 Result`,
`2 Error`), `body`. `Rejected`/`Failed` обязаны нести `Error`, остальные статусы —
не `Error`. `Result` tag `u8`: `1 ProposalReceipt { proposal }` (совместим с
`0x3001`); `2 Approval(ApprovalV1)` (`0x3002`); `3 InterventionApplied` (`0x3003`).

`InterventionAppliedV1`: `proposal_id:[16]`, `approval_id:[16]`,
`idempotency_key:IdempotencyKey`, `provenance_kind:u16`, `selection_origin:u16`,
`external_delta` (`matter_raw:i64`, `energy_raw:i64`), `outcome` (`u16 tag`):
`1 InjectedGenome { cell_id:u64, genome:GenomeRefV1 }`; `2 ReplacedGenomeResetVm
{ cell_id:u64, previous_genome:GenomeRefV1, new_genome:GenomeRefV1 }`;
`3 EditedEnvironment { operation_count:u32>0, audit_label }`; затем
`checkpoint_before:[32]`, `checkpoint_after:[32]`,
`counts_as_natural_mutation:bool`. Инварианты: `counts_as_natural_mutation=false`;
`provenance_kind` соответствует outcome; `InjectGenome` требует
`external_delta.matter_raw>0 && energy_raw>0`; `ReplaceGenomeResetVm` требует
нулевой delta; `EditedEnvironment` допускает знаковый delta.

`SimV2ErrorV1 { code, retryable:bool, detail:String(≤512) }`; `code` кодируется
тегом пространства `u8`: `0` → v1 `SimErrorCode` (`u16`), `1` →
`SimV2ExtensionCode` (`u16`). Параллельной таксономии нет; переиспользование
v1-кодов обязательно. Маппинг v1-кодов: stale world/branch/epoch — `Core(StaleEpoch)`;
`expected_revision` — `RevisionConflict`; tick/state hash — `StaleSnapshot`; форма
payload — `InvalidPayload`; геном — `InvalidGenome`; отсутствие — `NotFound`;
состояние/занятость — `InvalidState|Busy`; ресурсы — `InsufficientResources|QuotaExceeded|NoSpace`;
checkpoint/IO — `PersistenceFailure|CheckpointUnavailable`; конфликт `request_id` —
`RequestIdConflict`. Extension: `1 TargetBusyWithPendingLifecycle`, `2 GenomeIsaIncompatible`,
`3..=6 Approval*`, `7 IdempotencyConflict`, `8 CheckpointBeforeNotDurable`,
`9 EnvironmentOperationUnsupported`, `10 ProposalExpired`.

## 7. Провенанс и sidecar-запись

`ClientIdentityV1` (тег `u8`): `1 Claimed(actor:ActorId)`,
`2 Verified { actor:ActorId, verifier:ActorId }`. Проверенная личность
назначается хостом; `claimed_actor` из запроса не является доказательством.
`ProvenanceRecordV1` (sidecar, schema 1): `schema_version:u16`, `provenance_kind`,
`actor_id`, `actor_kind`, `client_identity`, `skill:option<SkillRefV1>`,
`session_id:u128`, `proposal_id:[16]`, `approval:ApprovalReferenceV1`,
`idempotency_key`, `content_hash:[32]`, `world_id:[16]`, `branch_id:[16]`,
`world_epoch:u64`, `applied_at_tick:u64`, `revision:u64`, `selection_origin`,
`external_delta` (`i64 i64`), `counts_as_natural_mutation:bool=false`.
Инварианты: `actor_id == client_identity.actor()`,
`approval.content_hash == content_hash`, origin/delta соответствуют
`provenance_kind`, `counts_as_natural_mutation=false`.

Провенанс — sidecar/audit, **не** входит в payload replay-журнала, checkpoint,
`ManifestV1`, `state_hash` или `ObjectKind`. Промпты и секреты не хранятся.
`SelectionOriginV1` (биологическая атрибуция) отделён от `ActorKindV1`; искусственные
интервенции не считаются естественными мутациями и «Evolved».

## 8. Двухфазный поток и state machine

1. `ProposeIntervention`: хост валидирует/dry-run (genome parsing/ISA, клетка,
   preconditions, ресурсы), назначает `proposal_id`, считает `content_hash`,
   сохраняет предложение в sidecar/policy и отвечает `ProposalReceipt`.
2. `ApproveProposal`: только доверенный локальный UI; хост проверяет proposal и
   `content_hash`, выпускает `ApprovalV1` (single-use, expiry) в policy/sidecar;
   агент не может выпустить approval.
3. `ExecuteIntervention`: проверяются preconditions (`StaleEpoch`, `RevisionConflict`,
   `StaleSnapshot`), сохранённый `IdempotencyKey` (правила повтора ниже),
   approval (binding/expiry/single-use/
   trusted origin), precondition клетки и ISA, затем `checkpoint_before` должен быть
   durable `Committed` (`CheckpointReason::UserIntervention`, иначе
   `CheckpointBeforeNotDurable`). Применение — на границе закоммиченного тика (в `Paused` —
   немедленно с ростом `revision`); после применения — `checkpoint_after`
   (`CheckpointReason::UserIntervention`). Любая ошибка оставляет мир/ветку неизменными.

До записи первой точки хост проверяет ограничения формата и, если задан
[`save_restore_work_budget`](sim-protocol-v1.md), стоимость исходного мира.
Затем воспроизводит изменение на частной копии со своим журналом и
проверяет получившийся мир по тем же правилам. При явном ограничении
бюджет применяется к каждой точке отдельно. Превышение даёт `Rejected`
и `QuotaExceeded`, в деталях указана сторона `checkpoint-before` или
`checkpoint-after`. При таком отказе не появляются новые закрепления,
сохраняются разрешение, остаток квоты исполнения, журнал и состояние
генератора случайных чисел.

В контрольном мире 8 × 8 добавление одной клетки поднимает стоимость
с 1 797 до 1 799 единиц. При лимитах 1 796 и 1 798 отказ происходит на
разных проверках. При лимите 1 799 обе точки открываются.

Хост готовит объекты обеих точек и публикует их в одной транзакции
SQLite вместе с расходом права, квоты и одобрения, записью происхождения
и результатом повтора. Ветка переходит с ожидаемой вершины на исходную
точку и затем на изменённую. В работающий мир новое состояние попадает
только после фиксации транзакции. Границы гарантии описаны в
[спецификации хранения](../persistence-spec.md).

В пределах мира и ветки повтор с тем же ключом возвращает сохранённый
результат только при совпадении исполнителя, хеша содержимого, номера
предложения и номера одобрения. Иначе хост отвечает `IdempotencyConflict`.
Успешный повтор сохраняет тик исходного применения, не тратит право
повторно и не заменяет текущий мир прошлым состоянием.

При пустом поле ключа приложение вычисляет его из канонического
содержимого и предусловий с отдельным префиксом для лаборатории.
Смена адресата или данных требует новой проверки. Введённый вручную
ключ сохраняется. Если команда уже отправлена, приложение дожидается
её ответа и не подписывает старым одобрением другой черновик.

В replay-журнал попадает только применённый канонический внешний вход.
Устаревшие/повторные/чужие/просроченные approval и несовпадающий content
отклоняются; дубликат execute по durable key не применяет интервенцию дважды.

## 9. Явные лимиты

`ActorId` ≤128 Б; `SkillId` ≤128 Б; `SkillRefV1.version` ≤64 Б; `IdempotencyKey`
≤128 Б; `audit_label` ≤128 Б; `EnvironmentOperationV1` — 1..=64 ops; genome
payload ≤`MAX_GENOME_BYTES+10` (4 MiB + заголовок); `error.detail` ≤512 Б (v1);
`initial_matter_raw/energy_raw` ∈ `1..=i64::MAX`; `ApprovalV1` — `single_use=true`
и `expires_at_tick > issued_at_tick`. Тело ограничено длинами полей и `u32`
count-лимитами; лишние байты и неизвестные теги — типизированная ошибка.

## 10. Реализовано и отложено

**Реализовано в `vitagene-protocol::sim_v2`:** `SimV2Message`/`SimV2Request`/
`SimV2Reply`, `SimV2RequestType`, DTO предложений/approval/execute/результатов/
ошибок, `compute_proposal_content_hash`, `ProvenanceRecordV1`, лимиты/валидация,
3 golden-фикстуры и `tests/sim_v2_protocol.rs` (roundtrip, versioning, proptest);
v1-тесты и фикстуры не изменены.

**Реализовано в ядре/хосте (VIT-65 core):** обработка v2-запросов в
`vitagene-scheduler::SimHost` (`request_v2` для untrusted пути и
`request_v2_trusted_ui` с opaque `trusted_ui_context` для approve); policy/
capability-гранты, квоты, proposal/approval lifecycle (content hash, single-use,
expiry, revocation), durable idempotency, `InjectGenome`/`ReplaceGenomeResetVm`/
`EditEnvironment` (интернирование генома, полный сброс VM без правки живых
регистров, спавн клетки с закрытым аудитом массы/энергии, операции среды),
durable checkpoint-before + post `UserIntervention` checkpoint с rollback,
provenance sidecar вне `state_hash`, канонический вход в replay-журнал.
API: `propose`/`approve`/`execute`/`revoke`, `query_provenance`,
`grant_capability*`, `set_quota_limits`. Хост требует репозиторий
(`spawn_with_repository`); execute разрешён только в `Paused`.

**Реализовано в desktop (VIT-65 UI/VIT-70):** SimBridge-транспорт
`V2Request`/`V2TrustedApprove`/`V2Admin`; панель AI Activity / Interventions
(policy grants/revokes, quota, draft/review diff, Propose → diff по
`get_proposal_payload`/content hash → trusted local Approve → Execute →
applied/replay, отзыв, read-only provenance); Genome Lab apply использует этот
же транспорт и показывает checkpoint-before/after и типизированные ошибки.

**Отложено (следующие задачи, не протокол):** `list_approvals` в host API (UI
показывает approvals текущей сессии), UI-настройка quota (сейчас read-only),
read-only MCP-адаптер; удалённый транспорт/аутентификация.
Проверка: `cargo fmt -p vitagene-protocol`, `cargo test -p vitagene-protocol
--offline`, `cargo clippy -p vitagene-protocol --all-targets --offline -- -D warnings`.

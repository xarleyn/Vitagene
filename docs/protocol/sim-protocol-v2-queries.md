# Протокол Simulation Gateway v2.1/v2.2: read-only queries и производные DTO

- **Статус:** принятая спецификация аддитивных раундов v2.1, v2.2, v2.3 и v2.4
  (DTO/кодек реализованы в `vitagene-protocol::sim_v2_queries`; исполнение
  v2.1-запросов хостом реализовано в VIT-81/VIT-83, v2.2-запросов рейтингов —
  в VIT-140, v2.3-запроса `GetEnergyLedger` — в VIT-29, см. §10)
- **Связанные документы:**
  [sim-protocol-v1.md](sim-protocol-v1.md),
  [sim-protocol-v2-extensions.md](sim-protocol-v2-extensions.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [ADR-0021](../adr/0021-cell-careers-and-leaderboards.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [16-game-modes-and-scenarios.md](../16-game-modes-and-scenarios.md),
  [visual-encoding.md](../research/visual-encoding.md),
  [persistence-spec.md](../persistence-spec.md)

## 1. Область и совместимость

Раунд v2.1 добавляет **только read-only наблюдательные запросы и производные
DTO**, которых не хватает для честных панелей инспектора, Debugger, Lineage,
Analytics, Organism, Field layers и World Browser (списки пробелов — в
[13-debugger-contract.md, §13.4/§13.13](../13-debugger-contract.md) и
[visual-encoding.md, §8](../research/visual-encoding.md)).

Границы:

- **v1 не изменён:** bytes, ID-реестры `CommandId`/`QueryId`/`EventType`,
  `SimMessageV1`, `SimRequestV1`, `SimReplyV1`, `SimEventBatchV1`, `SimFrameV1`,
  `TraceEntryV1`/`TracePageV1`, golden-фикстуры и тесты v1 остались прежними.
- **Исполнение на хосте (VIT-94):** тяжёлые read-only запросы v2.1 подчиняются
  локальному `HostLimits.query_work_budget` (детерминированный бюджет работы),
  host/session rate limit и кооперативному `CancelToken`; исчерпание/отмена
  возвращают типизированную ошибку `SimErrorCode::QuotaExceeded`/`Busy` в
  `SimV2QueryReply` без изменения мира, RNG, `revision` и `state_hash`. Wire-DTO
  и версии протокола v2.1 при этом не меняются (расширение аддитивное, вне байтов).
- **Расширение интервенций v2.0 не изменено:** `SimV2Message`,
  `SimV2Request`/`SimV2Reply`, `SimV2RequestType 0x3001..=0x3003`,
  `SimV2MessageKindV1 0x0201/0x0202`, `ProvenanceRecordV1`, golden v2 и тесты v2
  не тронуты; семантика `sim_v2` интервенций не расширялась.
- **v2.1 — отдельный версионированный модуль** `sim_v2_queries` со своим
  верхним кадром, реестрами запросов/результатов и конвертами. Кадр v2.1
  отвергается кодеком v1/v2 как `UnknownMessageKind`, а кадры v1/v2 —
  кодеком v2.1.
- Все новые DTO — **производные наблюдательные представления**. Они не
  входят в `WorldSnapshot`, `ManifestV1`, `state_hash`, `ObjectKind`,
  checkpoint-ы, replay-журнал или `.vgo`/`.vgs` (как `SimFrameV1`), не
  меняют правила мира и не дают UI управлять миром напрямую.
- **v2.3-расширение Energy ledger (VIT-29, ADR-0023):** аддитивный
  read-only запрос `GetEnergyLedger` (`0x400E`) и результат `EnergyLedger`
  (`0x500E`) используют отдельный protocol minor `3` (`ENERGY_LEDGER_MINOR`).
  Они не меняют байты, версии и golden-фикстуры v1/v2.0/v2.1/v2.2; DTO
  строятся из авторитетного `BalanceAudit` и `SimCounters` committed-тика,
  не входят в `state_hash`/снапшоты и не потребляют RNG/`revision`.
- **v2.2-расширение рейтингов (VIT-140, ADR-0021):** аддитивные запросы
  `GetCellScorecard` (`0x400B`), `GetGenomeLeaderboard` (`0x400C`),
  `GetGenomeScorecard` (`0x400D`) и результаты `0x500B..=0x500D` используют
  отдельный protocol minor `2` (`LEADERBOARD_MINOR`), тогда как запросы
  v2.1 сохраняют minor `1` (`SIM_V2_QUERY_PROTOCOL_MINOR`). Расширение не
  меняет байты, версии и golden-фикстуры v1/v2.0/v2.1; его DTO читают
  committed-журнал наблюдений карьеры (VIT-138, ADR-0021) и остаются
  read-only: без изменения мира, RNG, `revision` и `state_hash`.

Версии независимы и строгие:

| Версия | Значение |
| --- | --- |
| `SIM_V2_QUERY_PROTOCOL_MAJOR` | `2` |
| `SIM_V2_QUERY_PROTOCOL_MINOR` | `1` (v2.1 queries) |
| `LEADERBOARD_MINOR` | `2` (v2.2 ranking queries) |
| `ENERGY_LEDGER_MINOR` | `3` (v2.3 energy ledger query) |
| `LINEAGE_EXPLORER_MINOR` | `4` (v2.4 cell lineage explorer queries) |
| `SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION` | `1` |
| `SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION` | `1` |

Неизвестный kind/query/result ID, неподдерживаемая версия протокола или схемы,
неизвестные enum-теги, лишние байты и нарушение canonical-порядка — всегда
типизированная ошибка `ProtocolError`, без паник и OOB.

## 2. Реестры v2.1 (permanent, не переиспользуются)

### 2.1. Верхний кадр и запросы/результаты

| Реестр | ID | Имя | Резерв |
| --- | --- | --- | --- |
| `SimV2QueryMessageKind` | `0x0203` | `Request` | остальные значения не заняты |
| `SimV2QueryMessageKind` | `0x0204` | `Reply` | |
| `SimV2QueryId` | `0x4001` | `GetCellVm` | `0x400E..=0x4FFF` |
| `SimV2QueryId` | `0x4002` | `GetField` | |
| `SimV2QueryId` | `0x4003` | `GetOrganism` | |
| `SimV2QueryId` | `0x4004` | `GetLineage` | |
| `SimV2QueryId` | `0x4005` | `GetAnalytics` | |
| `SimV2QueryId` | `0x4006` | `GetMilestones` | |
| `SimV2QueryId` | `0x4007` | `GetBranches` | |
| `SimV2QueryId` | `0x4008` | `GetTraceV2` | |
| `SimV2QueryId` | `0x4009` | `GetPhenotype` | VIT-83 |
| `SimV2QueryId` | `0x400A` | `GetPhenotypeTable` | VIT-83 |
| `SimV2QueryId` | `0x400B` | `GetCellScorecard` | VIT-140 (minor 2) |
| `SimV2QueryId` | `0x400C` | `GetGenomeLeaderboard` | VIT-140 (minor 2) |
| `SimV2QueryId` | `0x400D` | `GetGenomeScorecard` | VIT-140 (minor 2) |
| `SimV2QueryId` | `0x400E` | `GetEnergyLedger` | VIT-29 (minor 3) |
| `SimV2QueryId` | `0x400F` | `GetLineageMap` | VIT-252 (minor 4) |
| `SimV2QueryId` | `0x4010` | `GetLineageJournal` | VIT-252 (minor 4) |
| `SimV2QueryId` | `0x4011` | `CompareGenomes` | VIT-252 (minor 4) |
| `SimV2QueryId` | `0x4012` | `EvaluatePromoters` | VIT-252 (minor 4) |
| `SimV2QueryId` | `0x4013` | `GetLineageRelationship` | VIT-252 (minor 4) |
| `SimV2QueryId` | `0x4014` | `GetLineageHead` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5001` | `CellVm` | `0x500F..=0x5FFF` |
| `SimV2QueryResultType` | `0x5002` | `FieldTiles` | |
| `SimV2QueryResultType` | `0x5003` | `Organism` | |
| `SimV2QueryResultType` | `0x5004` | `Lineage` | |
| `SimV2QueryResultType` | `0x5005` | `Analytics` | |
| `SimV2QueryResultType` | `0x5006` | `Milestones` | |
| `SimV2QueryResultType` | `0x5007` | `Branches` | |
| `SimV2QueryResultType` | `0x5008` | `TraceV2` | |
| `SimV2QueryResultType` | `0x5009` | `Phenotype` | VIT-83 |
| `SimV2QueryResultType` | `0x500A` | `PhenotypeTable` | VIT-83 |
| `SimV2QueryResultType` | `0x500B` | `CellScorecard` | VIT-140 (minor 2) |
| `SimV2QueryResultType` | `0x500C` | `GenomeLeaderboard` | VIT-140 (minor 2) |
| `SimV2QueryResultType` | `0x500D` | `GenomeScorecard` | VIT-140 (minor 2) |
| `SimV2QueryResultType` | `0x500E` | `EnergyLedger` | VIT-29 (minor 3) |
| `SimV2QueryResultType` | `0x500F` | `LineageMap` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5010` | `LineageJournal` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5011` | `GenomeComparison` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5012` | `PromoterEvaluation` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5013` | `LineageRelationship` | VIT-252 (minor 4) |
| `SimV2QueryResultType` | `0x5014` | `LineageHead` | VIT-252 (minor 4) |

Диапазоны `0x4001..=0x4FFF` (queries) и `0x5001..=0x5FFF` (results) не
пересекаются с v1 (`CommandId 0x0001..=0x0FFF`, `QueryId 0x1001..=0x1FFF`,
`EventType 0x2001..=0x2FFF`, `SimMessageKindV1 1..=4`) и v2.0 (`0x0201/0x0202`,
`SimV2RequestType 0x3001..=0x3FFF`). Зарезервированные значения никогда не
переиспользуются; нумерация постоянна.

Соответствие «запрос → результат» фиксировано (`SimV2QueryId::expected_result_type`
и обратный `SimV2QueryResultType::query_id`): `GetCellVm→CellVm`,
`GetField→FieldTiles`, `GetOrganism→Organism`, `GetLineage→Lineage`,
`GetAnalytics→Analytics`, `GetMilestones→Milestones`, `GetBranches→Branches`,
`GetTraceV2→TraceV2`, `GetPhenotype→Phenotype`,
`GetPhenotypeTable→PhenotypeTable`, `GetCellScorecard→CellScorecard`,
`GetGenomeLeaderboard→GenomeLeaderboard`, `GetGenomeScorecard→GenomeScorecard`,
`GetEnergyLedger→EnergyLedger`, `GetLineageMap→LineageMap`,
`GetLineageJournal→LineageJournal`, `CompareGenomes→GenomeComparison`,
`EvaluatePromoters→PromoterEvaluation`,
`GetLineageRelationship→LineageRelationship`, `GetLineageHead→LineageHead`.
Аддитивные ID `0x4009/0x400A` и `0x5009/0x500A` закреплены за визуальным
фенотипом (VIT-83), `0x400B..=0x400D`/`0x500B..=0x500D` — за рейтингами
(VIT-140), `0x400E`/`0x500E` — за energy ledger (VIT-29),
`0x400F..=0x4014`/`0x500F..=0x5014` — за родословной клетки (VIT-252);
прежние `SIM_V2_QUERY_ID_V1_END=0x4008`/`SIM_V2_QUERY_RESULT_ID_V1_END=0x5008`
сохранены, новые границы — `SIM_V2_QUERY_ID_IMPLEMENTED_END=0x4014` и
`SIM_V2_QUERY_RESULT_ID_IMPLEMENTED_END=0x5014`. `SimV2QueryId::protocol_minor()`
равен `1` для `0x4001..=0x400A`, `2` (`LEADERBOARD_MINOR`) для
`0x400B..=0x400D`, `3` (`ENERGY_LEDGER_MINOR`) для `0x400E` и `4`
(`LINEAGE_EXPLORER_MINOR`) для `0x400F..=0x4014`; конверт запроса обязан
нести именно этот minor.

### 2.2. Семантические enum-реестры (permanent `u16`, теги в wire)

| Реестр | Значения |
| --- | --- |
| `SimV2VmFault` | `1 DivisionByZero`, `2 UnknownOpcode`, `3 InvalidAddress`, `4 InvalidJump`, `5 InvalidOperand` (зеркало `FaultKind`) |
| `SimV2GeneState` | `1 Silenced`, `2 PromoterFalse`, `3 NotReached`, `4 Executing`, `5 Halted`, `6 CutOff` |
| `SimV2PromoterReason` | `1 AllConditionsSatisfied`, `2 AnyConditionSatisfied`, `3 NoConditions`, `4 ConditionsUnsatisfied`, `5 SilencedByEpigenome`, `6 NotEvaluated` |
| `SimV2StopReason` | `1 BudgetExhausted`, `2 OutOfFuel`, `3 AllGenesDone`, `4 NoActiveGenes`, `5 Breakpoint` (зеркало `StopReason`) |
| `SimV2IntentKind` | `1 Move`, `2 Rotate`, `3 Thrust`, `4 Absorb`, `5 Synthesize`, `6 Convert`, `7 Emit`, `8 Receive`, `9 Attach`, `10 Detach`, `11 Transfer`, `12 Replicate`, `13 Divide`, `14 Express`, `15 Silence`, `16 Repair`, `17 Reinforce`, `18 Digest`, `19 Puncture`, `20 Exchange`, `21 Integrate` (порядок `ActionIntent`) |
| `SimV2FieldChannel` | `1 Light`, `2 Nutrients`, `3 Temperature`, `4 Toxins`, `5 Oxygen`, `6 CarbonDioxide`, `7 Signal` (зеркало `FieldChannel`) |
| `SimV2FieldScale` | `1 Absolute`, `2 Relative`, `3 Log` (зеркало `FieldScale`) |
| `SimV2MilestoneCategory` | `1 Generation`, `2 PopulationCrash`, `3 Extinction`, `4 Multicellular`, `5 NewLineage` |
| `SimV2MilestoneReasonKind` | `1 GenerationThreshold`, `2 PopulationCrash`, `3 Extinction`, `4 FirstStableMulticellularLineage`, `5 NewLineage` |
| `SimV2LineageEventKind` | `1 Birth`, `2 Division`, `3 Death`, `4 Mutation`, `5 HorizontalTransfer` |
| `SimV2Topology` | `1 Toroidal`, `2 Bounded` |
| `RankingGroup` (`u8`) | `0 Cells`, `1 Genomes`, `2 Lineages` (VIT-140) |
| `LifeFilter` (`u8`) | `0 All`, `1 Alive`, `2 Dead` (VIT-140) |
| `RankingMetric` (`u8`) | `0 Longevity`, `1 Efficiency`, `2 Reproduction`, `3 Foraging`, `4 Defense`, `5 Innovation`, `6 EnergyRate`, `7 MatterRate`, `8 Offspring`, `9 Actions`, `10 Mutations`, `11 MatterEfficiency`, `12 Age` (VIT-140) |

Числа, Q16.16 (`i32`/`u32` raw), энергия/материя (`u`/`E`/`q`) и идентификаторы
в этих DTO передаются в целочисленном виде; `f32`/`f64` не используются.
Единицы интерпретируются по [13-debugger-contract.md](../13-debugger-contract.md)
(`1u = 256 raw`, `1E = 65536 raw`, `1q = 65536 raw`); UI не пересчитывает
сенсоры/статусы сам и не подменяет `Unavailable` нулём.

## 3. Кадрирование и конверты

Все примитивы — little-endian фиксированной ширины; `option` — тег `0`/`1` и
затем значение; строки — `u32` длина UTF-8 + байты; массивы — `u32` количество
+ элементы в каноническом порядке; без padding. Тело любого конверта/результата
можно кодировать и декодировать отдельно (`encode`/`decode`).

### 3.1. Верхний кадр `SimV2QueryMessage`

```text
kind: u16             // SimV2QueryMessageKind: 0x0203 Request | 0x0204 Reply
schema_version: u16   // 1
body                  // SimV2QueryRequest | SimV2QueryReply
```

Отдельные тела: `SimV2QueryRequest::encode/decode`,
`SimV2QueryReply::encode/decode`, `SimV2QueryResultV1::encode/decode`.

### 3.2. Конверт запроса `SimV2QueryRequest`

```text
protocol_major: u16 = 2
protocol_minor: u16   // 1 для 0x4001..=0x400A; 2 (LEADERBOARD_MINOR) для 0x400B..=0x400D; 3 (ENERGY_LEDGER_MINOR) для 0x400E
request_id: u128
session_id: u128
world_id: [u8; 16]
branch_id: [u8; 16]
world_epoch: u64
revision: u64
query_id: u16         // SimV2QueryId, выводится из payload
payload               // типизируется по query_id
```

`request_id` — корреляция в пределах сессии. `world_epoch` и `branch_id`
конверта обязаны совпадать с `SnapshotRefV1` внутри payload (иначе
`InvalidPayload`). Неизвестный `query_id` (включая резерв и чужие диапазоны) —
`UnknownMessageType(raw)`; неверные `protocol_major/minor` —
`UnsupportedProtocolVersion`.

`SnapshotRefV1` (как в v1): `world_epoch: u64`, `branch_id: [16]`, `tick: u64`,
`revision: u64`, `snapshot_token: option<bytes(1..=64)>`.
`PageRequestV1`: `limit: u32` (`1..=4096`, default `256`), `cursor:
option<bytes(1..=512)>` (непустой, если присутствует; opaque-курсор привязан
хостом к snapshot/фильтрам/epoch).

### 3.3. Конверт ответа `SimV2QueryReply`

```text
request_id: u128
message_type: u16          // эхо query_id
world_epoch: u64
branch_id: [16]
revision: u64
status: u16                // SimStatus v1 (1..=7)
accepted_at_tick: option<u64>
applied_at_tick: option<u64>
effective_from_tick: option<u64>
body_tag: u8               // 0 Empty | 1 Result | 2 Error
body
```

- `body_tag=1 Result`: `result_type: u16` (`SimV2QueryResultType`) + payload
  результата. `result_type` обязан соответствовать `SimV2QueryId`, выведенному
  из `message_type`, иначе `InvalidPayload`.
- `body_tag=2 Error`: `SimV2ErrorV1` в том же wire-формате, что в v2.0:
  `code_space: u8` (`0` → `SimErrorCode u16`, `1` → `SimV2ExtensionCode u16`),
  `retryable: bool`, `detail: String(≤512)`.
- `Rejected`/`Failed` обязаны нести `Error`, остальные статусы — не `Error`.
  Доменные ошибки (`SimV2ErrorV1`) отделены от ошибок кодека (`ProtocolError`).
- Для read-only запросов хост (в следующей волне) использует `Completed` с
  `Result`/`Empty`, либо `Rejected`/`Failed` с `Error` (например,
  `StaleEpoch`/`StaleSnapshot`/`NotFound`).

## 4. Запросы (payload по `query_id`)

Все запросы начинаются с `snapshot: SnapshotRefV1`.

| query_id | Тип payload | Поля после `snapshot` |
| --- | --- | --- |
| `0x4001 GetCellVm` | `GetCellVmQueryV1` | `cell_id: u64` |
| `0x4002 GetField` | `GetFieldQueryV1` | `range: FieldTileRangeV1`, `page: PageRequestV1` |
| `0x4003 GetOrganism` | `GetOrganismQueryV1` | `anchor_cell_id: u64`, `page: PageRequestV1` |
| `0x4004 GetLineage` | `GetLineageQueryV1` | `start_lineage_id: option<u64>`, `include_events: bool`, `page: PageRequestV1` |
| `0x4005 GetAnalytics` | `GetAnalyticsQueryV1` | `from_tick: u64`, `to_tick: u64`, `max_samples: u32` |
| `0x4006 GetMilestones` | `GetMilestonesQueryV1` | `include_detector_state: bool`, `page: PageRequestV1` |
| `0x4007 GetBranches` | `GetBranchesQueryV1` | `page: PageRequestV1` |
| `0x4008 GetTraceV2` | `GetTraceV2QueryV1` | `subscription_id: u64`, `page: PageRequestV1` |
| `0x4009 GetPhenotype` | `GetPhenotypeQueryV1` | `target: PhenotypeTargetV1` |
| `0x400A GetPhenotypeTable` | `GetPhenotypeTableQueryV1` | — (только `snapshot`) |
| `0x400B GetCellScorecard` | `LeaderboardQueryV1` | см. `LeaderboardQueryV1` ниже (minor 2) |
| `0x400C GetGenomeLeaderboard` | `LeaderboardQueryV1` | см. `LeaderboardQueryV1` ниже (minor 2) |
| `0x400D GetGenomeScorecard` | `LeaderboardQueryV1` | см. `LeaderboardQueryV1` ниже (minor 2) |
| `0x400E GetEnergyLedger` | `GetEnergyLedgerQueryV1` | — (только `snapshot`; minor 3) |

`LeaderboardQueryV1` (VIT-140, после `snapshot`): `group: u8` (`RankingGroup`),
`life: u8` (`LifeFilter`), `cell_id: option<u64>`,
`genome: option<GenomeRefV1>` (`bool` + `isa_version: u32` + `digest: [u8;32]`),
`lineage: option<u64>`, `from_tick: u64`, `to_tick: option<u64>`,
`min_age: u64`, `min_observations: u32`, `sort: u8` (`RankingMetric`),
`descending: bool`, `pareto_x: u8`, `pareto_y: u8`, `page: PageRequestV1`.
Конструктор `LeaderboardQueryV1::new(snapshot)` задаёт defaults: `group=Cells`,
`life=All`, все фильтры `None`, `from_tick=0`, `to_tick=None`, `min_age=0`,
`min_observations=1`, `sort=Age`, `descending=true`,
`pareto_x=Efficiency`, `pareto_y=Reproduction`, `page=PageRequestV1::default()`.
Валидация требует `from_tick <= to_tick.unwrap_or(snapshot.tick) <= snapshot.tick`,
`min_observations != 0`, `page.validate()`, `page.limit <= MAX_LEADERBOARD_PAGE`
(`256`; превышение — `LengthLimitExceeded { field: "leaderboard.page", .. }`).
Специфичные правила: `GetCellScorecard` требует `group=Cells` и
`cell_id=Some`, курсор запрещён; `GetGenomeScorecard` требует
(`group=Genomes`,`genome=Some`) или (`group=Lineages`,`lineage=Some`), курсор
запрещён; `GetGenomeLeaderboard` допускает любую группу и `page.cursor=Some`
(токен проверяется по запросу, см. ниже). Scorecard-ответы обязаны содержать
ровно одну строку (`total=1`), иначе хост возвращает `NotFound` (нет данных)
или `InvalidPayload`/`Internal` при нарушении контракта.

Токен курсора лидерборда — 36 байт: `offset: u32` little-endian (число
пропущенных строк, `1..=MAX_LEADERBOARD_SCAN`) + BLAKE3-32 хеш канонического
кодирования этого же `LeaderboardQueryV1` с `page.cursor=None` и добавленным
`u32 offset`. Токен привязан к запросу (включая snapshot, фильтры, сортировку и
оси Pareto); несовпадение/порча/нулевой offset — `InvalidPayload`, offset вне
текущего `total` — доменная `StaleSnapshot` (retryable), устаревший snapshot —
`StaleSnapshot`/`StaleEpoch`. Курсор не является секретной подписью, а
проверяет целостность и привязку к запросу.

`PhenotypeTargetV1` (тег `u8`): `0` → `Genome(GenomeRefV1)`,
`1` → `Cell { cell_id: u64 }`. `GetPhenotype` возвращает derived
`VisualPhenotypeV1` генома из interned store либо генома живой клетки в
привязанном снапшоте; `GetPhenotypeTable` — компактную таблицу слотов для
всех живых клеток (см. §5.9). Неизвестный геном/клетка — `NotFound`, устаревший
снапшот — `StaleSnapshot`/`StaleEpoch`, невалидный payload —
`InvalidPayload`; запросы read-only и не меняют state/RNG/`state_hash`.

`FieldTileRangeV1`: `field_id: u16`, `layer: u16`, `min_chunk_x: i32`,
`min_chunk_y: i32`, `max_chunk_x: i32`, `max_chunk_y: i32`; требуется
`min <= max` по обеим осям и число тайлов
`(max_x-min_x+1)*(max_y-min_y+1) ∈ 1..=256`.

`GetAnalyticsQueryV1` требует `from_tick <= to_tick` и
`max_samples ∈ 1..=1024`. Остальные ограничения — в §8.

## 5. Результаты (payload по `result_type`)

Поля перечислены в порядке wire-кодирования; `encode`/`decode` строго позиционные.
Повторяющиеся списки проверяются на каноническую сортировку (см. §7).

### 5.1. `CellVmViewV1` (`0x5001 CellVm`, ответ на `GetCellVm`)

Поля: `snapshot`, `cell_id: u64`, `vm_tick: u64`, `ip: u32`,
`active_gene: option<u16>`, `halted: bool`, `stop_reason: option<SimV2StopReason>`,
`flags: u8`, `registers: 16 × i32` (Q16.16, `R0..R15`), `memory: 64 байта`
(`u32 len` + bytes; 16 little-endian 32-bit слов), `fuel_q16_16: u32`,
`faults: u32`, `last_fault: option<SimV2VmFault>`, `gene_count: u16`,
`gene_states: [SimV2GeneState]` (длина ровно `gene_count`),
`promoter_reasons: [SimV2PromoterReason]` (длина ровно `gene_count`),
`epigenome: bytes` (битовая маска active/silenced, `ceil(gene_count/8)` байт,
бит `i` — ген `i`, неиспользуемые старшие биты последнего байта обязаны быть 0).

Инварианты: `gene_count ≤ 256`; `active_gene < gene_count`, если присутствует;
`flags` использует только биты `0x07` (`SIM_V2_QUERY_FLAG_EQ=0x01`,
`LT=0x02`, `GT=0x04`). Различаются `vm_tick` (`VmState::tick`) и `tick`
симуляции из `snapshot.tick`.

### 5.2. `FieldTilesResultV1` (`0x5002 FieldTiles`, ответ на `GetField`)

Поля: `snapshot`, `field_id: u16`, `layer: u16`,
`channel: SimV2FieldChannel`, `units: option<String(1..=32)>`,
`scale: SimV2FieldScale`, `derived: bool`, `opacity_q16_16: u32`
(`0..=65536`), `range_min_q16_16: i32`, `range_max_q16_16: i32`
(`min <= max`), `tile_width: u16 = 64`, `tile_height: u16 = 64`,
`tiles: [FieldTileDataV1]`, `catalog: [FieldCatalogEntryV1]`,
`next_cursor: option<bytes(1..=512)>`.

`FieldTileDataV1`: `chunk_x: i32`, `chunk_y: i32`,
`values_q16_16: 4096 × i32` (ровно `FIELD_TILE_VALUES = 64×64`, без внутреннего
count — длина фиксирована). `tiles ≤ 256`, строго возрастают по
`(chunk_x, chunk_y)`.

`FieldCatalogEntryV1`: `field_id: u16`, `layer: u16`, `channel`,
`units: option<String(1..=32)>`, `scale`, `derived: bool`,
`opacity_q16_16: u32`, `range_min_q16_16: i32`, `range_max_q16_16: i32`.
`catalog ≤ 256`, строго возрастает по `(field_id, layer)`. Метаданные дают
честные `units/range/scale/derived/opacity`, каталог слоёв и
`snapshot.tick`; значения тайлов — сырые Q16.16 без пересчёта в UI.

#### Чтение слоя для отрисовки в движущемся мире

По умолчанию хост читает ровно запрошенный снимок. Это правило сохраняется
для `request_v2_query`, сообщений протокола, MCP и методов моста `v2_query`,
`v2_query_field`, `v2_query_field_range`. Если мир успел сделать шаг, такой
запрос со старым тиком получает `StaleSnapshot`.

При отрисовке слоя оболочка может явно вызвать `v2_query_field_overlay`.
Внутри процесса мост передаёт запрос в `SimHost::request_v2_query_latest`,
который также обслуживает визуальные запросы фенотипа клетки и таблицы
фенотипов. Режим выбирается локально и не меняет формат сообщений.

Хост может прочитать `GetField` на более позднем завершённом тике только
при одновременном выполнении всех условий.

- Мир, ветка и эпоха совпадают. Ревизия в конверте равна ревизии исходного
  снимка. С этого снимка тик и ревизия выросли на одно и то же положительное
  число, а текущая ревизия ещё не достигла `u64::MAX`. Дополнительная ревизия
  при редактировании мира исключает такой переход.
- У запроса нет `snapshot_token` и `cursor`.
- Вся запрошенная область помещается на одной странице. Хост сравнивает
  `page.limit` с числом тайлов в прямоугольнике с включёнными границами
  до обрезки по размерам мира. Даже первая страница неполной выборки
  сохраняет привязку к исходному снимку.

Хост читает все тайлы на одном тике и возвращает фактический `snapshot`,
`accepted_at_tick` и `revision`. Оболочка привязывает слой к этому снимку.
Повтор того же визуального запроса с прежними `session_id` и `request_id`
получает сохранённый ответ, пока он есть в кеше. Попытка прочитать по тем
же идентификаторам точный снимок после выдачи более свежего слоя получает
`RequestIdConflict`. Для следующего обновления нужен новый `request_id`.
Лимиты частоты и объёма работы действуют в обоих режимах.

### 5.3. `OrganismViewV1` (`0x5003 Organism`, ответ на `GetOrganism`)

Поля: `snapshot`, `anchor_cell_id: u64`, `organism_id: u64`,
`component_cell_count: u32`, `cell_ids: [u64]`, `next_cursor:
option<bytes(1..=512)>`.

`organism_id` — производный детерминированный handle: минимальный живой
`cell_id` компоненты связности (организм не хранится как объект). Инварианты:
`cell_ids` непуст и содержит `1..=4096` строго возрастающих ID;
`organism_id <= anchor_cell_id` и `organism_id <= cell_ids[0]`;
`component_cell_count >= cell_ids.len()` (размер всей компоненты, даже если
страница частичная).

### 5.4. `LineageViewV1` (`0x5004 Lineage`, ответ на `GetLineage`)

Поля: `snapshot`, `start_lineage_id: option<u64>`,
`nodes: [LineageNodeV1]`, `events: [LineageEventV1]`,
`next_cursor: option<bytes(1..=512)>`.

`LineageNodeV1` (зеркало `LineageRecordV1`): `lineage_id: u64`,
`parent_lineage_id: option<u64>`, `birth_tick: u64`, `birth_depth: u32`,
`genome_digest: [32]`, `mutation_count: u32`.
`nodes ≤ 4096`, строго возрастают по `lineage_id`; `parent_lineage_id !=
Some(lineage_id)`; граф без циклов (проверяется по узлам страницы; ссылка на
родителя вне страницы допустима).

`LineageEventV1`: `sequence: u64`, `tick: u64`, `payload:
LineageEventPayloadV1` (тег `u16` из `SimV2LineageEventKind` + поля).
`events ≤ 4096`, строго возрастают по `(tick, sequence)`. Типизированные
payload:

| Тег | Вариант | Поля |
| --- | --- | --- |
| `1 Birth` | `Birth` | `lineage_id: u64`, `cell_id: u64`, `parent_lineage_id: option<u64>`, `genome: GenomeRefV1` |
| `2 Division` | `Division` | `parent_cell_id: u64`, `child_cell_id: u64`, `parent_lineage_id: u64`, `child_lineage_id: u64`, `genome: GenomeRefV1` |
| `3 Death` | `Death` | `lineage_id: u64`, `cell_id: u64` |
| `4 Mutation` | `Mutation` | `lineage_id: u64`, `cell_id: u64`, `from_genome: GenomeRefV1`, `to_genome: GenomeRefV1` (`from != to`) |
| `5 HorizontalTransfer` | `HorizontalTransfer` | `donor_lineage_id: u64`, `recipient_lineage_id: u64`, `recipient_cell_id: u64`, `genome: GenomeRefV1` |

`GenomeRefV1`: `isa_version: u32`, `digest: [32]`. HGT — отдельный тип события
и не увеличивает вертикальную глубину рождения.

В представлении хоста номер узла совпадает с `LineageEventId`. Деление
с мутацией получает тот же `child_lineage_id`, что и `lineage_id` у мутации
этой дочери в тот же тик, даже когда геном уже встречался. При клонировании
хост наследует известный номер родителя. Для смерти учитывается последнее
известное вхождение генома у этой клетки к тику смерти. Фильтр
`start_lineage_id` включительный, применяется после сопоставления.
Деления и смерти берутся из ограниченной истории сеанса. При отсутствии
точной привязки и для ссылки на родительский геном в узле используется
первое известное событие программы. Это ограничение детализации v1.

### 5.5. `AnalyticsViewV1` (`0x5005 Analytics`, ответ на `GetAnalytics`)

Поля: `snapshot`, `from_tick: u64`, `to_tick: u64`,
`samples: [AnalyticsSampleV1]`, `truncated: bool`.
Инварианты: `from_tick <= to_tick`; `samples ≤ 1024`; строго возрастают по
`tick`; `tick` каждого сэмпла внутри `[from_tick, to_tick]` и
`<= snapshot.tick`; `truncated=true` честно означает, что окно не поместилось
в `max_samples`/лимит.

`AnalyticsSampleV1` (зеркало `MetricRow` из `vitagene-analytics` + totals):
`tick: u64`, `cell_count: u32`, `organism_count: u32`, `unique_genomes: u32`,
`median_birth_depth_q16_16: option<i32>`,
`median_birth_depth_x2: option<u64>`, `p95_birth_depth_q16_16: option<i32>`,
`max_birth_depth: option<u32>`, `mean_energy_q16_16: option<i32>`,
`median_energy_q16_16: option<i32>`, `mean_age_ticks: option<u64>`,
`diversity_q16_16: option<i32>`, `gini_simpson_q16_16: option<i32>`,
`shannon_entropy_q16_16: option<i32>`, `effective_genomes_q16_16: option<i32>`,
`largest_organism_size: option<u32>`,
`mean_organism_size_q16_16: option<i32>`,
`field_totals: [AnalyticsFieldTotalV1]`.

`AnalyticsFieldTotalV1`: `field_id: u16`, `total_q16_16: i32`; не более 256,
строго возрастают по `field_id`. `None` означает отсутствие значения (пустая
популяция/нет данных), а не ноль.

### 5.6. `MilestonesResultV1` (`0x5006 Milestones`, ответ на `GetMilestones`)

Поля: `snapshot`, `events: [MilestoneEventV1]`,
`detector_state: option<DetectorStateV1>`,
`next_cursor: option<bytes(1..=512)>`.

`MilestoneEventV1`: `sequence: u64`, `tick: u64`,
`reasons: [MilestoneReasonV1]` (`1..=32`), `metrics: MilestoneMetricsV1`.
`events ≤ 1024`, строго возрастают по `(tick, sequence)`.

`MilestoneReasonV1` (тег `u16` из `SimV2MilestoneReasonKind` + поля):

| Тег | Вариант | Поля |
| --- | --- | --- |
| `1 GenerationThreshold` | `GenerationThreshold` | `threshold: u32`, `median_birth_depth_q16_16: i32`, `lineage_id: option<u64>` |
| `2 PopulationCrash` | `PopulationCrash` | `baseline: u32`, `population: u32`, `drop_percent: u32` (`≤100`) |
| `3 Extinction` | `Extinction` | `last_population: u32` |
| `4 FirstStableMulticellularLineage` | `FirstStableMulticellularLineage` | `organism_id: u64`, `cell_count: u32`, `sustained_ticks: u64`, `reproduced: bool` |
| `5 NewLineage` | `NewLineage` | `lineage_id: u64`, `novelty_q16_16: i32`, `sustained_ticks: u64` |

`MilestoneMetricsV1`: `population: u32`,
`baseline_population: option<u32>`, `median_birth_depth_q16_16: option<i32>`,
`median_birth_depth_x2: option<u64>`, `max_birth_depth: option<u32>`,
`generation_threshold: option<u32>`, `organism_id: option<u64>`,
`organism_cell_count: option<u32>`, `lineage_id: option<u64>`,
`lineage_distance_q16_16: option<i32>`, `living_descendants: option<u32>`,
`vertical_transmissions: option<u32>`.

`DetectorStateV1` — каноническое типизированное зеркало `DetectorState`
(`vitagene-analytics`), `schema_version: u16 = 1` (иное значение —
`UnsupportedMessageSchemaVersion`):

- `generation: GenerationDetectorStateV1`: `overall_high_water_q16_16:
  option<i32>`, `overall_high_water_x2: option<u64>`,
  `per_lineage_high_water: [LineageHighWaterV1{lineage_id:u64,
  high_water_q16_16:i32}]`, `next_generation_threshold: u32`,
  `highest_threshold_emitted: u32`, `per_lineage_next_threshold:
  [LineageThresholdV1{lineage_id:u64, threshold:u32}]`,
  `per_lineage_highest_threshold_emitted: [LineageThresholdV1]`; все
  per-lineage списки ≤4096 и строго возрастают по `lineage_id`;
- `crash: CrashDetectorStateV1`: `samples: [CrashSampleV1{tick:u64,
  population:u32}]` (≤4096, строго возрастают по `tick`), `armed: bool`,
  `saved_baseline: option<u32>`, `rearm_streak: u32`,
  `cooldown_until_tick: option<u64>`, `last_trigger_tick: option<u64>`,
  `last_sample_tick: option<u64>`, `highest_population: u32`;
- `extinction: ExtinctionDetectorStateV1`: `seen_life: bool`, `emitted: bool`,
  `last_nonzero_population: u32`, `previous_positive: bool`;
- `multicellular: MulticellularDetectorStateV1`: `emitted: bool`,
  `streaks: [MulticellularStreakV1{organism_id:u64, start_tick:u64,
  last_tick:u64, reproduced:bool, max_cell_count:u32}]` (≤4096, строго
  возрастают по `organism_id`, `last_tick >= start_tick`);
- `new_lineage: NewLineageDetectorStateV1`: `emitted_lineages: [u64]`
  (≤65536, строго возрастают), `streaks:
  [LineageNoveltyStreakV1{lineage_id:u64, start_tick:u64, last_tick:u64,
  novelty_q16_16:i32}]` (≤4096, строго возрастают по `lineage_id`,
  `last_tick >= start_tick`);
- `cooldowns: [CooldownEntryV1{category: SimV2MilestoneCategory,
  last_emitted_tick: u64}]` и `emitted_counts:
  [EmittedCountEntryV1{category: SimV2MilestoneCategory, count: u32}]` —
  не более 5 записей (по категориям), строго возрастают по `category.as_u16()`.

Детекторы остаются provisional-эвристиками и не объявляются «first evolved»,
пока происхождение `Unassessed` ([06-interface-gpui.md, §6.8](../06-interface-gpui.md)).

### 5.7. `BranchesViewV1` (`0x5007 Branches`, ответ на `GetBranches`)

Поля: `snapshot`, `world: WorldMetadataViewV1`,
`current_branch_id: [16]`, `branches: [BranchSummaryV1]`,
`next_cursor: option<bytes(1..=512)>`.

`WorldMetadataViewV1` (зеркало конфигурации без persistence-идентичности):
`world_id: [16]`, `seed: u64`, `tick_rate_hz: u16` (≠0), `chunk_size: u16`
(≠0), `width_chunks: u32` (≠0), `height_chunks: u32` (≠0),
`topology: SimV2Topology`, `scenario_id: String(1..=128)`,
`isa_version: u32`, `ruleset_version: u32`, `ruleset_hash: [32]`,
`determinism_profile: String(1..=128)`. Строки непустые, без control-символов.

`BranchSummaryV1`: `branch_id: [16]`, `branch_name: String(1..=256)` (непустое,
без control), `parent_branch_id: option<[16]>` (`!= branch_id`),
`fork_checkpoint_id: option<[32]>`, `head_checkpoint_id: option<[32]>`,
`is_current: bool`. `branches ≤ 1024`, строго возрастают по байтам
`branch_id`; если запись помечена `is_current=true`, её `branch_id` обязан
равняться `current_branch_id`, и наоборот. Ветки/чекпоинты — метаданные
каталога/сессии, не авторитетное состояние мира.

### 5.8. `TracePageV2` (`0x5008 TraceV2`, ответ на `GetTraceV2`)

Поля: `subscription_id: u64`, `world_epoch: u64`, `branch_id: [16]`,
`capacity: u32` (`1..=262144`), `dropped_count: u64`,
`entries: [TraceEntryV2]`, `next_cursor: option<bytes(1..=512)>`.
`entries ≤ 4096`, строго возрастают по `sequence`. При переполнении кольца
старые записи теряются, `dropped_count` растёт, пропуск не «склеивается» как
непрерывная история (v1 `TraceDropped`/gap-семантика сохраняется).

`TraceEntryV2` (новая версия записи; `TraceEntryV1` не изменён):

```text
sequence: u64, tick: u64, cell_id: u64, genome: GenomeRefV1,
gene_index: u16, ip_before: u32, ip_after: u32, instruction_word: u32,
flags_before: u8, flags_after: u8,
fuel_before: u32, fuel_after: u32,
budget_before: u32, budget_after: u32,
energy_before_q16_16: i32, energy_after_q16_16: i32,
register_deltas: count u32 ≤32 × { register_index: u8, before_q16_16: i32, after_q16_16: i32 }
memory_deltas:   count u32 ≤64 × { address: u32, before_raw: u32, after_raw: u32 }
intent: option<ActionIntentPayloadV1>    // option-тег + kind:u16 + payload
fault: option<SimV2VmFault>              // option-тег + fault:u16
promoter_reason: SimV2PromoterReason     // u16
hit_count: u32
```

Инварианты: `flags_before/after` в маске `0x07`; `register_deltas` строго
возрастают по `register_index` (`0..16`); `memory_deltas` строго возрастают по
`address`.

`ActionIntentPayloadV1` — полный типизированный payload `ActionIntent` (тег
`u16` из `SimV2IntentKind`):

| Тег | Вариант | Поля |
| --- | --- | --- |
| `1 Move` | `Move` | `heading: i32`, `distance: i32` |
| `2 Rotate` | `Rotate` | `delta: i32` |
| `3 Thrust` | `Thrust` | `force: i32` |
| `4 Absorb` | `Absorb` | `channel: u8`, `amount: i32` |
| `5 Synthesize` | `Synthesize` | `product: u8`, `amount: i32` |
| `6 Convert` | `Convert` | `from: u8`, `to: u8`, `amount: i32` |
| `7 Emit` | `Emit` | `channel: u8`, `strength: i32` |
| `8 Receive` | `Receive` | `slot: u8` |
| `9 Attach` | `Attach` | `target: i32` |
| `10 Detach` | `Detach` | `target: i32` |
| `11 Transfer` | `Transfer` | `substance: u8`, `amount: i32`, `target: i32` |
| `12 Replicate` | `Replicate` | — |
| `13 Divide` | `Divide` | — |
| `14 Express` | `Express` | `gene: u16` |
| `15 Silence` | `Silence` | `gene: u16` |
| `16 Repair` | `Repair` | `amount: i32` |
| `17 Reinforce` | `Reinforce` | `amount: i32` |
| `18 Digest` | `Digest` | `target: i32`, `amount: i32` |
| `19 Puncture` | `Puncture` | `target: i32` |
| `20 Exchange` | `Exchange` | `partner: i32` |
| `21 Integrate` | `Integrate` | `locus: u16` |

Инварианты: индексы `channel/product/from/to/slot/substance < 16`; `gene/locus
< 256`. `hit_count` — счётчик срабатываний данной точки/условия трассы в
рамках подписки (в v1 отсутствовал; хост заполняет детерминированно).
`TraceEntryV2` закрывает пробелы `ip_after`, `budget_before/after`, полного
`ActionIntent`, причины промотора и hit count из
[13-debugger-contract.md, §13.4](../13-debugger-contract.md).

### 5.9. `VisualPhenotypeV1`, `PhenotypeResultV1` и `PhenotypeTableV1` (`0x5009/0x500A`, VIT-83)

`VisualPhenotypeV1` (52 байта, canonical):
`schema_version: u16 = 1`, `palette_version: u16` (≠0; текущая палитра `1`),
`rgb8: [u8;3]`, `wall_thickness_q16: i32` (`0..=65_536`),
`wall_waviness_q16: i32` (`0..=65_536`), `shape_class: u8` (`0..=4`:
Round/Wavy/Lobed/Rod/Polygon), `shape_param_q16: i32` (`0..=65_536`),
`phenotype_digest: [u8;32]` (`blake3("VPHN1" || palette_version_le ||
decoded_fields_le)` из `vitagene-genome`). `rgb8` и digest — детерминированная
целочисленная функция `PhenotypeV1`/`PHN1` (палитра v1: нейтральный
`#808080`; формулы §4.1 исследования `genome-visual-phenotype.md`, константы
зафиксированы в `vitagene-scheduler::phenotype`). `phenotype_digest` не входит
в `state_hash`; фенотип производный. `VisualPhenotypeV1::encode()/decode()` —
канонические standalone байты; `color_index() = RGB555(rgb8) =
((r>>3)<<10)|((g>>3)<<5)|(b>>3)`.

`PhenotypeResultV1` (ответ `GetPhenotype`): `snapshot`, `genome: GenomeRefV1`,
`cell_id: option<u64>` (`None` для genome-цели, `Some` для cell-цели),
`cassette_present: bool` (`false` — геном без валидной `PHN1`, честный
нейтральный default), `phenotype: VisualPhenotypeV1`.

`PhenotypeTableV1` (ответ `GetPhenotypeTable`, компактные слоты для вьюпорта
без N `GetCell`): `snapshot`, `schema_version: u16 = 1`,
`palette_version: u16`, затем три плотные таблицы:
- `palette`: `u32 count` + `{ slot: u16, color_index: u16,
  phenotype: VisualPhenotypeV1 }`; `slot == index`, строго возрастает по
  `phenotype.phenotype_digest`, `color_index == RGB555(phenotype.rgb8)`,
  `palette_version` совпадает с таблицей;
- `genomes`: `u32 count` + `{ slot: u16, genome: GenomeRefV1 }`;
  `slot == index`, строго возрастает по `(isa_version, digest)`;
- `cells`: `u32 count` + `{ cell_id: u64, genome_slot: u16,
  phenotype_slot: u16 }`; строго возрастает по `cell_id` и покрывает все живые
  клетки; индексы ссылаются на `genomes`/`palette`.

Слоты назначаются в каноническом порядке digest/genome-ref, поэтому таблица
детерминирована между повторами, restore и replay. `SimFrameV1` не изменён:
`FrameCellV1.phenotype_color_index` заполняется тем же `color_index` (RGB555),
а `PhenotypeTableV1` даёт полный 8-битный RGB и слоты для всех клеток. Кэш
хоста `GenomeId -> PhenotypeV1`/`VisualPhenotypeV1` эфемерен, не входит в
снапшот/`state_hash`, не потребляет RNG и пересчитывается детерминированно
после restore; `CellDetailsV1.phenotype_q16_16` (v1 layout не изменён)
заполняется совместимым скаляром `wall_thickness_q16` (0 для default).

### 5.10. `LeaderboardPageV1`, `ScorecardV1` и `FitnessMetricsV1` (`0x500B..=0x500D`, VIT-140)

Общие типы (VIT-138/ADR-0021, `vitagene_protocol::career`):
`CellCareerSummary` — `cell_id: u64`, `genome: GenomeRefV1`,
`lineage_id: u64`, `parent: option<u64>`, `birth_depth: u32`,
`birth_tick: u64`, `observed_from: u64`, `age_ticks: u64`,
`death: option<(u64 death_tick, u8 cause)>`, `counts: CareerCounters`
(`41 × u64` в порядке объявления в `vitagene_protocol::career`). Признак
`partial` — `observed_from > birth_tick`; `censored` — `death = None`.

`FitnessMetricsV1` (16 полей `option<u64>`, порядок wire): `lifespan_ticks`,
`seconds_q16`, `efficiency_q16`, `matter_efficiency_q16`,
`energy_per_child_raw`, `matter_per_child_raw`, `energy_rate_q16`,
`matter_rate_q16`, `reproduction_q16`, `foraging_q16`, `defense_q16`,
`innovation_q16`, `absorption_success_q16`, `attack_success_q16`,
`repair_success_q16`, `transfer_success_q16`. Расчёт полностью целочисленный
(`vitagene_analytics::fitness`, никаких `f32`/`f64`): `partial`-записи
исключаются из всех метрик; complete living (right-censored) дают счётчики и
наблюдённую экспозицию для отношений/скоростей; завершённая продолжительность
жизни (`lifespan_ticks`, `seconds_q16`) считается только по complete dead.
Отсутствующие измерения обозначаются `None`. В `energy_rate_q16` и
`matter_rate_q16` сохранены тип `option<u64>`, масштаб 65536 и единица
измерения (исходные единицы за секунду). Исправление VIT-207 использует
полный беззнаковый Q48.16 с пределом `u64::MAX`. Старые ответы могли быть
ограничены `i32::MAX`. Для сравнения скоростей сервер использует исходные
дроби до округления, поэтому при равных отображаемых значениях следует
сохранять серверный порядок. Остальные Q16.16-поля насыщаются на
`i32::MAX`, исходные значения на `u64::MAX`. Формулы и правила доминирования
зафиксированы в `vitagene_analytics::fitness`.

`ScorecardV1` (порядок wire): `sample: CellCareerSummary` (канонический
представитель группы — запись с минимальным `cell_id`; для одно-клеточной
группы это сама клетка), `living: u32`, `dead: u32`, `partial: u32`,
`total_ticks: u64` (сумма возрастов `career_age_ticks` по включённым записям,
включая partial и living, saturating), `max_age: u64`, `median_age: u64`
(целочисленная медиана возрастов, для чётного n — floor average), `max_depth:
u32`, `totals: CareerCounters` (saturating сумма счётчиков), `metrics:
FitnessMetricsV1`, `rank: u32`, `pareto: option<bool>`, `preview:
option<u16>` (индекс в `LeaderboardPageV1.previews`). `ScorecardV1::key(metric)`
возвращает ключ сортировки/Pareto: метрики из `metrics`; `Age` → `max_age`;
`Offspring`/`Actions`/`Mutations` → соответствующие `totals`, но `None` при
`partial > 0`; `Longevity` → `metrics.lifespan_ticks`. Валидация страницы
проверяет `sample.validate(snapshot.tick)`, `living + dead > 0`,
`partial <= living + dead`, `1 <= rank <= total`, `median_age <= max_age <=
total_ticks`, запрет `lifespan_ticks=Some` при `dead=0`, корректность
`preview`-ссылки на `previews` с тем же `GenomeRefV1`, строгую
последовательность рангов и `rows.len() <= MAX_LEADERBOARD_PAGE`.

`LeaderboardPageV1` (порядок wire): `snapshot: SnapshotRefV1`,
`fitness_version: u16 = FITNESS_VERSION (1)`, `base_hz: u32` (≠0, `base_hz`
мира из `SimConfig.cadence`), `total: u32` (число групп после фильтров и
`min_observations`, `<= MAX_LEADERBOARD_SCAN`), `evicted: u64` (счётчик
вытесненных записей журнала), `next_cursor: option<bytes(1..=512)>` (для
лидерборда ровно 36 байт), `rows: u32 count` (`<= 256`) + `ScorecardV1[]`,
`previews: u32 count` (`<= 256`, `<= rows.len()`) + пары
`(GenomeRefV1, VisualPhenotypeV1)`. Валидация требует строгого возрастания
`previews` по `GenomeRefV1` (уникальные портреты, отсортированные
канонически), согласованности `preview`-индексов, возрастания рангов без
пропусков (`rank[i+1] = rank[i]+1`), `rows.len() <= total`; `next_cursor=Some`
тогда и только тогда, когда последний ранг страницы `< total`; пустая страница
допустима только при `total=0` и без курсора. Для `CellScorecard`/
`GenomeScorecard` `total` обязан быть равен `1`, `next_cursor=None`.

Семантика хоста (`vitagene-scheduler`, VIT-140):
- группировка `Cells` (по `cell_id`), `Genomes` (по каноническому
  `GenomeRefV1` — последнему геному носителя на момент наблюдения),
  `Lineages` (по `lineage_id`); фильтры `life` (`Alive` = `censored`/без
  смерти, `Dead` = `death=Some`), `cell_id`, `genome`, `lineage`,
  `min_age` (возраст `career_age_ticks >= min_age`), `min_observations`
  (число вошедших записей в группе `>= min_observations`);
- временное окно `[from_tick, to_tick]` (по умолчанию `to_tick=snapshot.tick`)
  включает карьеру целиком, если её интервал `[birth_tick, death_tick]` (для
  живой — `[birth_tick, snapshot.tick]`) пересекает окно; расходы/возраст
  внутри окна не пересчитываются и не дробятся;
- `total`/`evicted` отражают сохранённую выборку; при вытеснении запись
  отсутствует и учитывается в `evicted`;
- сортировка по белому списку `sort` (`descending`), отсутствующие ключи
  всегда в конце независимо от направления, детерминированный tie-break —
  `sample.cell_id` по возрастанию; ранги 1..=`total` глобальные;
- `pareto` (`Some(bool)`) считается по двум настраиваемым осям
  `pareto_x`/`pareto_y` (по умолчанию `Efficiency` и `Reproduction`, обе
  максимизируются) по **полному** отфильтрованному набору до пагинации, с
  использованием `pareto_flags`/`scorecard_pareto_keys`; отсутствие
  измерения на оси не помещает точку на фронт и не даёт ей доминировать;
  составной взвешенный балл не вводится;
- `previews` строятся только для строк текущей страницы: уникальные
  `sample.genome` сортируются по `GenomeRefV1` и разрешаются одним
  пакетным проходом по эфемерному host-кэшу фенотипа (`PHN1`/`VisualPhenotypeV1`,
  VIT-83); строки с одинаковым геномом делят один слот `preview`;
- запросы read-only: не потребляют RNG, не меняют `state_hash`, `revision`,
  тик или мир; учитывают `HostLimits.query_work_budget` (заряд за число
  просканированных записей) и `MAX_LEADERBOARD_SCAN` (превышение —
  `QuotaExceeded`).

### 5.11. `EnergyLedgerViewV1` (`0x500E EnergyLedger`, ответ на `GetEnergyLedger`, VIT-29)

Поля в порядке wire-кодирования: `snapshot: SnapshotRefV1`,
`live_cells: u32`; затем плотный список `matter_by_resource`: `u32 count = 6`
+ `EnergyLedgerResourceV1 { resource_id: u8, raw_q: i64 }` (строго
`resource_id = 0..=5` в порядке N, F, B, M, D, X); далее поля материального
аудита `matter_cells_raw: i64`, `matter_fields_raw: i64`,
`matter_organic_raw: i64`, `matter_detritus_pool_raw: i64`,
`matter_total_raw: i64`, `matter_initial_raw: i64`,
`external_matter_input_raw: i64`, `matter_decay_sink_raw: i64`,
`matter_residual_raw: i64`; поля энергетического аудита
`cell_free_energy_raw: i64`, `potential_raw: i64`, `energy_pool_raw: i64`,
`initial_energy_pool_raw: i64`, `external_energy_input_raw: i64`,
`heat_raw: i64`, `energy_residual_raw: i64`, `balanced: bool`; затем
`spend_by_category`: `u32 count ≤ 32` + `EnergyLedgerCostEntryV1 { category:
SimV2EnergyCostCategory (u16), spent_raw: i64 ≥ 0 }`.

Единицы: matter `raw_q` — `q` (`1q = 65536 raw`), energy/heat/spend —
raw Q16.16 (`1E = 65536 raw`, `1u = 256 raw`). `balanced` обязан совпадать с
`matter_residual_raw == 0 && energy_residual_raw == 0`. `spend_by_category`
содержит только ненулевые категории, строго возрастает по `category.as_u16()`
(стабильные ID `SimV2EnergyCostCategory`: 1 `VmFuel`, 2 `Replication`,
3 `Division`, 4 `Maintenance`, 5 `Move`, 6 `Rotate`, 7 `Thrust`, 8 `Attach`,
9 `Transfer`, 10 `Emit`, 11 `Repair`, 12 `Hgt`, 13 `BondUpkeep`,
14 `Transmission`, 15 `TransmissionMaintenance`, 16 `Plasticity`,
17 `Puncture`, 18 `Digest`, 19 `Reinforce`, 20 `ToxinExcretion`,
21 `Fidelity`, 22 `Conjugation`, 23 `EpigenomeInheritance`,
24 `EnvelopeBuild`, 25 `EnvelopeMaint`, 26 `EnvelopeRepair`,
27 `PigmentMaint`, 28 `PhysicsHeat`). `PhysicsHeat` — диагностический
счётчик физики и не входит в химический баланс `energy_residual_raw`.

Семантика хоста: запрос исполняется из committed `Simulation::audit()` и
`Simulation::counters()` без мутации мира/RNG/`revision`/`state_hash`;
`stop`/ошибки не меняют состояние, stale snapshot →
`StaleSnapshot`/`StaleEpoch`, `query_work_budget` расходуется на `live_cells + 1`.
Отсутствующие/неприменимые данные не выдумываются: DTO отражает ровно то, что
есть в авторитетном аудите; категории с нулевым расходом опускаются.

## 6. Соответствие «экран/инструмент → query → статус»

Статусы: **DTO определён** — типизированные запрос/результат и кодек есть в
`vitagene-protocol::sim_v2_queries`; **host execution реализован в SimHost**
(VIT-81: `request_v2_query`/`request_v2_query_message`/`request_v2_query_bytes`)
— сборка ответа из committed-состояния ядра/аналитики/линии; UI-панели
подключаются отдельными задачами и обязаны показывать `Unavailable`/честные
пропуски там, где данных нет.
**Не определён в этой волне** — отдельного запроса/DTO нет, панель остаётся
`Unavailable`.

| Экран / инструмент | Query / DTO | Статус |
| --- | --- | --- |
| Inspector клетки → вкладка VM (регистры, память, флаги, IP, fuel, faults, эпигеном, активный ген, состояния генов) | `GetCellVm` (`0x4001`) → `CellVmViewV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг |
| Inspector клетки → Sensors (Observer / Cell Perspective) | отдельный `Sensors` query/DTO | Не определён в этой волне; `Unavailable` (см. [13-debugger-contract.md, §13.7](../13-debugger-contract.md)) |
| Inspector клетки → Action Inspector / `ActionResolution` | отдельный запрос результатов/причин/резервов намерений | Не определён в этой волне; `Unavailable` (см. [13-debugger-contract.md, §13.8](../13-debugger-contract.md)) |
| Viewport → слои полей (значения тайлов + метаданные `units/range/scale/derived/opacity/tick/catalog`) | `GetField` (`0x4002`) → `FieldTilesResultV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг; кадры v1 `SimFrameV1` не изменены |
| Organism Inspector | `GetOrganism` (`0x4003`) → `OrganismViewV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг |
| Lineage Explorer (DAG и типизированные события, HGT отдельно) | `GetLineage` (`0x4004`) → `LineageViewV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг |
| Timeline / Analytics (графики, единицы, окно, пропуски) | `GetAnalytics` (`0x4005`) → `AnalyticsViewV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг |
| Milestones / Flywheel (события + canonical `DetectorState`) | `GetMilestones` (`0x4006`) → `MilestonesResultV1` / `DetectorStateV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг |
| World Browser / метаданные мира и веток | `GetBranches` (`0x4007`) → `BranchesViewV1` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг; `.vgs` staged import — вне этой волны |
| Debugger / трасса (поля, которых нет в `TraceEntryV1`) | `GetTraceV2` (`0x4008`) → `TracePageV2` / `TraceEntryV2` | DTO определён; host execution реализован в SimHost (VIT-81); UI-панель — следующий шаг; существующие v1 `SubscribeTrace`/`GetTrace` не изменены |
| Inspector / Genome Lab → визуальный фенотип (`PHN1`: RGB, толщина, форма, digest) | `GetPhenotype` (`0x4009`) → `PhenotypeResultV1` / `VisualPhenotypeV1` | DTO определён и исполнен хостом (VIT-83); default без `PHN1` честный `cassette_present=false` |
| Viewport → цвет/слоты всех живых клеток без N `GetCell` | `GetPhenotypeTable` (`0x400A`) → `PhenotypeTableV1` | DTO определён и исполнен хостом (VIT-83); `SimFrameV1.phenotype_color_index` заполняется тем же RGB555-индексом; UI-режим Natural — VIT-84 |
| Scorecard клетки (жизнь, агрегаты, метрики, Pareto, portrait) | `GetCellScorecard` (`0x400B`) → `LeaderboardPageV1` (1 строка) | DTO определён и исполнен хостом (VIT-140, protocol minor 2); UI-панель — следующий шаг |
| Рейтинг геномов/линий/клеток с фильтрами и пагинацией | `GetGenomeLeaderboard` (`0x400C`) → `LeaderboardPageV1` | DTO определён и исполнен хостом (VIT-140, protocol minor 2); UI-панель — следующий шаг |
| Scorecard генома/линии | `GetGenomeScorecard` (`0x400D`) → `LeaderboardPageV1` (1 строка) | DTO определён и исполнен хостом (VIT-140, protocol minor 2); UI-панель — следующий шаг |
| Energy Debugger / энергетический ledger и разбивка расходов | `GetEnergyLedger` (`0x400E`) → `EnergyLedgerViewV1` | DTO определён и исполнен хостом (VIT-29/ADR-0023, protocol minor 3); UI-панель — следующий шаг |
| Debugger / трасса v1 (уже доступные поля) | v1 `SubscribeTrace`/`UnsubscribeTrace`/`GetTrace` (`0x000B`/`0x000C`/`0x100A`) | Работает в v1 без изменений |
| Genome Lab / Editor / Compare / Sandbox | v1 `GetGenome`/`DisassembleGenome`; `InstructionDescriptor`, валидация/apply/сравнение/песочница | Вне этой волны (без изменений v1) |
| Верхняя полоса, статус, скорость, команды | v1 `GetWorldSummary`/`GetCapabilities`/`Play`/`Pause`/`Step`/`CancelStep`/`SetSpeed` | Без изменений v1 |
| Будущие интервенции | v2.0 `sim_v2` (`0x3001..=0x3003`) | DTO/кодек v2.0 без изменений; host core исполнен (VIT-65: policy/approval/idempotency/checkpoints/provenance), desktop UI-поток — VIT-65 follow-up |
| Игровые режимы (Genesis, God Mode, Evolution Lab, Survival, Arena, Directed Evolution, Ecosystem, Observer, Multiverse) | read-only наблюдение через запросы выше; режим — политика сессии/UI, не правило мира | DTO определены; исполнение хостом и UI-режимы отложены ([16-game-modes-and-scenarios.md](../16-game-modes-and-scenarios.md)) |

## 7. Каноническое кодирование и порядок

- Строгий позиционный little-endian кодек; строки/байты — `u32` длина +
  данные; `option` — `0`/`1` + значение; `bool` — только `0`/`1`; enum —
  `u16` (или `u8` там, где указано) с проверкой по permanent-реестру.
- `encode` всегда вызывает `validate()` и пишет поля в фиксированном порядке
  разделов §3–§5. `decode` проверяет лимиты длин/количеств до аллокации,
  валидирует enum-теги/`bool`/`option`, затем `validate()` и `finish()`.
  Лишние байты → `TrailingBytes`; обрыв → `UnexpectedEof`.
- Канонические порядки списков (строгое возрастание ключа; равные ключи →
  `DuplicateEntry`, убывание → `NonCanonicalOrdering`):
  - `field.tiles` — `(chunk_x, chunk_y)`;
  - `field.catalog` — `(field_id, layer)`;
  - `organism.cell_ids` — `cell_id`;
  - `lineage.nodes` — `lineage_id`; `lineage.events` — `(tick, sequence)`;
  - `analytics.samples` — `tick`; `analytics.field_totals` — `field_id`;
  - `milestones.events` — `(tick, sequence)`;
  - `detector.generation.per_lineage_*` — `lineage_id`;
  - `detector.crash.samples` — `tick`;
  - `detector.multicellular.streaks` — `organism_id`;
  - `detector.new_lineage.emitted_lineages` — `lineage_id`;
    `detector.new_lineage.streaks` — `lineage_id`;
  - `detector.cooldowns`, `detector.emitted_counts` — `category.as_u16()`;
  - `branches.entries` — байты `branch_id`;
  - `trace.entries` — `sequence`;
  - `trace.register_deltas` — `register_index`; `trace.memory_deltas` — `address`;
  - `cell_vm.epigenome` — фиксированная длина, неиспользуемые биты нулевые;
  - `leaderboard.rows` — `rank` (строго последовательно `+1`); `leaderboard.previews` — `GenomeRefV1` (строгое возрастание, без дублей; `preview`-индексы ссылаются на тот же геном);
  - `energy_ledger.matter_by_resource` — ровно 6 элементов с `resource_id = 0..=5` по порядку; `energy_ledger.spend_by_category` — `category.as_u16()` (строгое возрастание).

## 8. Явные лимиты

| Поле/структура | Лимит |
| --- | --- |
| `SIM_V2_QUERY_MAX_MESSAGE_BYTES` | `8 MiB` (8388608 Б) на любое сообщение/тело запроса, ответа, результата |
| `PageRequestV1.limit` | `1..=4096`, default `256` |
| `PageRequestV1.cursor`, `next_cursor` | `option<bytes(1..=512)>` (пустой `Some` запрещён) |
| `SnapshotRefV1.snapshot_token` | `option<bytes(1..=64)>` (пустой `Some` запрещён) |
| `GetField` range | `min <= max`; `1..=256` тайлов |
| `FieldTilesResultV1.tiles` / `.catalog` | `≤256` / `≤256` |
| `FieldTileDataV1.values_q16_16` | ровно `4096` (`64×64`); `tile_width=tile_height=64` |
| `units` | `option<String(1..=32)>`, без control-символов |
| `OrganismViewV1.cell_ids` | `1..=4096` непустых ID |
| `LineageViewV1.nodes` / `.events` | `≤4096` / `≤4096` |
| `GetAnalyticsQueryV1.max_samples` | `1..=1024` |
| `AnalyticsViewV1.samples` / `.field_totals` | `≤1024` / `≤256` |
| `MilestonesResultV1.events` | `≤1024` |
| `MilestoneEventV1.reasons` | `1..=32` |
| `DetectorStateV1` per-lineage/streak entries | `≤4096` |
| `CrashDetectorStateV1.samples` | `≤4096` |
| `NewLineageDetectorStateV1.emitted_lineages` | `≤65536` |
| `DetectorStateV1.cooldowns` / `.emitted_counts` | `≤5` (по категориям) |
| `GetBranches` `branches` | `≤1024` |
| `branch_name` | `String(1..=256)`, непустая, без control |
| `scenario_id`, `determinism_profile` | `String(1..=128)`, непустые, без control |
| `GetTraceV2` `capacity` | `1..=262144` |
| `TracePageV2.entries` | `≤4096` |
| `TraceEntryV2.register_deltas` / `.memory_deltas` | `≤32` / `≤64` |
| `CellVmViewV1` registers / memory / genes | `16` / `64` Б / `gene_count ≤256`, эпигеном `ceil(gene_count/8)` Б |
| `CellVmViewV1.flags`, `TraceEntryV2.flags_*` | маска `0x07` |
| `ActionIntentPayloadV1` индексы | каналы `<16`; `gene/locus <256` |
| `VisualPhenotypeV1` поля | `schema_version=1`, `palette_version≠0`, `shape_class≤4`, Q16.16 поля `0..=65_536` |
| `PhenotypeTableV1.cells` | `≤32_768` |
| `PhenotypeTableV1.palette` / `.genomes` | `≤32_768` слотов (плотные, без дублей) |
| `LeaderboardQueryV1.page.limit` / `LeaderboardPageV1.rows` | `1..=256` (`MAX_LEADERBOARD_PAGE`), default `256` |
| `LeaderboardPageV1.total` / просканированные записи | `≤131_072` (`MAX_LEADERBOARD_SCAN`) |
| `LeaderboardPageV1.previews` | `≤ rows.len() ≤256`, строго по возрастанию `GenomeRefV1` |
| `LeaderboardQueryV1` / `ScorecardV1` enum-теги осей/фильтров | значения `RankingGroup`/`LifeFilter`/`RankingMetric` §2.2 (`<`, иначе `InvalidEnumValue`/`InvalidPayload`) |
| `LeaderboardQueryV1.page.cursor` / `next_cursor` | `option<bytes(1..=512)>`; для лидерборда токен ровно 36 Б (offset `u32` + hash 32) |
| `LeaderboardPageV1.base_hz` | `u32 > 0` (иначе `InvalidPayload`) |
| `EnergyLedgerViewV1.matter_by_resource` | ровно 6 записей (`0..=5`, порядок обязателен) |
| `EnergyLedgerViewV1.spend_by_category` | `≤32` записей; `spent_raw ≥ 0`; строго по `category` |
| `EnergyLedgerViewV1.balanced` | обязан равняться `residuals == 0` |
| `SimV2ErrorV1.detail` | `≤512` Б (v1) |

Лимиты — часть контракта: превышение даёт `LengthLimitExceeded { field, actual,
limit }`; никакие длинные поля не читаются/не аллоцируются без проверки.

## 9. Ошибки

| Ситуация | `ProtocolError` |
| --- | --- |
| Неизвестный верхний kind (включая v1 `1..4` и v2.0 `0x0201/0x0202`) | `UnknownMessageKind(raw)` |
| Иная `schema_version` верхнего кадра (`!= 1`) | `UnsupportedMessageSchemaVersion { message: "sim_v2_queries.message", version }` |
| Иные `protocol_major/minor` (`!= 2.1` для `0x4001..=0x400A`, `!= 2.2` для `0x400B..=0x400D` или `!= 2.3` для `0x400E`) | `UnsupportedProtocolVersion { major, minor }` |
| Неизвестный/зарезервированный/чужой `query_id` или эхо `message_type` | `UnknownMessageType(raw)` |
| Неизвестный `result_type` в теле ответа | `InvalidEnumValue { name: "SimV2QueryResultType", value }` |
| Несовпадение типа результата и `query_id`; нарушение инвариантов DTO; неверная связка `status`/`body`; несовпадение `world_epoch`/`branch_id` с `SnapshotRefV1` | `InvalidPayload(detail)` |
| Неизвестный enum-тег, `bool`/`option`-тег не `0`/`1` | `InvalidEnumValue`, `InvalidBool`, `InvalidOptionTag`; для строк — `InvalidUtf8` |
| Превышение лимита длины/количества/размера сообщения | `LengthLimitExceeded { field, actual, limit }` |
| Равные ключи в каноническом списке / нарушение порядка | `DuplicateEntry(field)` / `NonCanonicalOrdering(field)` |
| Обрыв ввода / лишние байты | `UnexpectedEof { needed, available }` / `TrailingBytes(n)` |
| Неподдерживаемая версия `DetectorStateV1` (`schema_version != 1`) | `UnsupportedMessageSchemaVersion { message: "sim_v2_queries.detector_state", version }` |
| Неподдерживаемая версия `VisualPhenotypeV1` / `PhenotypeTableV1` (`schema_version != 1`) | `UnsupportedMessageSchemaVersion { message: "sim_v2_queries.visual_phenotype" \| "sim_v2_queries.phenotype_table", version }` |
| Неизвестный тег `PhenotypeTargetV1` | `InvalidEnumValue { name: "PhenotypeTargetTag", value }` |
| Неизвестный тег `SimV2EnergyCostCategory`; неверное число/порядок ресурсов, `spent_raw<0`, несогласованный `balanced` | `InvalidEnumValue` / `InvalidPayload` |
| Неизвестный тег `RankingGroup`/`LifeFilter`/`RankingMetric`; невалидная связка `LeaderboardQueryV1`/`LeaderboardPageV1`; испорченный/нулевой/несоответствующий запросу курсор лидерборда; `page.limit > 256` | `InvalidPayload` (для лимита страницы — `LengthLimitExceeded { field: "leaderboard.page", .. }` на валидации DTO) |
| Превышение `MAX_LEADERBOARD_SCAN` (число записей/групп лидерборда) | доменная `SimV2ErrorV1` `QuotaExceeded` (не retryable); бюджет работы запроса — `QuotaExceeded` (retryable) |
| Scorecard-цель не найдена/отфильтрована; курсор вне `total` | доменная `NotFound` / `StaleSnapshot` (retryable); устаревший snapshot — `StaleSnapshot`/`StaleEpoch` |
| Доменная ошибка шлюза (stale epoch/snapshot, not found и т. п.) | не `ProtocolError`, а `SimV2ErrorV1` в `body_tag=2` ответа |

## 10. Реализовано и отложено

**Реализовано в `vitagene-protocol::sim_v2_queries`:**

- реестры `SimV2QueryMessageKind` (`0x0203/0x0204`), `SimV2QueryId`
  (`0x4001..=0x400E`), `SimV2QueryResultType` (`0x5001..=0x500E`) и
  семантические enum-реестры §2.2; диапазоны не пересекаются с v1 и v2.0;
  v2.3-запрос/результат `GetEnergyLedger=0x400E`/`EnergyLedger=0x500E`
  (`ENERGY_LEDGER_MINOR=3`, `SimV2EnergyCostCategory`, `EnergyLedgerViewV1`,
  `EnergyLedgerResourceV1`, `EnergyLedgerCostEntryV1`) добавлен аддитивно
  (VIT-29, ADR-0023) и покрыт `tests/energy_ledger_extension.rs` (5 тестов:
  регистры/minor 3, roundtrip query/reply/message, валидация, malformed/
  trailing/неизвестная категория); прежние golden v2.1/v2.2 не изменены;
- `SimV2QueryMessage`, `SimV2QueryRequest`, `SimV2QueryReply`,
  `SimV2QueryReplyBodyV1`, `SimV2QueryResultV1`, 10 запросов/результатов
  v2.1 (`CellVmViewV1`, `FieldTilesResultV1` + `FieldCatalogEntryV1`/
  `FieldTileDataV1`, `OrganismViewV1`, `LineageViewV1` + узлы/события,
  `AnalyticsViewV1` + сэмплы/totals, `MilestonesResultV1` + события/
  `DetectorStateV1`, `BranchesViewV1` + world/branch metadata, `TracePageV2` +
  `TraceEntryV2` + `ActionIntentPayloadV1`, `VisualPhenotypeV1`/
  `PhenotypeResultV1` + `PhenotypeTableV1`/`PhenotypeSlotV1`/`GenomeSlotV1`/
  `CellPhenotypeSlotV1`) и 3 v2.2-запроса/результата рейтингов
  (`LeaderboardQueryV1`, `LeaderboardPageV1`, `ScorecardV1`,
  `FitnessMetricsV1`, `RankingGroup`, `LifeFilter`, `RankingMetric`,
  `FITNESS_VERSION`, `LEADERBOARD_MINOR=2`, `MAX_LEADERBOARD_PAGE=256`,
  `MAX_LEADERBOARD_SCAN=131072`), строгая валидация, canonical-порядки,
  лимиты §8;
- 11 golden-фикстур в `crates/runtime/protocol/tests/fixtures/`:
  `sim_v2_queries_get_cell_vm_request.bin` (146 Б),
  `sim_v2_queries_get_field_request.bin` (169 Б),
  `sim_v2_queries_cell_vm_reply.bin` (332 Б),
  `sim_v2_queries_field_reply.bin` (16657 Б),
  `sim_v2_queries_organism_reply.bin` (183 Б),
  `sim_v2_queries_lineage_reply.bin` (537 Б),
  `sim_v2_queries_analytics_reply.bin` (301 Б),
  `sim_v2_queries_milestones_reply.bin` (605 Б),
  `sim_v2_queries_branches_reply.bin` (441 Б),
  `sim_v2_queries_trace_v2_reply.bin` (397 Б),
  `sim_v2_queries_error_reply.bin` (88 Б);
- `tests/sim_v2_queries_protocol.rs` (20 тестов): golden roundtrip и усечённые
  префиксы, все запросы/результаты/ошибки, versioning/unknown ID/trailing
  bytes, malformed tags, count/size limits, валидация всех DTO, проверка
  уникальности/непересечения/permanent ID, proptest roundtrip (`CellVm`,
  `TraceEntryV2` + `ActionIntentPayloadV1`, `Analytics`, `Lineage`,
  `Milestones`, `VisualPhenotypeV1`/`GetPhenotype`), golden-байты
  `VisualPhenotypeV1` (52 Б) и fuzz-устойчивость произвольных/мутированных
  байтов;
- `tests/leaderboard_extension.rs` (6 тестов): реестры/версии v2.2
  (`0x400B..=0x400D`, minor 2), defaults осей Pareto, roundtrip запросов и
  страниц, tamper/привязка курсора, malformed enum/bool/limit/trailing,
  инварианты `ScorecardV1`/`LeaderboardPageV1`/`previews`/scorecard-`total=1`;
  golden-байты v2.1 не изменены;
- v1- и v2.0-тесты, фикстуры и исходники не изменены (`sim_v2.rs` не
  редактировался, `TraceEntryV1` остался прежним).

**Реализовано хостом (VIT-81, `vitagene-scheduler`):**

- additive API `SimHost::request_v2_query` / `request_v2_query_message` /
  `request_v2_query_bytes` (отдельно от v1 `request` и v2 interventions
  `request_v2`); все 8 запросов строятся из committed-состояния ядра;
- `GetCellVm` из `VmState`+genome store (`stop_reason=None`, т.к. не хранится);
  `GetField` из реальных буферов 7 каналов (64×64 чанки, metadata/range/units);
  `GetOrganism` — component-derived; `GetLineage` из `LineageGraph` +
  session-scoped host Division/Death capture; `GetAnalytics` — `MetricRow` time
  series + latest field totals; `GetMilestones` + canonical `DetectorStateV1`
  детерминированным replay `DetectorConfig`; `GetBranches`/world metadata +
  repository branches; `GetTraceV2` ring из расширенного VIT-44 capture
  (`ip_after`, `budget_before/after`, полный `ActionIntentPayloadV1`,
  `promoter_reason`, `hit_count`), v1 trace не изменён;
- VIT-83: `GetPhenotype` (genome/cell target) и `GetPhenotypeTable` (dense
  palette/genome slots + cell mapping) читают эфемерный host-кэш
  `GenomeId -> PhenotypeV1/VisualPhenotypeV1`; геномы без/с невалидной `PHN1`
  честно возвращают нейтральный default (`cassette_present=false`);
  `CellDetailsV1.phenotype_q16_16` заполняется `wall_thickness_q16`,
  `FrameCellV1.phenotype_color_index` — RGB555 `color_index`; кэш не входит в
  snapshot/`state_hash` и пересчитывается после restore. Persisted v1/v2
  snapshot field `CellPageV1.phenotype_q16_16` не изменяется (сохранение
  exact v1/v2 golden-байтов), живой v1 `GetCell` отдаёт совместимый скаляр;
- VIT-140 (ADR-0021): `GetCellScorecard`/`GetGenomeLeaderboard`/
  `GetGenomeScorecard` исполняются хостом по committed-журналу карьеры
  (`Simulation::careers`/`career_snapshot`), делегируя метрики и Pareto-фронт
  `vitagene_analytics::fitness`; фильтры/окно/группировка/сортировка/
  пагинация/уникальные previews по кэшу фенотипа и лимиты §5.10; протокол
  v2.2 проверен новым `tests/leaderboard_extension.rs`, host-тесты — в
  `vitagene-scheduler` (scorecards, leaderboard, partial/censored, Pareto,
  cursor/staleness/budget); старые golden v1/v2/v2.1 не изменены;
- VIT-143 (ADR-0021): архивный `LeaderboardSnapshotV1`
  (`vitagene_protocol::leaderboard_archive`) — не новый wire-запрос, а
  канонический JSON-артефакт (BLAKE3 digest, `deny_unknown_fields`,
  побайтовая проверка каноничности при импорте) поверх семантики
  `LeaderboardQueryV1`/`ScorecardV1`; хранится в sidecar v2/research artifact
  store, вне `ObjectKind`/`ManifestV1`/`.vgs`/`state_hash`. Экспорт
  JSON/CSV/Markdown, сравнение с явным `Incomparable` и Hall of Fame — в
  `vitagene-analytics::leaderboard_archive`; CLI — `--leaderboard-out` и
  `vitagene-headless leaderboard ...` (подробнее в
  [persistence-spec.md](../persistence-spec.md) и
  [07-evolution-analytics.md](../07-evolution-analytics.md));
- limits/pagination/cursors/staleness: `Busy`, `InvalidState`, `NotFound`,
  `StaleEpoch`, `StaleSnapshot`, `RevisionConflict`, `RequestIdConflict`,
  `InvalidPayload`, `QuotaExceeded`; read-only запросы не мутируют состояние.
- VIT-29 (ADR-0023): `GetEnergyLedger` исполняется хостом (`HostCore::query_energy_ledger`)
  поверх `Simulation::audit()`/`Simulation::counters()`; host-тесты в
  `vitagene-scheduler` (`vit_29_tests::host_energy_ledger_query_is_read_only_and_matches_conservation_audit`)
  проверяют read-only поведение, детерминизм, `balanced`, 6 ресурсов, `VmFuel`
  spend и stale snapshot; v1/v2/v2.1/v2.2 golden не перегенерированы.

**Отложено (следующая волна; не протокол):**

- desktop `SimBridge` v2 query transport и UI Timeline/Analytics/Milestones/
  Event Log реализованы (VIT-69, Overlay::Timeline); World Browser/Lineage
  Explorer/Species UI реализованы (VIT-71, Overlay::WorldBrowser: GetBranches/
  GetLineage/GetOrganism + read-only catalog diagnostics, staged `.vgs`
  preview); Inspector/Debugger/Field панели используют доступные v1/v2
  данные с честными `Unavailable` там, где DTO/полей нет;
- отдельные запросы `Sensors` (Observer/Cell Perspective) и
  `ActionResolution` (успех/причина/резервы намерений), tidy/внутренние
  resource-запросы клетки;
- честные пробелы данных: `stop_reason` (не хранится в `VmState`), исторические
  field totals в analytics, pre-host/restored Division/Death в lineage,
  untracked multicellular/new-lineage детекторы;
- read-only MCP-адаптер; удалённый транспорт/аутентификация; staged `.vgs`
  import и сохранение производных DTO в checkpoint/`state_hash` (не планируется
  по дизайну).

Проверка:

```sh
cargo fmt -p vitagene-protocol
cargo test -p vitagene-protocol --features lineage-fixtures --offline
cargo clippy -p vitagene-protocol --all-targets --offline -- -D warnings
```

## 11. Раунд v2.4: родословная клетки (VIT-252, ADR-0067)

Аддитивный только читающий раунд. Кодек и типы — `lineage_explorer.rs`,
общий типизированный тестовый пример — `lineage_fixture.rs`
(`shared_lineage_fixture_v1()`, feature `lineage-fixtures` только для тестов;
в рабочем приложении feature выключена). Прежние запросы, версии, golden-
байты и сохранения не изменены. Все запросы привязаны к `SnapshotRefV1 и
отклоняют чужой снимок/ветку/эпоху; курсоры дополнительно привязаны к
`world_epoch`/`branch_id`/`tick`/`revision` (snapshot), параметрам запроса
и фокусу/раскрытию. Ответы всегда детерминированно упорядочены
(`nodes` по `cell_id`, `relations` по `relation_id`, `events` по
`(tick, event_id)`, `branches` по `branch_id`, `genes` по индексу,
`instructions` по `(gene_index, pc)`, `constants` по индексу). Ни один
запрос не меняет мир, RNG, журнал команд, паузу, `revision` или
`state_hash`.

| query ID | payload | result ID | результат |
| --- | --- | --- | --- |
| `0x400F` | `GetLineageMapQueryV1` | `0x500F` | `LineageMapViewV1` |
| `0x4010` | `GetLineageJournalQueryV1` | `0x5010` | `LineageJournalViewV1` |
| `0x4011` | `CompareLineageGenomesQueryV1` | `0x5011` | `LineageGenomeComparisonViewV1` |
| `0x4012` | `EvaluateLineagePromotersQueryV1` | `0x5012` | `LineagePromoterEvaluationViewV1` |
| `0x4013` | `GetLineageRelationshipQueryV1` | `0x5013` | `LineageRelationshipViewV1` |
| `0x4014` | `GetLineageHeadQueryV1` | `0x5014` | `LineageHeadViewV1` |

**`GetLineageHead` (аддитивно, VIT-252/VIT-257).** Запрос
`GetLineageHeadQueryV1 { snapshot: SnapshotRefV1 }` разрешает актуальный
зафиксированный снимок для поколения экрана живого мира. Поля `world_id`,
`branch_id` и `world_epoch` проверяются строго (как у остальных запросов:
`NotFound`/`StaleEpoch`), а `tick`/`revision` могут отставать от текущего
состояния; `snapshot_token` обязан отсутствовать (`InvalidPayload`).
Результат `LineageHeadViewV1 { snapshot: SnapshotRefV1 }` содержит текущий
`current_snapshot()` хоста (тот же, что в конверте ответа). Запрос
read-only: не двигает мир, RNG, `revision`, паузу, журнал команд и
`state_hash`. Остальные lineage-запросы и их курсоры по-прежнему требуют
точного совпадения снимка/ветки/эпохи; ослабление действует только на
`GetLineageHead`.

**Запросы.** `GetLineageMap`: `snapshot`, `cell_id: u64`,
`expand_cell_id: option<u64>` (может совпадать с фокусом для подгрузки его
детей/связей), `max_depth: 1..=16`,
`page: PageRequestV1` (`limit` ≤ `SIM_V2_LINEAGE_MAX_NODES = 512`, курсор).
`GetLineageJournal`: `snapshot`, `focus_cell_id: u64`, `page` (≤ 1024
событий). `CompareGenomes`: `snapshot`, `left: GenomeRefV1`,
`right: GenomeRefV1`, `context: option<LineageCompareContextV1 { cell_id,
parent_cell_id }>`, `page` (≤ 2048 строк инструкций за страницу).
`EvaluatePromoters`: `snapshot`, 1..=2 `LineagePromoterTargetV1 { cell_id:
option<u64>, genome: GenomeRefV1, gene_index: u16 }`, общий
`energy_q16_16: i32` (переопределение канала ENERGY=1 игроком).
`GetLineageRelationship`: `snapshot`, `left_cell_id: u64`,
`right_cell_id: u64`.

**Результаты.** Общие перечисления (permanent `u16`): `LineageLifeStatusV1`,
`LineageOriginKindV1`, `LineageRelationKindV1`, `LineageEventKindV1`,
`LineageUnavailableReasonV1`, `LineageCountKindV1`, `LineageBranchFateV1`,
`LineageDeathCauseV1` (коды 1..=7 карьеры + 8 Unknown),
`LineageProgramChangeKindV1`, `LineageGeneDiffKindV1`,
`LineageWordDiffKindV1`, `LineageConstantDiffKindV1`,
`LineageAlignmentBasisV1`, `LineagePromoterLogicV1`,
`LineageConditionSourceKindV1`, `LineageCompareOpV1`,
`LineagePromoterOutcomeV1`, `LineageTruthV1`, `LineageInputOriginV1`,
`LineageRelationshipKindV1`, `LineageGenomeSideV1`. Количества —
`LineageCountV1 { kind, value }` (`Unknown` только с `value = 0`).

- `LineageMapViewV1`: `snapshot`, `focus_cell_id`, `expanded_cell_id`,
  `nodes: Vec<LineageMapNodeV1>`, `relations: Vec<LineageRelationV1>`,
  `focus_events: Vec<LineageJournalEventV1>`, `energy:
  LineageEnergySeriesV1`, `passport: LineagePassportV1`, `family:
  LineageFamilySummaryV1`, `branches: Vec<LineageBranchV1>`,
  `completeness: LineageCompletenessV1`, `next_cursor`. Якоря `focus_cell_id`
  и `expanded_cell_id` возвращаются в `nodes` только на первой странице
  (`cursor == None`); последующие страницы несут только новые узлы (без
  повторов), а клиент объединяет страницы по `cell_id`. Связи выдаются
  один раз — при первом появлении хотя бы одного конца на странице, при
  условии что второй конец уже известен из этой или предыдущих страниц.
  Узел:
  `cell_id`, `status`, `details_available`, `genome: option<GenomeRefV1>`,
  `birth_genome`, `birth_tick: option<u64>`, `death_tick`,
  `birth_depth`, `parent_cell_id`, `origin`, `origin_confirmed`,
  `lineage_id`, `branch_id`, `branch_lane`, `children`/`living_children`
  (`LineageCountV1`), `latest_change: option<LineageProgramChangeV1>`,
  `gaps: Vec<LineageUnavailableReasonV1>` (≤ 64). Связь:
  `relation_id`, `kind` (`Birth`/`CrossoverSource`/`HorizontalTransfer`),
  `from_cell_id: option<u64>`, `from_genome: option<GenomeRefV1>`,
  `from_lineage_id: option<u64>`, `to_cell_id`, `genome`, `tick`,
  `confirmed`, `gaps`. Паспорт содержит биографию, точные/нижние/неизвестные
  счётчики детей и потомков, судьбу ветви, `energy_q16_16`/`biomass_q16_16`
  с `measured_at_tick`, `birth_genome`, `parent_cell_id`,
  `parent_genome_at_division` (программа родителя именно в момент деления),
  `origin_event_id`, `CareerCounters` и `gaps`. История энергии:
  `samples: Vec<{ tick, energy_q16_16, biomass_q16_16: option<i32>,
  segment: u32 }>` (строго по `tick`, `segment` не убывает, ≤ 256),
  `divisions: Vec<{ tick, child_cell_id: option<u64>, child_genome:
  option<GenomeRefV1> }>` (строго по `(tick, child_cell_id)`, ≤ 256),
  `sampling_interval_ticks`, `capacity`, `evicted_samples`,
  `observed_from_tick`, `observed_until_tick`, `gaps`. Временная история
  не соединяет сегменты после загрузки/разрыва и не восстанавливается из
  расходов. Хост ограничивает наблюдение: период 60 тиков, 256 отсчётов
  на клетку, 65 536 отсчётов и 65 536 меток делений на сессию, 16 384
  отслеживаемых клеток; вытеснение отмечается в `gaps`/`evicted_samples`.
- `LineageJournalViewV1`: `snapshot`, `focus_cell_id`, `events`, `branches`,
  `family`, `completeness`, `next_cursor`. Событие:
  `event_id`, `tick`, `sequence`, `kind`, `cell_id`,
  `related_cell_id: option<u64>`, `donor_genome: option<GenomeRefV1>`,
  `genome_before`/`genome_after`, `change: option<LineageProgramChangeV1>`,
  `branch_id`, `lane`, `gaps`. `LineageProgramChangeV1` несёт
  структурированные счётчики изменений, первый затронутый ген/имя,
  пороги ENERGY до/после (`..._q16_16`), признак предположения о
  соответствии и `unavailable`.
- `LineageGenomeComparisonViewV1`: `snapshot`, `left`, `right`,
  `available`, `unavailable_side` (`Left`/`Right`), `unavailable_reason`,
  `left_description`/`right_description` (`LineageGenomeDescriptorV1`:
  версия формата, число генов/инструкций/констант/некодирующих байт,
  `founder_sized`, `mutator: option<LineageMutatorLocusV1 { fidelity_q16,
  weights: 9 × u16, crossover_weight }>`), `alignment`, `provenance:
  LineageCompareProvenanceV1 { event_id, event_kind, event_tick, confirmed }`,
  `summary: LineageGenomeChangeSummaryV1` (структурные счётчики diff, не
  фитнес), `genes: Vec<LineageGeneComparisonV1>` (все позиции, включая
  `Identical`; `promoter_left/right: option<LineagePromoterV1>` заполнены
  `Some(...)` для каждого гена, существующего на этой стороне, даже если
  ген идентичен или промоторы равны; `None` означает только отсутствие
  гена на стороне (`Added`/`Removed`); `promoter_changed` — отдельный
  признак изменения; также возвращаются `priority`, `expression_cost`,
  число инструкций и diff), `instructions: Vec<LineageInstructionDiffV1>`
  (`gene_index`, имена, `pc`, `kind`, слова, `left_text`/`right_text`,
  `left_line`/`right_line`, контекст `left_context`/`right_context` до 4
  строк), `constants: Vec<LineageConstantDiffV1>`,
  `noncoding: LineageNoncodingDiffV1 { changed, left_len, right_len,
  differing_bytes, bytes_added, bytes_removed }`, `total_instruction_diffs`,
  `next_cursor`, `gaps`. Строки инструкций пагинируются курсором; если
  байты версии недоступны/не декодируются — `available = false` и причина,
  совпадение не выдумывается; `available = false` с
  `unavailable_side`/`unavailable_reason` означает недоступную или
  недекодируемую программу, а не «нет различий».
- `LineageCompletenessV1`: `complete` истинно только при пустом `notices`.
  `reliable_from_tick` — честная граница, с которой данные возвращённого
  раздела надёжны: максимум по клеткам компоненты, у которых наблюдение
  началось позже рождения или потерян архив/события; позднее рождение
  клетки само по себе границу не сдвигает; `None`, если границу нельзя
  назвать честно (например, вытеснен архив, тик вытеснения не сохранён).
  `WorkLimitReached` (код 9) — явное уведомление об обрезке текущей
  страницы/обхода по лимиту работы; само по себе оно не сдвигает
  `reliable_from_tick` и не означает недостоверность истории до какого-то
  тика. Ограничение глубины относится к карте и не добавляется в
  `passport.gaps`. Если раскрытие ветви охватило всю известную семью,
  уведомление об ограничении глубины снимается. Ограничения объёма
  вычислений и сообщения о потере архива остаются независимыми.
- `LineagePromoterEvaluationViewV1`: `snapshot`, `energy_q16_16`,
  `targets: Vec<LineagePromoterTargetResultV1>` (1..=2): `genome`,
  `cell_id`, `gene_index`, `gene_name`, `promoter: option<
  LineagePromoterV1 { logic, conditions: Vec<{ source_kind, source_index,
  op, threshold_q16_16 }> }>`, `logic`, `outcome`
  (`Satisfied`/`Unsatisfied`/`Unavailable`), `unavailable_reason`,
  `conditions: Vec<LineagePromoterConditionEvaluationV1 { condition, outcome:
  LineageTruthV1, value_q16_16, origin, unavailable_reason }>`,
  `inputs: Vec<LineagePromoterInputV1 { source_kind, source_index,
  value_q16_16, origin, unavailable_reason }>`. Семантика — штатная
  `Promoter::is_satisfied`: ENERGY=1 задаётся игроком, остальные каналы и
  `GeneActive` берутся из снимка клетки; отсутствие входа/гена/генома даёт
  `Unavailable` с причиной. Результат означает только истинность условия
  промотора и не утверждает исполнение команды или деление.
- `LineageRelationshipViewV1`: `snapshot`, `left_cell_id`, `right_cell_id`,
  `kind` (`SameCell`/`DirectAncestor`/`Siblings`/`Related`/`Unrelated`/
  `Unknown`), `common_ancestors: Vec<LineageCommonAncestorV1 { cell_id,
  generation_gap_left, generation_gap_right, confirmed }>` (≤ 16, строго
  по `cell_id`; при неоднозначности сохраняются все допустимые кандидаты),
  `complete`, `completeness`. `Unrelated` допустим только при полном
  поиске и пустом списке; неполный архив даёт `Unknown`.

Лимиты: `SIM_V2_LINEAGE_MAX_NODES=512`, `RELATIONS=1024`, `EVENTS=1024`,
`ENERGY_SAMPLES=256`, `DIVISIONS=256`, `BRANCHES=256`,
`COMPARE_ROWS=2048`, `PROMOTER_CONDITIONS=32`, `PROMOTER_TARGETS=2`,
`GAPS=64`, `CONTEXT_LINES=4`, `COMMON_ANCESTORS=16`,
`TEXT_BYTES=512`, `NAME_BYTES=64`. Нарушение любого лимита или
канонического порядка — `ProtocolError::LengthLimitExceeded`/
`InvalidPayload`/`InvalidEnumValue`; неизвестный minor — типизированный
`ProtocolError`.

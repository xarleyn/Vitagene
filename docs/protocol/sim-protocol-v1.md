# Протокол Simulation Gateway v1 (`SimMessageV1`)

- **Статус:** принятая спецификация wire-протокола v1 (реализация — `vitagene-protocol::sim`)
- **Связанные документы:** [ADR-0008](../adr/0008-simulation-gateway-v1.md),
  [02-architecture.md](../02-architecture.md),
  [persistence-spec.md](../persistence-spec.md),
  [save-format-v1.md](save-format-v1.md)

## 1. Область и границы

Шлюз принимает команды и запросы от UI/CLI, возвращает типизированные ответы,
наблюдательные события и производные кадры. Владение изменяемым миром остаётся
у headless-ядра; медленный клиент не блокирует тик.

| Тип | Назначение | Хранение / версии |
| --- | --- | --- |
| `WorldSnapshot` / `ManifestV1` | авторитетное состояние для checkpoint-ов | `ObjectKind 1..=14`, `.vgo`/`.vgs`, `state_hash`; без изменений |
| `SimFrameV1` | производный UI-кадр (в v1 только `Full`) | **не** хранится, **не** входит в `ObjectKind`/`state_hash`, камеро-независим (нет `selected_entities`/`view_bounds`) |
| `ViewFrame` | камера, LOD, culling, picking, выделение | `vitagene-render` / UI |

`world_epoch` и `revision` — эфемерное состояние gateway/сессии. Они **не** являются
полями `SchedulerStateV1`/`ManifestV1` и не входят в `state_hash`.

Вне v1: Delta-кадры, durable-журнал всех событий клеток, удалённый транспорт/аутентификация,
intra-instruction stepping, `Recover`, `AcknowledgeEvents`, `CancelJob`,
`InjectGenome`/`EditEnvironment`/`ReplaceGenome`, долговременные `intervention_id`.
`JournalSegmentV1` остаётся журналом только внешних недетерминированных входов.

## 2. Каноническое кодирование и строгая версионность

Все целые — little-endian фиксированной ширины (включая `u128` через
`Encoder::write_u128`/`Decoder::read_u128`); `option` — тег `0`/`1` и затем значение;
строки/байты — `u32` длина + байты; массивы — `u32` количество + элементы в
каноническом порядке; без padding. Любое нарушение — `ProtocolError` без паники/OOB;
trailing bytes отклоняются.

Версии независимы: `ObjectKind`/`.vgo`/`.vgs`, `protocol_major/minor`,
`SIM_MESSAGE_SCHEMA_VERSION_V1 = 1`, `SIM_FRAME_SCHEMA_VERSION_V1 = 1`,
`SIM_EVENT_SCHEMA_VERSION_V1 = 1`, ISA, ruleset, engine build. В v1 строго:
неизвестный kind/тип сообщения, неподдерживаемая версия/схема или trailing bytes →
типизированная ошибка; «пропуск неизвестных опциональных полей minor» не поддерживается.

Кадрирование верхнего уровня `SimMessageV1` (4 байта заголовка + тело):
`kind: u16` (`1=Request, 2=Reply, 3=EventBatch, 4=Frame`), `schema_version: u16 = 1`, `body`.
Тело каждого варианта можно кодировать/декодировать отдельно
(`SimRequestV1::encode/decode`, `SimReplyV1`, `SimEventBatchV1`, `SimFrameV1`).

## 3. Конверт запроса (`SimRequestV1`)

Порядок полей: `protocol_major: u16 = 1`, `protocol_minor: u16 = 0`,
`request_id: u128`, `session_id: u128`, `world_id: [u8;16]`, `branch_id: [u8;16]`,
`world_epoch: u64`, `revision: u64`, `expected_tick: option<u64>`,
`expected_revision: option<u64>`, `message_type: u16`, `payload`.
`message_type` — `CommandId` (`0x0001..=0x0FFF`) или `QueryId` (`0x1001..=0x1FFF`);
он выводится из типизированного enum при кодировании и определяет разбор payload.
Неизвестный ID → `ProtocolError::UnknownMessageType`; неверные major/minor →
`ProtocolError::UnsupportedProtocolVersion`.

## 4. Конверт ответа (`SimReplyV1`)

Порядок полей: `request_id: u128`, `message_type: u16` (эхо типа запроса),
`world_epoch: u64`, `branch_id: [u8;16]`, `revision: u64`, `status: u16`,
`accepted_at_tick: option<u64>`, `applied_at_tick: option<u64>`,
`effective_from_tick: option<u64>`, `body_tag: u8` (`0=Empty, 1=Result, 2=Error`), `body`.

- `Rejected`/`Failed` обязаны нести `Error(SimErrorV1)`; остальные статусы — `Empty` или
  `Result(SimReplyResultV1)`. `Result` должен быть совместим с `message_type`.
- `SimErrorV1 { code: SimErrorCode, retryable: bool, detail: String(≤512) }` — доменная
  ошибка шлюза; ошибки кодека (`ProtocolError`) и `SimErrorCode` разделены.
- Один запрос в v1 получает ровно один окончательный ответ (без промежуточных);
  `Accepted` — для асинхронно принятой работы, `Applied` — немедленное изменение,
  `Completed` — завершено/no-op, `Cancelled` — отменённый `Step`, `Rejected`/`Failed` —
  отказ/сбой с ошибкой. `InProgress` зарегистрирован в реестре статусов для будущих
  промежуточных ответов и в v1 шлюзом не порождается.
- Тики: `accepted_at_tick` — тик принятия, `applied_at_tick` — применения, `effective_from_tick` —
  с какого тика действует эффект (например, `Play`/`Pause`/`SetSpeed`).

## 5. Реестры ID (permanent `u16`, не переиспользуются)

Это отдельные пространства имён, не связанные с `ObjectKind`. Зарезервированные
диапазоны отклоняются кодеком v1.

**`CommandId`** (`0x0001..=0x000E` реализовано; `0x000F..=0x0FFF` резерв, включая
планируемые `InjectGenome`, `EditEnvironment`, `ReplaceGenome`, `CancelJob`, `Recover`):

| ID | Команда | Payload | Результат (`Result`) |
| --- | --- | --- | --- |
| `0001` | `Play` | — | `ControlStateV1` |
| `0002` | `Pause` | — | `ControlStateV1` |
| `0003` | `Step` | `count:u32` (`1..=1_000_000`) | `StepResultV1` |
| `0004` | `SetSpeed` | `numerator:u32`, `denominator:u32` (оба ≠0) | `SpeedResultV1` |
| `0005` | `CancelStep` | — | `ControlStateV1` |
| `0006` | `Save` | `reason:CheckpointReason`, `label?:String(≤256)`, `pin:bool` | `JobStatusV1` |
| `0007` | `Restore` | `checkpoint_id:[u8;32]` | `RestoreResultV1` |
| `0008` | `Fork` | `checkpoint_id:[u8;32]`, `branch_name:String(1..=256)` | `ForkResultV1` |
| `0009` | `SubscribeFrames` | `max_rate_hz:u16(1..=240)`, `frame_kind:u16` (`Full=1`) | `FrameSubscriptionV1` |
| `000A` | `RequestKeyframe` | `subscription_id:u64` | `KeyframeResultV1` |
| `000B` | `SubscribeTrace` | `TraceFilterV1`, `capacity:u32(1..=262144)` | `TraceSubscriptionV1` |
| `000C` | `UnsubscribeTrace` | `subscription_id:u64` | `Empty` (`Completed`) |
| `000D` | `SetBreakpoint` | `BreakpointSpecV1`, `enabled:bool` | `BreakpointResultV1` |
| `000E` | `RemoveBreakpoint` | `breakpoint_id:u64` | `Empty` (`Completed`) |

**`QueryId`** (`0x1001..=0x100A` реализовано; `0x100B..=0x1FFF` резерв):

| ID | Запрос | Payload | Результат |
| --- | --- | --- | --- |
| `1001` | `GetWorldSummary` | `SnapshotRefV1` | `WorldSummaryV1` |
| `1002` | `GetCell` | `SnapshotRefV1`, `cell_id:u64` | `CellDetailsV1` |
| `1003` | `GetCells` | `SnapshotRefV1`, `bounds?:CellBoundsV1`, `PageRequestV1` | `CellPageResultV1` |
| `1004` | `GetGenome` | `GenomeRefV1 { isa_version:u32, digest:[u8;32] }` | `GenomeResultV1` |
| `1005` | `DisassembleGenome` | `GenomeRefV1` | `DisassemblyResultV1` |
| `1006` | `GetCheckpoints` | `branch_id:[u8;16]`, `PageRequestV1` | `CheckpointListV1` |
| `1007` | `GetCheckpoint` | `checkpoint_id:[u8;32]` | `CheckpointSummaryV1` |
| `1008` | `GetJob` | `job_id:u64` | `JobStatusV1` |
| `1009` | `GetCapabilities` | — | `CapabilitiesV1` |
| `100A` | `GetTrace` | `subscription_id:u64`, `PageRequestV1` | `TracePageV1` |

**`EventType`** (`0x2001..=0x200B` зарегистрировано в v1; `0x200C..=0x2012` —
аддитивные VFX-события schema `3` (ADR-0025/VIT-162); `0x2013..=0x2FFF` резерв):

| ID | Событие | Payload |
| --- | --- | --- |
| `2001` | `CellBorn` | `cell_id:u64`, `parent_cell_id?:u64`, `genome:GenomeRefV1`, `birth_depth:u32`, `x_q16_16:i32`, `y_q16_16:i32` |
| `2002` | `CellDied` | `cell_id:u64`, `cause_code:u16`, `age_ticks:u64`, `returned_matter_raw:u64` |
| `2003` | `Mutation` | **versioned payload**: schema `1` по-прежнему `UnsupportedMessageType`; с `event_schema_version = 2` — `MutationEventV2` (VIT-29/ADR-0023: `lineage_event_id:u64`, `mutation_kind:u16`, `cell_id:u64`, `parent_cell_id?:u64`, `genome:GenomeRefV1`, `parent_genomes:GenomeRefV1[]` ≤4, `lineage_id:u64`, `birth_depth:u32`) |
| `2004` | `BreakpointHit` | `breakpoint_id:u64`, `cell_id:u64`, `gene_index:u16`, `ip:u32`, `hit_tick:u64` |
| `2005` | `CheckpointStarted` | `job_id:u64`, `capture_tick:u64` |
| `2006` | `CheckpointCompleted` | `job_id:u64`, `checkpoint_id:[u8;32]`, `captured_tick:u64` |
| `2007` | `CheckpointFailed` | `job_id:u64`, `error:SimErrorV1` |
| `2008` | `TraceDropped` | `subscription_id:u64`, `dropped_count:u64>0`, `oldest_available_sequence:u64` |
| `2009` | `SimulationError` | `code:SimErrorCode`, `recoverable:bool`, `detail:String(≤512)` |
| `200A` | `FrameGap` | `subscription_id:u64`, `last_frame_id:u64`, `next_available_frame_id:u64` (`next > last`) |
| `200B` | `StateChanged` | `state:SimState`, `revision:u64` |
| `200C` | `CellAttack` | schema `3`: `source_cell:u64≠0`, `target_cell:u64≠0` (`source≠target`), `attack_kind:u8` (`Puncture=1`/`Digest=2`), `damage_applied_raw:i32≥0`, `damage_mitigated_raw:i32≥0`, `energy_received_raw:i32≥0`, `biomass_raw:i32≥0`, `membrane_raw:i32≥0`, `ruptured:bool`; для `Puncture` три transfer-поля обязаны быть `0` |
| `200D` | `CellDamage` | schema `3`: `target_cell:u64≠0`, `damage_kind:u8` (`Contact=1`/`Toxin=2`/`Photo=3`/`Thermal=4`/`Other=5`), `requested_raw:i32>0`, `envelope_mitigated_raw:i32≥0`, `pigment_mitigated_raw:i32≥0`, `reinforcement_mitigated_raw:i32≥0`, `applied_raw:i32≥0`; сумма `mitigated + applied ≤ requested` (остаток допустим при летальном клэмпе мембраны) |
| `200E` | `CellTransfer` | `source_cell:u64≠0`, `target_cell:u64≠0` (`source≠target`), `bond_id?:u64` (`Some(0)` запрещён, `None` только при потере привязки), `substance:u8`, `amount_raw:u64>0`. Версия 3 для каналов 0–5 (N/F/B/M/D/X в q/65536), версия 4 только для канала 6 (энергия в u/256) |
| `200F` | `TransmissionImpulse` | schema `3`: `source_cell:u64≠0`, `target_cell:u64≠0` (`source≠target`), `bond_id:u64≠0`, `due_tick:u64`, `amplitude_raw:i64` (знак сохраняется) |
| `2010` | `TransmissionFire` | schema `3`: `cell_id:u64≠0`, `bond_id:u64≠0`, `potential_before_raw:i32`, `threshold_raw:i32>0` (`before ≥ threshold`), `potential_after_raw:i32` (`0 ≤ after ≤ before − threshold`) |
| `2011` | `TransmissionPlasticity` | schema `3`: `cell_id:u64≠0`, `bond_id:u64≠0`, `old_weight_raw:i32`, `new_weight_raw:i32` (`new≠old`), `strengthened:bool` (`== new>old`), `energy_spent_raw:i64≥0` |
| `2012` | `SignalEmit` | schema `3`: `cell_id:u64≠0`, `channel:u8` (`0..=15`), `strength_raw:i32>0` |

Поля VFX-payload-ов кодируются позиционно little-endian в порядке таблицы;
`attack_kind`/`damage_kind`/`channel`/`substance` — один байт, `bond_id` —
`option tag (0/1) + u64` для `CellTransfer` и `u64` для transmission-событий.
`CellAttack`/`CellDamage`/`CellTransfer`/transmission-события/`SignalEmit`
используют `event_schema_version = 3`, за исключением прямой передачи
энергии в [профиле 11](../adr/0053-circulation.md), у которой версия 4.
Несовместимая пара канала и версии отклоняется с `UnsupportedMessageSchemaVersion`
(`message = "sim.event"`). Старые события остаются schema `1`, `Mutation` —
schema `2` без изменения байтов. Хост эмитит эти события на границе завершённого
тика в существующий наблюдательный поток (`SimEventBatchV1`/`drain_events`),
упорядочивая категории и записи внутри них детерминированно; переполнение
буфера/невозможность консистентно восстановить поля считаются в явном счётчике
потерь хоста (`SimHost::lost_event_count`), без тихой потери и без выдуманных
значений.

Прочие реестры: `SimMessageKindV1` (`Request=1..Frame=4`), `SimStatus`
(`Accepted=1, Applied=2, InProgress=3, Completed=4, Rejected=5, Cancelled=6, Failed=7`),
`SimState` (`Paused=1, Running=2, Stepping=3, Restoring=4, Error=5`),
`JobStateV1` (`Queued=1, Writing=2, Committed=3, Failed=4`), `FrameKindV1`
(`Full=1`; `Delta=2` зарезервирован и отклоняется), `BreakpointSpecKindV1`
(`GeneEntry=1, Ip=2, Opcode=3, RegisterChange=4, Fault=5, IntentFormed=6, DivisionOrDeath=7, MemoryWrite=8`),
`StepStopReasonV1` (`Completed=1, Breakpoint=2, Cancelled=3`).
`SimErrorCode`: `1 InvalidState, 2 InvalidPayload, 3 StaleEpoch, 4 RevisionConflict,
5 StaleSnapshot, 6 Busy, 7 UnsupportedVersion, 8 NotFound, 9 RequestIdConflict,
10 TraceOverflow, 11 FrameGap, 12 Internal, 13 QuotaExceeded, 14 InsufficientResources,
15 NoSpace, 16 InvalidGenome, 17 CheckpointUnavailable, 18 PersistenceFailure,
19 RecoveryRequired, 20 InvalidArgument`.

## 6. Ключевые DTO и лимиты

- `SnapshotRefV1 { world_epoch:u64, branch_id, tick:u64, revision:u64, snapshot_token?:bytes(1..=64) }`.
- `PageRequestV1 { limit:u32 (1..=4096, default 256), cursor?:bytes(1..=512) }`; курсор
  непрозрачен и привязан шлюзом к snapshot/сортировке/фильтрам/epoch; устаревший →
  `StaleSnapshot`.
- `TraceFilterV1 { cell_ids≤16 (строго возр.), gene_ids≤128 (строго возр.), opcode_mask?:u64,
  only_faults, include_registers, include_memory_writes, include_intents }`.
- `BreakpointSpecV1`: `GeneEntry{gene_index}`, `Ip{ip}`, `Opcode{opcode}`,
  `RegisterChange{register_index}`, `Fault`, `IntentFormed`, `DivisionOrDeath`,
  `MemoryWrite{address:u8}` (+`cell_id`). `MemoryWrite` — аддитивный
  memory-watchpoint (VIT-29/ADR-0023): `address` — слово RAM `0..=15`,
  срабатывание на границе завершённого тика при записи слова; адрес вне
  `0..=15` никогда не матчится. Прежние specs и их байты не изменены.
- `JobStatusV1 { job_id, state:JobStateV1, capture_tick?, checkpoint_id?, error? }`:
  `Committed` требует `checkpoint_id` и не имеет `error`; `Failed` требует `error` без
  `checkpoint_id`; `Queued`/`Writing` не имеют ни того, ни другого.
- `CheckpointSummaryV1` — поля манифеста (`checkpoint_id, world_id, branch_id, tick,
  sim_time_q32_32, reasons, parent_checkpoint_id?, engine_build_id, ruleset_hash, isa_version,
  snapshot_schema_version, determinism_profile, state_hash, section_count`) плюс
  каталоговые `label?`/`pinned` (не входят в манифест/`state_hash`).
  `CheckpointSummaryV1::from_manifest` собирает каноническую сводку.
- `CapabilitiesV1::v1()` сообщает версии, лимиты и `supports_delta_frames=false`,
  `supports_intra_instruction_step=false`.
- `GenomeResultV1` проверяет, что `digest == GenomeV1::compute_genome_hash(isa_version, bytes)`.
- `TraceEntryV1` содержит `sequence, tick, cell_id, genome, gene_index, ip_before,
  instruction_word, flags_before/after, fuel_before/after, energy_before/after_q16_16,
  register_deltas (≤32, по register_index), memory_deltas (≤64, по address), intent?, fault?`.

**`SimFrameV1`** (тело): `schema_version:u16=1`, `frame_id:u64≠0`, `frame_kind:u16`
(`Full=1`; `Delta` не принимается), `base_frame_id:option<u64>` (в v1 обязан
отсутствовать), `world_id`, `branch_id`, `world_epoch:u64`, `revision:u64`, `tick:u64`,
`summary`, `cells`, `bonds`, `field_tiles`. `summary` = `cell_count:u32, bond_count:u32,
field_tile_count:u32` (равны длинам массивов), `state:SimState`, `speed_numerator/denominator`
(≠0), `sim_time_q32_32:i64`, `median_birth_depth_q16_16?:i64`, `max_birth_depth:u32`.
`FrameCellV1`: `cell_id:u64, render_id:u64, x/y/vx/vy/radius/energy_q16_16:i32,
kind:u16, visual_flags:u16, phenotype_color_index:u16` (Q16.16/raw, без float),
сортировка строго по `cell_id`. `FrameBondV1`: `bond_id:u64, cell_a_id:u64, cell_b_id:u64`
(`a < b`), `rest_length_q16_16:i32≥0, strain_q16_16:i32, kind:u16, visual_flags:u16`,
сортировка строго по `bond_id`. `field_tiles` — `FieldTileV1` 64×64, ≤256, строго по
`(field_id, layer, chunk_x, chunk_y)`; может быть пустым.

В `FrameCellV1.visual_flags` при установленном бите 15 (`ACTIVITY_AVAILABLE`)
бит 8 (`REINFORCED`) отмечает оплаченное усиление оболочки, бит 9
(`TOXIN_RELEASE`) — успешный активный выброс X. Учитываются тики возраста
от 0 до `ceil(base_hz / 2) − 1`. По [ADR-0036](../adr/0036-filter-bay.md)
в том же окне бит 10 (`TOXIN_UPTAKE`) означает положительное поглощение X
из поля, бит 11 (`DETOXIFICATION`) — успешную реакцию 6. Переработка
внутреннего запаса может произойти позже или в другой точке. Отказ из-за
нехватки кислорода оставляет прежнюю отметку до её обычного истечения.
В правилах 7 бит 12 (`ALARM`) показывает оплаченную передачу сигнала
в ответ на удар, бит 13 (`OPEN_GAP`) указывает на действующий след разрыва
у этой клетки, бит 14 (`REGROWN`) отмечает дочь, закрывшую место потери.
Для тревоги и рождения действует то же окно в полсекунды.
Биты независимы и могут сочетаться. Они не показывают текущий запас
защиты, количество перенесённого X или его концентрацию в воде.
Старый поставщик может не передавать эти отметки. Размер и версия строки
сохраняются. Подробнее в [ADR-0035](../adr/0035-guarded-lagoon.md).

Явные лимиты v1: `Step.count ≤ 1_000_000`; страница `1..=4096` (default 256);
`cursor/token ≤ 512/64` байт; трасса — 16 клеток, 128 генов, ring default `16_384`,
max `262_144`; `SimEventBatchV1` ≤1024 событий; `SimFrameV1` — ≤131_072 клеток,
≤262_144 связей, ≤256 тайлов, тело ≤32 MiB; genome ≤4 MiB; detail/mnemonic/operands
≤512/32/128; disassembly ≤65_536 инструкций; имена/метки ≤256; checkpoint reasons ≤64.

**Host/session-лимиты и кооперативные дедлайны (VIT-94, вне wire-байтов v1).**
Хост-политика задаётся локальным `HostLimits` (валидируется до spawn, не входит в
`state_hash`/чекпоинты/`.vgs` и не меняет v1 golden-байты):

- `max_trace_subscriptions = 8`, `max_trace_ring_bytes = 16 MiB` (учёт резерва
  capacity по фиксированной стоимости записи v1+v2.1 ring), `max_breakpoints = 256`;
- `max_pending_requests = 64` (bounded-очередь запросов; при заполнении — типизированный
  `Busy` до обработки), `max_pending_jobs = 32` (очередь Save),
  `max_requests_per_window = 2048` за `60 000 ms` (`QuotaExceeded`);
- `step_tick_budget = 100_000` (детерминированный дедлайн: `Step` сверх бюджета
  завершает ровно `budget` тиков и отвечает `SimStatus::Cancelled` +
  `StepStopReasonV1::Cancelled` с честным `completed_count`; RNG/`state_hash` не
  затрагиваются; wire-лимит `Step.count ≤ 1_000_000` не изменён);
- `query_work_budget = 1_000_000` детерминированных единиц на тяжёлый запрос
  (`GetCells`/`GetTrace`/`GetField`/…); исчерпание — `QuotaExceeded` без мутации мира;
- `save_restore_work_budget` по умолчанию отключён (`u64::MAX`). Хост может
  явно ограничить работу со снимком. `CancelToken` отменяет шаг, запрос
  или сохранение на безопасных границах.

У `Save`, `Restore` и `Fork` одна оценка работы со снимком v2. Хост считает
по единице за клетку, состояние VM, запись предка в каждом фрагменте и
сохранённый счётчик инструкций, включая погибших клеток в расширении v12.
Связь стоит две единицы. Размер каждого генома округляется вверх до целых
блоков по 64 байта, по единице за блок. Каждый канал поля добавляет
`4 × ширина × высота` единиц за текущий и следующий буферы.

Для `Save` расчёт проходит до копирования снимка, для `Restore` и `Fork` —
после чтения, до замены мира. Превышение явно заданного бюджета даёт `QuotaExceeded`.
Например, мир 640 × 640 с семью каналами и одной стартовой клеткой G0
требует 11 468 805 единиц. Стандартный хост выполняет все три операции.
Если при создании хоста явно задать бюджет 10 000 000, он отклонит такое
сохранение до создания задания и записи файлов.

Тот же расчёт применяется отдельно к каждой закрепляемой точке
[вмешательства v2](sim-protocol-v2-extensions.md#8-двухфазный-поток-и-state-machine).
Если одной из двух точек недостаточно бюджета, хост отклоняет запрос
до первой записи. Бюджет задаётся на отдельную точку.

До выдачи номера задания `Save` хост отдельно проверяет следующие границы
формата и хранилища. При нарушении возвращается `Rejected` с `retryable = false`.

| Что проверяется | Когда хост отклоняет запрос | Код |
| --- | --- | --- |
| Число записей `long_state.cell_instructions` | Больше 8 388 608, включая погибших | `PersistenceFailure` |
| Число позиций в сетке поля | Больше `V2_MAX_CELLS` | `PersistenceFailure` |
| Родословные групп | Свыше 8 388 608 номеров в группе либо 268 435 456 по всем группам | `PersistenceFailure` |
| Длина секции `EvolutionState` или `FieldTile` | Больше 256 МиБ после [кодирования родословных](../adr/0050-compact-organism-history.md) и до разбиения | `PersistenceFailure` |
| Самый большой объект этих секций или страница расширенной истории | Больше `max_raw_bytes` текущего хранилища | `NoSpace` |

Для площади сетки `A` и числа каналов `C` объект `FieldTile` занимает
`27 + 17 × C + (24 + 8 × C) × A` байт. При 1024 × 1024 и семи каналах
получается 83 886 226 байт. По [ADR-0033](../adr/0033-paged-checkpoint-sections.md)
это 21 страница. Для одной клетки G0 нужно 29 360 133 единицы работы.
Стандартный хост сохраняет и открывает такое поле.
[Проверки границ](../../crates/vitagene-scheduler/tests/unit/host_snapshot_size_tests.rs)
сверяют расчёт с кодеком при 1, 2 и 16 сигнальных каналах.

На самой границе проверка проходит. Остальные проверки записи и сжатия
выполняет хранилище. Например, если в цепочке из 4096 клеток по порядку
погибнут все чётные, останутся 2048 отдельных клеток. Вместе со списками
предков секция займёт 67 174 410 байт. Хост сохранит 17 страниц с полными
списками предков. При превышении старой границы истории в 1 048 576 клеток
включается расширение 13 планировщика. В обоих случаях полная страница
занимает 4 194 318 байт с заголовком. Настройки хранилища не меняют
границу разбиения. Понижение местного лимита может запретить запись.

MCP-адаптер ограничивает параллельные вызовы (`MAX_GATEWAY_IN_FLIGHT = 4`),
частоту запросов и по таймауту отменяет host-запрос, дожидается завершения и
освобождает worker-слот (следующий запрос обслуживается).

<a id="vit-147"></a>

### Хеш состояния в локальном MCP (VIT-147)

Двоичные структуры `CapabilitiesV1`, `WorldSummaryV1` и версии Gateway
остаются прежними. Локальный адаптер дополняет JSON-ответы
`get_capabilities`, `get_world_summary` и `vitagene://world/summary`
полем `data.state_hash`. Читать его можно без управления миром.

| Поле | Смысл |
| --- | --- |
| `schema_version` | Версия представления поля в MCP. Текущий сервер всегда указывает `1`. При чтении ответов старых версий допустимо отсутствие ключа |
| `available` | Обязательный признак наличия проверенного значения |
| `state_hash` | Только при `available=true`. 64 строчные шестнадцатеричные цифры, результат `Simulation::state_hash()` (BLAKE3-256), как в отчёте `vitagene-headless` |
| `reason` | Только при `available=false`. Причина недоступности, например таймаут при расчёте |

Версия JSON независима от версии правил мира. Для хеша симуляции действуют
домены `vitagene-sim-state-v1` и `vitagene-sim-state-v2` по версии правил.
Хеш манифеста сохранения и `launch.genesis_binding_v1` имеют собственные
области применения и могут отличаться от хеша текущего состояния.

Локальный `SimHost::state_hash()` последовательно обрабатывается тем же
потоком, что и команды. Адаптер удерживает один экземпляр шлюза, получает
`SnapshotRefV1` до чтения хеша и повторно проверяет его после чтения.
Должны совпасть эпоха, ветка, тик, ревизия и маркер снимка. Смена активного
мира через `reset_world` также делает результат прежнего шлюза устаревшим.
При расхождении запрос чтения возвращает `StaleSnapshot` без значения хеша.
В режиме управления отдельный `get_state_hash` сохраняет строку
`data.state_hash` и ту же проверку снимка. Уже выполненные команды
`play_world` и `pause_world` при смене снимка возвращают результат команды
с `available=false`, чтобы клиент не повторял команду ради хеша.

Для `get_world_summary` и `get_state_hash` можно задать ожидаемые
`snapshot_tick` и `snapshot_revision`. При сравнении разных ответов клиент
также сверяет `world_id`, `snapshot.world_epoch` и `snapshot.branch_id`.
Две ветки могут иметь одинаковые тик, ревизию и содержимое. После
`StaleSnapshot` клиент заново получает сведения о мире и повторяет чтение.

## 7. Идентичность событий, доставка и backpressure

Заголовок `SimEventV1`: `event_type:u16`, `event_schema_version:u16=1`
(исключения: `Mutation` `0x2003` кодируется с `event_schema_version=2`,
payload `MutationEventV2`; schema `1` для `Mutation` сохраняет прежний отказ
`UnsupportedMessageType`; VFX-события `0x200C..=0x2012` кодируются с
`event_schema_version=3`, неверная версия для них —
`UnsupportedMessageSchemaVersion`; все остальные события остаются schema `1`
с прежними байтами), `world_id`, `branch_id`, `world_epoch:u64`, `tick:u64`,
`sequence:u64`, payload. Идентичность
события — `(world_epoch, branch_id, tick, sequence)` (`sequence` — `u64`, согласован с
`SchedulerStateV1.next_event_seq` и `JournalRecordV1.sequence`). Пакет `SimEventBatchV1`
отсортирован строго по `(world_id, world_epoch, branch_id, tick, sequence)`.

Хост выбирает только новые записи родословной по номеру события.
Внутри тика сохраняется порядок по глубине, геному и номеру события.
Поле `MutationEventV2.parent_cell_id` заполняется, когда совпадают
номер дочерней клетки, тик рождения и геном в записи деления.
Две клетки с одним геномом могут иметь разных родителей.
Перенос гена существующей клетке не создаёт ей родителя, даже если
в тот же тик родилась другая клетка с тем же геномом.

- Тик симуляции **никогда** не ждёт медленного клиента. Кадры и трасса
  коалесцируются/пропускаются с явными `FrameGap`/`TraceDropped`; следующий Full-кадр
  или `RequestKeyframe` восстанавливает визуальное состояние. При потере событий/связи
  клиент ресинхронизируется через Full-кадр/запросы, а не через остановку мира.
- События — наблюдательный поток сессии (упорядоченный, дедуплицируемый по identity),
  **не** durable-журнал всех действий клеток и не сохраняются в checkpoint.
- Трасса: ring на подписку; при переполнении теряются старейшие записи, растёт
  `dropped_count`, приходит `TraceDropped`; `GetTrace` читает кольцо по страницам.
  Число подписок и суммарный резерв ring-байт ограничены host/session-лимитами
  (`QuotaExceeded` до выделения/вставки подписки).
- Точки останова срабатывают во время исполнения VM, но мир останавливается **только
  на границе завершённого базового тика**; в v1 нет intra-instruction stepping.
- Подписки (frames/trace) и breakpoints — в пределах сессии, не персистентны; при
  `Restore`/`Fork` (смена epoch) они сбрасываются, клиент переподписывается.

## 8. Состояния, команды и семантика

Состояния: `Paused`, `Running`, `Stepping`, `Restoring`, `Error`. Восстановленный или
форкнутый мир стартует в `Paused`. Ошибки конверта/типа — кодек; ошибки выполнения —
`SimErrorV1`.

Прецеденция обработки запроса: (1) кодек/версия/тип; (2) идемпотентность по
`request_id` в сессии: тот же payload → кэшированный ответ, другой payload →
`RequestIdConflict`; (3) привязка `world_id/branch_id/world_epoch` → иначе `StaleEpoch`
(неизвестный мир → `NotFound`); (4) `expected_revision` → `RevisionConflict`,
`expected_tick` → `StaleSnapshot`; (5) валидация payload → `InvalidPayload`;
(6) допустимость в состоянии → `InvalidState`/`Busy`.

- `world_epoch`: начинается с 0 при подключении сессии к миру/ветке и увеличивается на 1
  при успешных `Restore` и `Fork`/смене ветки; старые команды получают `StaleEpoch`.
- `revision`: монотонно растёт в пределах сессии на 1 за каждое закоммиченное изменение
  состояния мира (тик, применение интервенции, активация после `Restore`/`Fork`); не
  сбрасывается при смене epoch и не переносится между сессиями. `expected_revision`
  защищает от гонок; `expected_tick` — от устаревшего окна/снимка.

| Команда | Допустимые состояния | Поведение |
| --- | --- | --- |
| `Play` | `Paused` → `Running` (`Applied`); `Running` → no-op (`Completed`); `Stepping`/`Restoring` → `Busy`; `Error` → `RecoveryRequired` | |
| `Pause` | `Running` → `Paused` на границе тика (`Applied`); `Paused` → no-op (`Completed`); `Stepping`/`Restoring` → `Busy`; `Error` → `InvalidState` | |
| `Step` | только `Paused`; иначе `InvalidState`/`Busy` | исполняет до `count` тиков; `Stepping→Paused`; ответ по завершении: `Completed` (все тики или останов по breakpoint, `StepResult.stop_reason`), `Cancelled` (`CancelStep`), `Failed` (ошибка) |
| `CancelStep` | `Stepping` → `Applied` (`ControlStateV1` `Paused` на безопасной границе); иначе `InvalidState` | отменяет оставшиеся тики шага |
| `SetSpeed` | `Paused`/`Running`/`Stepping` → `Applied`; `Restoring` → `Busy`; `Error` → `InvalidState` | меняет только планирование реального времени, не dt/частоты/порядок/RNG |
| `Save` | `Paused`/`Running`/`Stepping` → `Accepted` с `JobStatusV1` (`Queued`); `Restoring`/`Error` → отказ | захват на границе закоммиченного тика в фоне; очередь 1 активный + 1 ожидающий, коалесцируется только autosave, ручные не теряются; события `CheckpointStarted/Completed/Failed` |
| `Restore` | `Paused`/`Error` (активная ветка); `Running`/`Stepping` → `InvalidState`; `Restoring` → `Busy` | атомарно заменяет мир, `world_epoch += 1`, старт `Paused`; `Completed` с `RestoreResultV1 { checkpoint_id, branch_id, world_epoch, tick, revision }`; при сбое — `Failed`, прежний мир остаётся валидным (или `Error`, если валидного мира нет) |
| `Fork` | `Paused`/`Error`; иначе `InvalidState`/`Busy` | создаёт новую ветку от checkpoint и активирует её, `world_epoch += 1`, старт `Paused`; исходная ветка не меняется; `ForkResultV1 { checkpoint_id, branch_id, world_epoch, tick, revision }` |
| `SubscribeFrames` | `Paused`/`Running`/`Stepping`; `Restoring` → `Busy`; `Error` → `InvalidState` | подписка только на `Full` (`Delta` отклоняется), `max_rate_hz` — верхняя частота коалесценции; `Applied` с `subscription_id` |
| `RequestKeyframe` | при активной подписке | следующий кадр подписки — Full; неизвестная подписка → `NotFound` |
| `SubscribeTrace`/`UnsubscribeTrace` | `Paused`/`Running`/`Stepping`; `Restoring` → `Busy` | `TraceFilterV1` + ring capacity; `UnsubscribeTrace` → `Completed`/`Empty` |
| `SetBreakpoint`/`RemoveBreakpoint` | `Paused`/`Running`/`Stepping`; `Restoring` → `Busy` | breakpoint срабатывает на границе тика; неизвестный ID → `NotFound` |

Запросы читают только закоммиченное состояние; несовпадение `SnapshotRefV1` с
доступным снимком → `StaleSnapshot`, отсутствие сущности → `NotFound`. `GetCapabilities`
не привязан к снимку. `Save`/`GetJob` используют единый `JobStatusV1`
(`Queued`/`Writing`/`Committed`/`Failed`).

Будущие интервенции (`InjectGenome`/`EditEnvironment`/`ReplaceGenome`, зарезервированы
в реестре): применяются на границе тика; в `Paused` валидируются и применяются
немедленно с ростом `revision` (ADR-0008). `intervention_id` для durable-идемпотентности
зарезервирован, но в wire v1 не входит.

## 9. Реализовано в v1 и отложено

**Реализовано:** `SimMessageV1` (Request/Reply/EventBatch/Frame), `SimRequestV1`,
`SimReplyV1` + все результаты/ошибки, 14 команд, 10 запросов, 10 событийных payload-ов
v1 schema `1` (плюс `Mutation` schema `2`/`MutationEventV2`, VIT-29/ADR-0023, и
7 аддитивных VFX payload-ов `0x200C..=0x2012` schema `3`/ADR-0025, VIT-162),
`BreakpointSpecKindV1::MemoryWrite=8` (аддитивный watchpoint),
`SimFrameV1` (Full, с optional field tiles), `SimEventBatchV1`, реестры
ID/статусов/ошибок/состояний, `JobStatusV1`, `CheckpointSummaryV1`,
`CapabilitiesV1`, `TraceEntryV1`/`TracePageV1`, лимиты и
`Encoder/Decoder::write_u128/read_u128`.

**Отложено/зарезервировано:** Delta-кадры; durable-лог событий и `AcknowledgeEvents`;
команды `0x000F..` (`InjectGenome`, `EditEnvironment`, `ReplaceGenome`, `CancelJob`,
`Recover` и др.); запросы `0x100B..` (линии, организмы, статистика, события, diff);
события `0x2013..`; `InProgress`-прогресс; удалённый транспорт/reconnect;
durable `intervention_id`; intra-instruction stepping и произвольные
условные выражения/watchpoints в live wire (отдельный ADR); семантика
`snapshot_token` и курсоров (непрозрачны, определяются шлюзом).

## 10. Golden-фикстуры и тесты

`crates/vitagene-protocol/tests/fixtures/`: `sim_request_step_v1.bin` (112 Б),
`sim_reply_restore_v1.bin` (156 Б), `sim_frame_v1.bin` (256 Б) — канонические
`SimMessageV1`-байты. `tests/sim_protocol.rs` проверяет golden roundtrip, roundtrip
всех реализованных сообщений/вариантов, реестры ID, strict-versioning (неизвестные
тип/kind/версии, trailing bytes), валидацию payload/лимитов, детерминированность
кодирования и proptest-фаззинг декодеров на произвольных байтах (без паник).
Существующие persistence-фикстуры и `ObjectKind 1..=14` не изменены.
Команды проверки: `cargo fmt -p vitagene-protocol`, `cargo test -p vitagene-protocol
-p vitagene-persistence --offline`, `cargo clippy -p vitagene-protocol
-p vitagene-persistence --all-targets --offline -- -D warnings`.

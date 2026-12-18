# ADR-0008: Simulation Gateway и wire-протокол v1

- **Статус:** Accepted
- **Дата:** 2026-12-18
- **Связанные документы:** [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [02-architecture.md](../02-architecture.md),
  [persistence-spec.md](../persistence-spec.md),
  [12-big-research-decisions.md](../12-big-research-decisions.md)

## Контекст

UI/CLI должны управлять headless-симуляцией и наблюдать её, не владея миром и не
блокируя тик. `big_research.md` (раздел 03) предложил формализованный
Simulation Gateway: конверты запросов/ответов, `epoch`/`revision`,
идемпотентность по `request_id`, каталоги команд/запросов/событий, кадры
`SimFrame` (Full/Delta), состояния `Paused/Running/Stepping/Restoring/Error`,
подписки на трассировку и брейкпоинты, строгую версионность.

В репозитории уже есть `vitagene-protocol` (канонический кодек, реестр
`ObjectKind 1..=14`, DTO снапшотов/манифестов, `.vgo/.vgs`) и `vitagene-render`
(`ViewFrame` с камерой/LOD/picking). Нужно встроить шлюз без конфликтов с
персистентностью и рендером.

## Решение

1. **Принять слоистую модель:** UI/CLI → Simulation Gateway (команды, запросы,
   события, кадры) → headless-ядро; владение миром остаётся у sim-потока.
2. **Три разных типа данных, не смешивать:**
   - `WorldSnapshot` — авторитетное состояние для persistence/checkpoint-ов
     (существующие DTO, входит в `state_hash`, хранится в CAS);
   - `SimFrameV1` — производный кадр для наблюдателей (в v1 только Full,
     камеро-независимый, без `selected_entities`/`view_bounds`, не сохраняется
     и не входит в `state_hash`/`ObjectKind`);
   - `ViewFrame` — следующий слой `vitagene-render` (камера, LOD, culling,
     picking), принадлежит UI.
3. **Конверт запроса:** `protocol_major/minor`, `request_id: u128`,
   `session_id: u128`, `world_id`, `branch_id`, `world_epoch`, `revision`,
   `expected_tick`/`expected_revision` (опционально), `message_type: u16`,
   типизированный payload. Ответ содержит `request_id`, `world_epoch`,
   `branch_id`, `revision`, статус (`Accepted/Applied/InProgress/Completed/
   Rejected/Cancelled/Failed`), тики и результат/ошибку.
4. **`epoch` и `revision` — эфемерное состояние gateway/сессии**, не поля
   `SchedulerStateV1`/`ManifestV1` и не часть `state_hash`. `epoch`
   увеличивается при Restore/смене ветки, чтобы устаревшие команды получали
   `StaleEpoch`; `revision` считает закоммиченные изменения состояния в сессии,
   `expected_*` дают оптимистический контроль (`RevisionConflict`/`StaleSnapshot`).
5. **Идентичность событий:** `(world_epoch, branch_id, tick, sequence: u64)`;
   `sequence` — u64, согласован с `JournalRecordV1.sequence` и
   `SchedulerStateV1.next_event_seq`. События — наблюдательный поток с
   gap/resync (Full frame/снапшот), **не** durable-журнал всех действий клеток.
   `JournalSegmentV1` остаётся журналом только внешних недетерминированных
   входов.
6. **Backpressure:** медленный UI никогда не блокирует тик. Кадры и trace
   коалесцируются/пропускаются с явными `FrameGap`/`TraceDropped`; критические
   события доставляются в рамках сессии с dedup по event_id, при потере —
   ресинхронизация, а не остановка мира.
7. **Идемпотентность:** одинаковый `request_id` + payload → кэшированный ответ в
   пределах сессии; другой payload с тем же `request_id` → `RequestIdConflict`.
   Durable ID для интервенций/сценариев резервируются в протоколе, но их
   хранение — вне v1.
8. **Реестры ID** (permanent, не переиспользуются; отдельно от `ObjectKind`
   1..=14): `CommandId`, `QueryId`, `EventType`, `Status`, `SimErrorCode`.
   Ошибки протокола декодирования (`ProtocolError`) отделены от доменных
   ошибок симуляции (`SimErrorCode`).
9. **Строгая версионность v1:** канонический кодек позиционный; неизвестные
   message_type, неподдерживаемая версия, trailing bytes → ошибка
   `UnsupportedVersion`/decode error. Пропуск «неизвестных опциональных полей
   minor» не поддерживается в v1.
10. **Минимальный объём v1 (реализуется в `vitagene-protocol`):**
    - команды: Play, Pause, Step, SetSpeed, CancelStep, Save, Restore, Fork,
      SubscribeFrames, RequestKeyframe, SubscribeTrace, UnsubscribeTrace,
      SetBreakpoint, RemoveBreakpoint;
    - запросы: GetWorldSummary, GetCell, GetCells, GetGenome, DisassembleGenome,
      GetCheckpoints, GetCheckpoint, GetJob, GetCapabilities, GetTrace;
    - события: StateChanged, CellBorn, CellDied, Mutation (резерв), BreakpointHit,
      CheckpointStarted/Completed/Failed, TraceDropped, SimulationError,
      FrameGap;
    - `SimFrameV1` (Full), `JobStatus` (queued/writing/committed/failed),
      пагинация `limit 1..=4096` (default 256) с непрозрачным курсором.
    Остальные команды/события/запросы из `big_research` резервируются в
    реестрах, но не реализуются и не обещаются в v1: Delta-кадры, durable-лог
    событий, `Recover`, `AcknowledgeEvents`, `CancelJob`, intra-instruction
    stepping, удалённый транспорт.
11. **Поведение при паузе:** интервенции, изменяющие состояние (InjectGenome/
    EditEnvironment/ReplaceGenome), применяются на границе тика; в состоянии
    Paused они валидируются и применяются немедленно с ростом `revision`
    (документируется в `sim-protocol-v1.md`). Restore/Fork возвращают
    `branch_id` и новый `epoch`; восстановленный мир стартует на паузе.
12. **Save/Restore/Fork** используют существующие `CheckpointReason`,
    `CheckpointId = Digest`, каталог SQLite (label/pin/tags — метаданные
    каталога, не манифеста); очередь сохранений — 1 активный + 1 ожидающий,
    коалесцируется только autosave, ручные сохранения не теряются.

## Последствия

- В `vitagene-protocol` добавляются модули сообщений/реестров/кадров и
  `Encoder/Decoder` учатся `u128`; существующие DTO и golden-фикстуры
  сохраняются.
- `docs/protocol/sim-protocol-v1.md` фиксирует wire-схемы, таблицы ID, state
  machine и ограничения v1.
- `vitagene-scheduler` реализует gateway-состояние и публикацию `SimFrame` на
  частоте UI (20–30 Гц), не меняя шаг симуляции.
- `apps/desktop` использует `SimBridge` поверх этих DTO после появления
  scheduler-вертикали.

## Рассмотренные альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Считать `SimFrame` разновидностью `WorldSnapshot` | Кадр производный и частотный, его нельзя включать в `state_hash`/CAS; смешение ломает персистентность |
| Оставить выбор/камеру в SimFrame | Противоречит границе «камера/LOD/picking — в UI/`vitagene-render`» |
| Durable-журнал всех событий клеток | Противоречит «не логировать каждое действие клетки» и раздувает хранилище; достаточно snapshot/Full frame + журнал внешних входов |
| Backpressure на тик при медленном клиенте | Медленный UI менял бы моделирование; запрещено инвариантами |
| Мягкое версионирование с пропуском неизвестных полей | Канонический позиционный кодек этого не поддерживает; в v1 строгая проверка |

## Follow-up

- Реализовать модули протокола и golden-тесты (задача «Simulation gateway
  protocol v1»).
- После вертикали scheduler→SimBridge обновить `docs/06-interface-gpui.md`.
- Delta-кадры, `AcknowledgeEvents` и durable-лог событий — только через
  отдельные ADR.

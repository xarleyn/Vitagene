# 13. Контракт Genome Debugger и Genome Lab (v1)

Статус: нормативный UX/данные-контракт этапа 3 и последующих этапов. Wire-схемы
не дублируются: ID, поля DTO, лимиты и статусы — в
[protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md) и
[ADR-0007](adr/0007-isa-v1-kept-and-semantics.md),
[ADR-0008](adr/0008-simulation-gateway-v1.md),
[ADR-0009](adr/0009-economy-v1.md). Общие UX-инварианты, вьюпорт и инспектор —
в [06-interface-gpui.md](06-interface-gpui.md).

## 13.1. Границы и инварианты

- Debugger и Genome Lab читают только DTO `vitagene-protocol` (и `ViewFrame` для
  вьюпорта); прямого доступа к миру, ECS, CAS или SQLite нет.
- Наблюдение (открытие панелей, трасса, точки останова, сравнение) не меняет
  состояние мира, RNG и результат при одинаковом числе завершённых тиков.
- UI не исполняет GeneVM и не пересчитывает биологические/физические величины;
  отсутствующие данные показываются как `Unavailable`, а не как ноль.
- Любой показ данных привязан к `SnapshotRefV1 { world_epoch, branch_id, tick,
  revision }` или к тику/подписке трассы; устаревшие ответы игнорируются.
- Редактирование генома — только черновик; вмешательство в мир — отдельная явная
  команда с подтверждением и журналированием (см. 13.10).
- Отклонены как основа: `regulatory_bias`, 41-инструкционная ISA C1, стабильные
  gene ID и любые «скрытые» исполнения живой клетки по одной инструкции.

## 13.2. Live и Sandbox debugger; единица шага

| Режим | Где исполняется | Что можно в v1 |
| --- | --- | --- |
| Live Debugger | Живой мир / sim worker | Прикрепиться к клетке, подписаться на трассу, ставить точки останова; мир останавливается только на границе завершённого базового тика |
| Sandbox Debugger | Локальный экземпляр GeneVM в редакторе | Сброс, исполнение одной инструкции и запуск с ограниченным бюджетом для текущей ревизии черновика (§13.15) |

- VM-такт атомарен: бюджет 32 инструкции, активные гены выбираются по приоритету
  (при равенстве — по индексу), каждый запуск гена начинается с `IP 0`;
  незавершённые гены между тактами не продолжаются.
- В v1 нет команды «Next VM Cycle» и нет intra-instruction stepping
  (`CapabilitiesV1::supports_intra_instruction_step = false`). `Step` двигает
  мир на базовые тики; `StepStopReasonV1::Breakpoint` сообщает об остановке.
- Live Debugger показывает трассу завершённого тика и позицию совпадения
  breakpoint; «состояние до инструкции» — это курсор трассы, а не мир.
  Авторитетное состояние мира — всегда committed state границы тика.
- Подписки и breakpoints живут в пределах сессии и сбрасываются при `Restore`/
  `Fork` (смена `world_epoch`); клиент переподписывается сам.

## 13.3. Точки останова v1

- Поддерживаемые `BreakpointSpecKindV1` (все cell-scoped, `cell_id` обязателен):
  `GeneEntry`, `Ip`, `Opcode`, `RegisterChange`, `Fault`, `IntentFormed`,
  `DivisionOrDeath`, а также аддитивный `MemoryWrite` (kind `8`, VIT-29/ADR-0023):
  `MemoryWrite { address: u8 }` — memory-watchpoint на запись слова RAM
  `address = 0..=15` (адрес вне диапазона никогда не матчится). Прежние specs
  и их wire-байты не изменены.
- Команды v1: `SetBreakpoint` (0x000D), `RemoveBreakpoint` (0x000E); событие
  `BreakpointHit` (0x2004), payload — `breakpoint_id, cell_id, gene_index, ip,
  hit_tick`.
- Совпадение фиксируется во время VM, но мир ставится на паузу только после
  завершения базового тика. При `Step` останов даёт `stop_reason = Breakpoint`.
- **Условные breakpoints GeneVM (VIT-29):** `BreakCondition` уже содержит
  `RegisterEquals`, `RegisterAtLeast`, `FuelBelow`, `FaultsAtLeast`, `Opcode`;
  добавлены `MemoryEquals { address, value }` и `MemoryAtLeast { address, value }`
  (word `0..=15`, OOB не матчится). Они проверяются перед инструкцией в
  `GeneVm::run_tick`; снятие/возобновление не меняет результат, `step_instruction`
  их игнорирует. Произвольные пользовательские выражения-предикаты в live wire
  v1 по-прежнему отсутствуют — для них нужен отдельный versioned debugger v2.
- В v1 нет genome-scope и точек останова на произвольные фазы: UI не
  показывает такие контролы как доступные.
- Ограничение частоты срабатываний (hit count) в v1 отсутствует; не выводить
  счётчик как факт.

## 13.4. Трассировка v1

- Трасса — наблюдательный кольцевой буфер на подписку (`SubscribeTrace` 0x000B, `UnsubscribeTrace` 0x000C, чтение `GetTrace` 0x100A страницами; default 256, max 4096 записей). По умолчанию трасса выключена; планировщик обязан устанавливать `trace_capacity = 0` для неотслеживаемых клеток.
- Лимиты `TraceFilterV1`: `cell_ids` — до 16 клеток (строго возрастающие, default 16), `gene_ids ≤ 128` (строго возрастающие), `opcode_mask`, `only_faults`, `include_registers`, `include_memory_writes`, `include_intents`. Ёмкость кольца на подписку: default 16 384, max 262 144 записи.
- Переполнение теряет старейшие записи, увеличивает `dropped_count` и присылает `TraceDropped` (0x2008) с `oldest_available_sequence`; пропуск отмечается явно, без «склейки» как непрерывной истории.

| Режим UI | Настройки `TraceFilterV1` |
| --- | --- |
| Off | Нет подписки; `trace_capacity = 0` |
| Summary | Выбранные клетки, без register/memory/intent деталей (сводка по записям) |
| Instructions | `include_registers = false`, `include_memory_writes = false`, `include_intents = false` |
| State Changes | `include_registers = true`, `include_memory_writes = true` |
| Full | Все `include_* = true`, допустим `only_faults` |

- Доступные поля `TraceEntryV1`: `sequence`, `tick`, `cell_id`, `genome` (`GenomeRefV1`), `gene_index`, `ip_before`, `instruction_word`, `flags_before/after`, `fuel_before/after`, `energy_before/after_q16_16`, `register_deltas` (≤32), `memory_deltas` (≤64), `intent: Option<u16>`, `fault: Option<u16>`.
- Чего в v1 нет и что нельзя дорисовывать: `ip_after`, `budget_before/after`, полный payload `ActionIntent`, причина отказа промотора, hit count. Либо добавить поле в будущую версию DTO, либо показывать `Unavailable`.
- Трасса не заменяет replay: `JournalSegmentV1` хранит только внешние недетерминированные входы, события — наблюдательный поток сессии с gap/resync.

## 13.5. Представление GeneVM

- Регистры: `R0..R15`, 16 × Q16.16 (`i32` raw). Отображение — decimal/raw/hex по выбору; копирование raw не идёт через округлённую строку.
- Память: 64 байта = 16 little-endian 32-битных слов; адресация VM — слова `base_reg + imm14` (0..15). Запись в word 15 корректна; выход за границу — fault `InvalidAddress`, при этом **ни регистр, ни память не меняются**.
- Флаги `CMP`: `eq`, `lt`, `gt` (изначально `false`). IP относителен текущему гену (0 при простое).
- Faults: счётчик `faults` и типизированный `last_fault: Option<FaultKind>` (`DivisionByZero`, `UnknownOpcode`, `InvalidAddress`, `InvalidJump`, `InvalidOperand`). Faults не фатальны для клетки, но видны в observability.
- Топливо: `fuel` — Q16.16 raw. Единицы: `1u = 256 raw`, `1E = 65536 raw`. Стоимости инструкций и активации в `VmConfig` заданы в `u` (активация — `1u` + `expression_cost` гена; неизвестный/fault-опкод — `1u`); физические действия оплачиваются отдельно метаболизмом/планировщиком.
- Различать `tick` симуляции (базовый) и `VmState::tick` (номер VM-такта, начинается с 0 и растёт на каждом VM-такте); в UI подписи «Sim tick» и «VM tick» раздельны. `VmState` в v1 не входит в `CellDetailsV1`: до появления запроса/трассы показывать `Unavailable`, не реконструировать.

## 13.6. Regulation Inspector

- Реальные поля VGEN v1: промотор — `logic` (`All`/`Any`), `conditions` (≤4; `Channel`/`GeneActive`, `compare_op` `Lt/Le/Gt/Ge/Eq/Ne`, порог Q16.16); гена — `priority`, `expression_cost` (Q16.16, ≥0); эпигеном — биты active/silenced маски.
- Состояния гена в такте: `Silenced`, `PromoterFalse`, `NotReached`, `Executing`, `Halted`, `CutOff` (обрыв по бюджету/топливу; на следующем такте ген снова стартует с `IP 0`). Состояния «paused» нет. Если ядро не отдало состояние/причину через DTO или трассу, UI показывает `Unavailable`.
- `EXPRESS`/`SILENCE` немедленно меняют маску эпигенома; порядок генов на такт зафиксирован в его начале, поэтому изменение влияет только на ещё не стартовавшие гены. Повторная операция идемпотентна (`EXPRESS` для уже активного гена, `SILENCE` для уже silenced — no-op без fault, intent формируется); fault `InvalidOperand` возникает только при индексе гена вне диапазона.

## 13.7. Sensors и перспективы

- Реальные каналы `Channel::ALL` (0..15): `Nutrients`, `Energy`, `Light`,
  `Temperature`, `Oxygen`, `Toxins`, `Biomass`, `Water`, `Integrity`, `Age`,
  `Neighbors`, `Signal`, `Pheromone`, `Damage`, `Waste`, `Kin`.
- `ScanChannel::ALL` (0..7): `Neighbors`, `Kin`, `NearestDist`, `NearestDir`,
  `Signal`, `Danger`, `Food`, `Empty`; индексы 8..15 зарезервированы.
  `SenseInputs` содержит `channels[16]`, `gradients[16]`, `scan[16]`,
  `received_signals[16]`; слот `RECEIVE` — 0..15.
- **Observer Perspective** показывает наблюдателю все доступные значения;
  **Cell Perspective** — только то, что реально получил VM (`SenseInputs`, локальное
  знание клетки). UI не пересчитывает сенсоры сам: значения берутся из ядра.
- В v1 нет запроса сенсоров и VM-состояния клетки (`GetCellVm`/`Sensors`
  отсутствуют); в Live Debugger эти панели честно показывают `Unavailable`
  до будущего DTO.

## 13.8. Action Inspector

- VM пишет намерения в `CellActions` (лимит по умолчанию 64 на тик;
  `ActionIntent` — 21 вариант): `Move`, `Rotate`, `Thrust`, `Absorb`,
  `Synthesize`, `Convert`, `Emit`, `Receive`, `Attach`, `Detach`, `Transfer`,
  `Replicate`, `Divide`, `Express`, `Silence`, `Repair`, `Reinforce`, `Digest`,
  `Puncture`, `Exchange`, `Integrate`.
- Намерение ≠ результат: успех/отказ, причина отказа и резервы появляются
  только после реализации планировщика и соответствующего query/события; до
  этого UI не изобретает «resolved» и не показывает выдуманные причины.
- `TraceEntryV1.intent` — только `u16` id, без payload; полный payload
  намерения в v1 не передаётся (см. 13.4).

## 13.9. Energy Debugger

- Топливо VM (`fuel`) доступно из трассы/`GetCellVm`; с VIT-29/ADR-0023
  read-only запрос v2.3 `GetEnergyLedger` (`0x400E`) → `EnergyLedgerViewV1`
  (`0x500E`, protocol minor `3`) отдаёт авторитетный `BalanceAudit` committed-тика:
  `matter_by_resource` (6 ресурсов N/F/B/M/D/X), matter-агрегаты/остаток,
  `cell_free_energy_raw`, `potential_raw`, `energy_pool_raw`, initial/external/
  heat, `energy_residual_raw`, `balanced` и ненулевые категории
  `spend_by_category` (`SimV2EnergyCostCategory`, 28 стабильных ID, включая
  `VmFuel`/`Replication`/`Division`/`Maintenance`/движение/связи/трансмиссию/
  защиту/точность/эпигеном/конверт/пигменты; `PhysicsHeat` — диагностический).
  Запрос не меняет мир/RNG/`revision`/`state_hash`, stale snapshot → ошибка
  `StaleSnapshot`/`StaleEpoch`. UI-панель на этом DTO — следующий шаг.
- Ledger-формула и единицы (ADR-0009): `U = E_free + P_matter + E_transport + E_reserved + H`;
  для закрытого мира при выключенных внешних источниках `U` не возрастает.
  Единицы: `1E = 65536 raw`, `1u = 256 raw`, материя `1q = 65536 raw`.
  Для полей, которых нет в `EnergyLedgerViewV1` (например, раздельные
  `E_transport`/`E_reserved` сверх агрегатов аудита), UI показывает
  `Unavailable`, а не выдуманный ноль.
- Аудит массы: `M_world = M_fields + M_cells + M_detritus + M_transport + M_pending`; `Light`, `Temperature`, `Oxygen`, `CarbonDioxide`, `Signal` не входят в материальный аудит (ADR-0009 с поправкой VIT-113).
- Повреждения (`damage`) — не мутации: показывать отдельно, не наследовать и не смешивать с изменениями генома. Без данных ledger — `Unavailable`.

## 13.10. Genome Explorer и Editor

- Формат — VGEN v1 (`magic "VGEN"`, `format_version = 1`, `isa_version = 1`; до 256 генов, 4096 инструкций, 1024 константы; имя гена 1..32 ASCII; ≤4 условий промотора; `expression_cost ≥ 0`). Ссылка — `GenomeRefV1 { isa_version, digest }`, где `digest = BLAKE3("VGEG1" || isa_version || bytes)`; `GenomeId` — handle интернированного хранилища и **не** равен hash.
- Имена генов в VGEN v1 не уникальны, стабильных gene ID нет. Сопоставление генов при сравнении/редактировании — предполагаемое (по позиции/содержимому), если нет записи мутации; UI не выдаёт предположение за доказанное.
- Представления: Assembly (синтаксис ассемблера `vitagene-genome`), Raw words (32-битные слова), Bit view (поля `opcode/rd/ra/rb/imm14`). Неизвестный opcode показывается как raw-слово с предупреждением, не подменяется.
- Источник истины ISA — `crates/vitagene-genome/src/isa.rs`; UI использует общий `InstructionDescriptor` из ядра (будущий API), а не собственную таблицу.
- Черновик: FSM с `draft_id` и монотонным `revision`; правки создают новый черновик, исходный геном неизменяем. Ответ валидации для старого `revision` отклоняется; `Apply` недоступен, пока текущий `revision` не валиден.
- Различать структурные ошибки/предупреждения (формат, лимиты, декодирование, операнды, переходы, промотор) и runtime-fault (`FaultKind`). Невалидный черновик не отправляется в мир.
- Apply — неизменяемый workflow: черновик ≠ интервенция; по умолчанию checkpoint + новая ветка до применения и checkpoint `UserIntervention` после; проверяются предусловия (актуальность `revision`, состояние мира). Ошибка оставляет ветку неизменной. `SelectionOrigin` (`Evolved`, `UserDirected`, `ScenarioDirected`, `Mixed`, `Unassessed`) — черновик перечня, в wire v1 ещё не входит. Команды `InjectGenome`/`EditGenome`/`EditEnvironment`/`ReplaceGenome` в v1 только зарезервированы (бэклог).

## 13.11. Genome Compare

- Уровни: геном → ген → инструкция/слово → промотор и стоимость → записи
  мутаций/происхождения. Diff — UI-only представление, не влияющий на движок.
- Выравнивание по умолчанию предполагаемое; если есть запись мутации/происхождения
  — показывать её как подтверждённый источник. Не заявлять приспособленность
  или «лучше/хуже» без измерений и `SelectionOrigin`.

## 13.12. Sandbox-режимы и формулировки

- Песочница — изолированный экземпляр движка; изменения черновика/мутаций в ней
  не затрагивают живой мир (его `state_hash`, RNG, очереди) и не являются
  интервенцией.
- Редактор поддерживает локальную песочницу `VM-only`. Наборы показаний
  сенсоров задают входы GeneVM. Режимы `Recorded`, `Isolated Cell`,
  `Snapshot` и `Paired` остаются предложениями. В протоколе v1 команд
  песочницы нет.
- Формулировки: «песочница», «не влияет на основной мир», «без утверждений о
  приспособленности»; учебная демонстрация мутаций явно помечена как демо.
- В песочнице «Один шаг» выполняет до одной инструкции. При нехватке
  топлива шаг может завершиться до её исполнения. В живом мире команда
  шага останавливает симуляцию только на границе базового тика.

## 13.13. Честные пробелы v1 и будущие DTO

- В v1 отсутствуют запросы/поля: `GetCellVm` (регистры, память, флаги, IP,
  активный ген, `fuel`, faults, состояния генов), `Sensors` (входы VM — Observer
  и Cell Perspective), `GetOrganism`, `GetLineage`, `GetAnalytics`,
  `GetMilestones`, `GetField`, `ActionResolution` (результаты/причины/резервы
  намерений). Эти запросы определены и исполняются хостом в v2.1 (VIT-81),
  энергетический ledger — в v2.3 (VIT-29, `GetEnergyLedger`); для `Sensors` и
  `ActionResolution` панели по-прежнему показывают `Unavailable` или скрыты, а
  не заполняются догадками.
- В `TraceEntryV1` не хватает `ip_after`, `budget_before/after`, полного
  `ActionIntent`, причины промотора и hit count; `intent`/`fault` — только id.
  Эти поля добавлены в версионируемые `TraceEntryV2`/`GetTraceV2`
  ([sim-protocol-v2-queries.md](protocol/sim-protocol-v2-queries.md), VIT-54/81);
  v1 остаётся без изменений и показывает `Unavailable` для пробелов.
- Версионируемые query/DTO v2 (`GetCellVm`, `GetField`, `GetOrganism`,
  `GetLineage`, `GetAnalytics`, `GetMilestones`+`DetectorState`, `GetBranches`)
  определены (VIT-54) и исполняются `SimHost` (VIT-81); `GetEnergyLedger`
  (v2.3, VIT-29) отдаёт энергетический ledger и разбивку расходов; Mutation
  event (`0x2003`, event schema v2: kind/genome/parent info) эмитится хостом
  на границе завершённого тика (VIT-29/ADR-0023). `Sensors`
  (Observer/Cell Perspective) и `ActionResolution` по-прежнему не определены —
  панели показывают `Unavailable`, а не догадки.
- `SelectionOrigin`, durable `intervention_id`, песочница, редактор с apply,
  Compare и trusted-local-UI approval/execute реализованы в v2 domain/desktop
  (VIT-65/70) на базе `sim_v2`/sidecar; live VM register edits запрещены,
  apply идёт только через protocol-команды с checkpoint-before/after.
  Durable-история Division/Death событий и pre-host lineage остаётся
  session-scoped/неполной и показывается честно.

## 13.14. Editor core и крейты редактора (VIT-123, ADR-0015)

- Логика редактора генома разделена на headless-ядро
  `vitagene-genome-editor` (`crates/vitagene-genome-editor`) и GPUI-слой
  представления `vitagene-ui-editor` (`crates/vitagene-ui-editor`). Решение,
  границы и план миграции — в
  [ADR-0015](adr/0015-genome-editor-core-crates.md).
- `vitagene-genome-editor` — единственный источник истины для синтаксиса/CST
  ассемблера, текстового буфера/выделения/истории, language service
  (completion/hover/diagnostics/formatter), document/edit API и будущего
  отображения строка↔инструкция. Крейт headless: зависит только от публичных
  API `vitagene-genome` и `vitagene-genome-lab`; без `gpui`/UI/GPU, файловой
  системы и сети, `unsafe`, `f32`/`f64`; не читает и не мутирует мир, RNG и
  `state_hash`.
- `vitagene-ui-editor` (префикс `vitagene-ui-*` по `AGENTS.md`) — единственный
  библиотечный крейт с `gpui`/`gpui_platform` помимо `apps/desktop`: вьюпорт,
  раскладка, попапы, фокус и ввод; семантическое состояние берёт из editor
  core и не знает о мире, `SimBridge`, протоколе, apply и sandbox.
- `apps/desktop` остаётся владельцем мира, `SimBridge`, apply/compare/sandbox
  UI и `GenomeLabState`; он потребляет editor core. Существующий
  `vitagene-genome-lab` сохраняет авторитетность `GenomeLab`/draft FSM,
  валидации, сравнения и песочницы; ISA v1/ассемблер/`InstructionDescriptor`
  остаются в `vitagene-genome`.
- На VIT-123 созданы только каркасы крейтов и контракт границ: поведение
  desktop, ISA/VGEN, `state_hash`, RNG и apply не меняются. Наполнение
  (VIT-124 language service, VIT-125 editing core, VIT-126+ UI/IntelliSense)
  и миграция `GenomeLabState`/`genome_lab_ui/editor.rs` — отдельные карточки.

### 13.14.1. Отдельное окно редактора генома (VIT-133)

Нормативное решение по окнам/владению — [ADR-0016](adr/0016-detachable-genome-editor-window.md),
UI-архитектура — [06-interface-gpui.md](06-interface-gpui.md) §6.10. Раздел
аддитивен и не меняет контракт editor core/ISA/протоколов.

- **Единый источник состояния.** Genome Lab (draft FSM с `draft_id` и
  монотонным `revision`, committed source, edit buffer, validation, compare,
  VM-only sandbox, apply state machine, `ReferenceLibrary`) живёт в одном
  `DesktopRuntime`-entity, общем для главного окна и отсоединённого
  `GenomeEditorWindow`. Окна не хранят копий draft/apply; per-window только
  view-state (активная вкладка с сохранением в `UiSession`, курсор/выделение,
  scroll, focus). Открытие/закрытие/reattach окна — наблюдение: не меняет
  мир, RNG, `state_hash` и не является интервенцией.
- **Ревизии и синхронизация.** Любой commit/patch проверяет
  `expected_revision`; успешный commit создаёт новую ревизию, видимую обоим
  окнам, и инвалидирует validation/compare/sandbox/apply preview.
  Результат validation/compare/sandbox для старой ревизии отклоняется
  (stale), а не применяется к новой. `Apply` недоступен, пока текущая
  ревизия не валидна; stale-контекст мира (`world_epoch/branch_id/tick/
  revision`) отклоняется хостом/UI, ошибка не меняет ветку.
- **Apply из любого окна.** Двухфазный flow `Propose` → trusted local UI
  approval → `Execute` (ADR-0012) использует один общий `ApplyState` и не
  более одного in-flight `PendingLabApply` на сессию; повторный клик в
  другом окне блокируется, ответ хоста обрабатывается runtime pump ровно
  один раз и отражается во всех окнах. Trust boundary не меняется:
  редактор не получает прямого доступа к миру/ECS/CAS/SQLite, approval
  остаётся доверенным локальным UI, host обеспечивает
  policy/approval/single-use/expiry/idempotency/checkpoint-before-after/
  provenance. `ApplyWorldContext` строится из последнего committed
  `SnapshotRef` и выбранной клетки в runtime; смена selection/epoch/branch
  сбрасывает apply-прогресс во всех окнах. При недоступном/остановленном
  мосте apply показывает честный `Unavailable`/ошибку, локальные
  validate/compare/sandbox остаются доступны; второй `SimBridge`/`SimHost`
  не создаётся.
- **Жизненный цикл.** Pop-out скрывает overlay и открывает одно
  `GenomeEditorWindow` (повторная команда фокусирует существующее);
  reattach закрывает его и возвращает overlay, сохраняя draft/revision/tab;
  закрытие главного окна при открытом редакторе сохраняет `DesktopRuntime`,
  `SimBridge`, мир и draft, а редактор предлагает reopen main. Закрытие
  последнего окна следует `QuitMode::LastWindowClosed`; при несохранённом
  черновике (draft не персистится в `UiSession`) или in-flight apply
  используется in-window prompt/блокировка через
  `Window::on_window_should_close`; принудительный `App::quit()` не
  отменяется GPUI (честное ограничение). Bounds/detached/tab хранятся
  аддитивными ключами `UiSession` (`version=1`) и восстанавливаются с
  зажимом в видимый дисплей.

## 13.15. Отладчик песочницы в редакторе генома (VIT-179)

Вкладка «Песочница» запускает сохранённую ревизию черновика в изолированной
GeneVM. Если в редакторе есть правки, пользователь сначала сохраняет их в
черновик. При смене набора показаний сенсоров выполнение начинается заново.
Сброс, шаг и запуск не отправляют команд в симуляцию и не меняют
`state_hash` мира.

- **Код и гены.** Стрелка в списке генов и выделение в коде показывают
  последнюю выполненную команду. Для этого требуются актуальная ревизия и
  совпадение дайджеста снимка с дайджестом сборки. Смещение в тексте
  определяется по паре `(gene, ip)` через проверенную карту исходного кода.
  Несколько слов одной псевдоинструкции выделяют одну строку. Если текст,
  машинное слово или карта не совпадают, номер строки недоступен. Проекция
  только для чтения использует отдельный документ, сохраняет выделение и
  историю рабочего редактора. Стрелки, Page Up, Page Down, Home и End
  прокручивают код.
- **Шаг.** Источник данных — `last_step`, при его отсутствии доступна
  последняя запись трассы. Шаг без исполнения (например, нехватка топлива)
  снимает выделение даже при наличии предыдущих записей. Счётчик учитывает
  все вызовы шага. Изменение запаса топлива за шаг включает стоимость
  активации гена, а в трассе учитывается только стоимость команды.
  Указаны точные целые значения Q16.16. Сбой относится только к тому шагу,
  на котором он произошёл.
- **Инспектор.** Показывает причину остановки, остаток топлива, флаги,
  все регистры снимка и метку записи текущей команды. В GeneVM v1
  16 регистров и 64 байта памяти. Память разбита на четырёхбайтовые
  слова от младшего байта к старшему. Стек в GeneVM
  отсутствует. Новейшие записи трассы показаны первыми. Указаны объём
  кольца, число отброшенных записей и размер видимой части. Намерения
  действий не исполняются в мире. На узком экране данные доступны через
  кнопку «Инспектор», управление и текущая команда остаются над кодом.

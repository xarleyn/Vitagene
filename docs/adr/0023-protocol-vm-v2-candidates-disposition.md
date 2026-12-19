# ADR-0023. Protocol/VM v2 candidates disposition (диспозиция кандидатов)

Статус Accepted

Дата 2026-12-19

Связанные документы: [ADR-0007](0007-isa-v1-kept-and-semantics.md),
[ADR-0008](0008-simulation-gateway-v1.md),
[ADR-0018](0018-vgen-v2-mutator-locus.md),
[ADR-0020](0020-100k-viewport-capture-and-gpu-field-compute.md),
[ADR-0022](0022-state-root-hash-v2-and-authoritative-schema.md),
[isa-v1.md](../isa-v1.md), [isa-v2.md](../isa-v2.md) (проект),
[04-cell-and-genevm.md](../04-cell-and-genevm.md),
[13-debugger-contract.md](../13-debugger-contract.md),
[sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
[sim-protocol-v2-queries.md](../protocol/sim-protocol-v2-queries.md),
[sim-protocol-v2-viewport.md](../protocol/sim-protocol-v2-viewport.md).

## Задача

Карточка VIT-29 собрала кандидаты «Protocol/VM v2», каждый из которых требует
отдельного явного решения и версии: Delta-кадры/`base_frame_id`, payload
события `Mutation`, дополнительные read-only запросы (Lineage/Organism/Analytics/
Milestones/CellVm/Fields/Energy ledger), ISA v2 opcode 45+ (`NOP/MOV/XOR/SHIFT/
RAND`) и VGEN v2 (mutator locus, gene provenance, names), regulatory bias/
отложенная регуляция, sticky overflow faults, продолжение гена между VM-тактами,
memory watchpoints/conditional breakpoints.

Нужно честно зафиксировать, что уже реализовано, что реализуется в этой задаче
аддитивно/версионированно, а что осознанно откладывается с конкретным планом.
Нельзя менять на месте ISA v1/VGEN v1/v2/wire v1, существующие opcode/ID-номера,
golden-фикстуры, `state_hash`/`StateRootHash` и поведение legacy-миров.

## Решение

### 1. Диспозиция кандидатов

| Кандидат | Статус VIT-29 | Где зафиксировано / что сделано | Follow-up |
| --- | --- | --- | --- |
| Delta frames / `base_frame_id` | **Отложено (спецификация принята)** | ADR-0020 и [sim-protocol-v2-viewport.md](../protocol/sim-protocol-v2-viewport.md) уже описывают `ViewportFrameV2` Keyframe/Delta/Page/Chunk/Sample/`FrameGapV2`; в коде v1 `FrameKindV1::Delta` по-прежнему зарезервирован и отклоняется, `CapabilitiesV1::supports_delta_frames = false`; прототип VIT-101 даёт bounded capture/`FrameGapEventV1`, но wire-кодек v2 не реализован | Карточка «ViewportFrameV2 wire codec + goldens/fuzz» по принятой спецификации (envelope, capabilities, subscribe, keyframe/delta/page/chunk/sample, FrameGapV2, ack), без изменения v1 и `state_hash` |
| Mutation event payload (`0x2003`) | **Реализовано (versioned, schema v2)** | В `vitagene_protocol::sim::event` добавлен `MutationEventV2` (+ `MutationKindV2`, 15 стабильных тегов в порядке `vitagene_lineage::MutationKind::ALL`): `lineage_event_id`, `mutation_kind`, `cell_id`, `parent_cell_id?`, `genome` (`GenomeRefV1`), `parent_genomes` (канонически отсортированы, ≤4), `lineage_id`, `birth_depth`. `EventType::Mutation` (`0x2003`) кодируется только с `event_schema_version = 2`; schema 1 для `Mutation` по-прежнему даёт `UnsupportedMessageType(0x2003)`, все остальные события остаются schema 1 с прежними байтами. `SimHost` на границе завершённого тика эмитит событие по новым committed-записям `LineageGraph`; `parent_cell_id` заполняется из captured division, если дочерний геном/клетка совпадает, иначе `None` | UI/Event Log отображение mutation-событий и подписка на них — отдельная UI-задача; durable-журнал событий по-прежнему не вводится |
| Запросы `GetLineage`, `GetOrganism`, `GetAnalytics`, `GetMilestones`, `GetCellVm`, `Fields` (`GetField`) | **Уже реализовано (VIT-81), проверено** | Все шесть запросов и `GetBranches`/`GetTraceV2`/`GetPhenotype*` присутствуют в v2.1 (`0x4001..=0x400A`), DTO/кодек — `vitagene-protocol::sim_v2_queries`, исполнение — `SimHost::request_v2_query*`; bytes/golden v2.1 не изменены | Закрытие UI-панелей на эти DTO — вне протокола (уже частично VIT-69/71 и далее) |
| Energy ledger query | **Реализовано (additive, protocol minor 3)** | Отдельный запрос `GetEnergyLedger = 0x400E` → результат `EnergyLedger = 0x500E` в `sim_v2_queries` (protocol minor `3`, `ENERGY_LEDGER_MINOR`). DTO `EnergyLedgerViewV1` отдаёт авторитетный `BalanceAudit` (`matter_by_resource` для 6 ресурсов N/F/B/M/D/X, matter-поля/остаток, `cell_free_energy_raw`, `potential_raw`, `energy_pool_raw`, `initial_*`, `external_*`, `heat_raw`, `energy_residual_raw`, `balanced`) и ненулевые категории `spend_by_category` (`SimV2EnergyCostCategory`, 28 стабильных ID из `SimCounters`); хост-исполнение read-only из committed `Simulation::audit()`/`Simulation::counters()`, без изменения мира/RNG/`revision`/`state_hash`, с `query_work_budget` и проверкой stale snapshot | UI Energy Debugger/панель на v2.3 DTO — отдельная UI-задача; расширение категорий — только новым minor/ADDITIVE ID |
| ISA v2 opcode 45+ (`NOP/MOV/XOR/SHIFT/RAND`) | **Отложено (проект спецификации + план)** | В v1 opcode `0..=44` неизменны, `45..=63` в v1-геномах остаются `UnknownOpcode` faulting NOP; `ISA_VERSION = 1`, `OPCODE_COUNT = 45`. В [isa-v2.md](../isa-v2.md) зафиксирован **не-нормативный проект**: зарезервированные номера 45 `NOP`, 46 `MOV`, 47 `XOR`, 48 `SHIFT`, 49 `RAND`, предлагаемые кодирование/стоимость/семантика и обязательный `isa_version = 2` в геноме/GeneVM/мире. Код ISA v2 не вводился, чтобы не менять decode/семантику v1 и не делать половину версии | Карточка «ISA v2: explicit isa_version + opcodes 45..49 + VGEN/matcher/asm/conformance/goldens/fuzz»; `RAND` требует отдельного решения по VM-owned детерминированному PRNG/состоянию и `state_hash`/snapshot extension |
| VGEN v2: mutator locus | **Уже реализовано (ADR-0018/VIT-111)** | VGEN `format_version = 2` с блоком `MUT1` (fidelity/weights/crossover) реализован и сохранён без изменений; v1-байты/хеши не меняются | — |
| VGEN v2: gene provenance, names | **Отложено** | Имена генов уже есть (1..32 ASCII), но не уникальны/не стабильные ID; provenance живёт в `LineageGraph`/`MutationRecord`, не в VGEN. Раскладка VGEN v2 заморожена ADR-0018, поэтому новые поля — только `format_version = 3`/новый блок с явной миграцией, не правка v2 | Карточка «VGEN v3 gene provenance/stable gene names» (ADR + формат v3 + миграция/roundtrip/golden, v1/v2 без изменений) |
| Regulatory bias / deferred regulation | **Отложено / отклонено как основа v1** | `docs/13` уже фиксирует отказ от `regulatory_bias` как основы; в ISA v1 нет отложенной регуляции, порядок генов и эпигеном не менялись. Для ISA v2 нужен отдельный ADR с точной семантикой (когда и как bias/deferred-регуляция влияет на промоторы/эпигеном), стоимостью, детерминизмом и миграцией | Карточка «Regulatory bias/deferred regulation: ADR + ISA v2 semantics + tests» (после решения по ISA v2) |
| Sticky overflow faults | **Отложено (ISA v2)** | В v1 `ADD/SUB/INC/DEC/MUL/DIV` насыщают `i32` без fault (нормативно `docs/isa-v1.md` §4); введение fault изменило бы поведение/`state_hash`/golden v1. План: ISA v2 явный `FaultKind::Overflow`, стоимость, расширение `SimV2VmFault` новым стабильным тегом `6` (аддитивно), conformance/golden | Входит в карточку «ISA v2: sticky overflow + faults/protocol enum extension» или в общую ISA v2 карточку |
| Continuation между VM-тактами | **Отложено (ISA v2)** | v1-такт атомарен: `begin_context` начинает ген с `IP 0`, `finish_tick` сбрасывает `active_gene=NO_GENE`/`ip=0`; resumable `RunContext` существует только для паузы на breakpoint внутри того же такта (`run_tick`/`step_instruction`). Междутактовое продолжение меняет checkpoint-состояние (mid-gene IP/context), `state_hash`/`StateRootHash`, конформанс и миграцию, поэтому не вводится частично | Карточка «VM tick continuation: ISA v2 semantics + snapshot/state_root extension + replay» |
| Memory watchpoints / conditional breakpoints | **Частично реализовано (additive)** | В GeneVM уже были conditional breakpoints `BreakCondition::{RegisterEquals, RegisterAtLeast, FuelBelow, FaultsAtLeast, Opcode}`; добавлены `MemoryEquals { address, value }` и `MemoryAtLeast { address, value }` (word 0..15, OOB никогда не матчится; пауза перед следующей инструкцией, resume сохраняет результат). В host debugger добавлен аддитивный `BreakpointSpecKindV1::MemoryWrite = 8` (`BreakpointSpecV1::MemoryWrite { cell_id, address }`) — watchpoint срабатывает на границе завершённого тика по captured memory deltas; существующие v1 specs/bytes не изменены. Общие пользовательские выражения/предикаты в live wire, genome-scope, hit count и точки на произвольные фазы остаются отложенными | Карточка «Host debugger v2: conditional predicate wire, genome scope, hit count, watchpoint expressions» (отдельный versioned debugger wire/DTO; v1 не расширять произвольными выражениями) |

### 2. Инварианты и совместимость

- ISA v1 (`ISA_VERSION = 1`, `OPCODE_COUNT = 45`), VGEN v1/v2, v1 wire
  (`SimMessageV1`, `CommandId`/`QueryId`/`EventType`, golden-байты), v2.0
  interventions, v2.1/v2.2 query bytes/golden, `WorldSnapshot` v1/v2,
  `ManifestV1`, `Simulation::state_hash`/`StateRootHash v2` не изменяются.
- Новые сетевые сущности строго версионированы и additive:
  - Energy ledger — новый minor `3` (`SIM_V2_QUERY_PROTOCOL_MAJOR = 2`);
    запросы v2.1 требуют minor `1`, рейтинги v2.2 — minor `2`, `GetEnergyLedger`
    — minor `3`; неизвестный/чужой minor отклоняется.
  - Mutation event использует `event_schema_version = 2` **только** для
    `EventType::Mutation` (`0x2003`); schema 1 semantics/bytes сохранены,
    `Mutation` schema 1 по-прежнему `UnsupportedMessageType`.
  - `BreakpointSpecKindV1::MemoryWrite = 8` — новое постоянное значение в
    зарезервированном пространстве `BreakpointSpecKindV1`; байты всех прежних
    specs не меняются.
- Все новые DTO/события — производные наблюдательные данные: не входят в
  `ManifestV1`, `WorldSnapshot`, `ObjectKind`, `state_hash`, replay-журнал,
  checkpoint/`.vgo`/`.vgs`, не потребляют RNG и не мутируют мир.
- Ни одна существующая golden-фикстура не перегенерирована; `RAND` в ISA v2
  обязан быть VM-local и не использовать глобальный RNG планировщика
  (Local Knowledge/Determinism).

### 3. План ISA v2 (отложенная реализация)

Проект нормативных решений — в [isa-v2.md](../isa-v2.md). Минимальный
безопасный порядок внедрения:

1. **Явная версия ISA в геноме/мире.** `Genome` получает `isa_version` (или
   типизированный enum), VGEN header `isa_version` принимает `1` и `2`;
   `isa_version = 1` кодирует байт-в-байт прежние VGEN v1/v2; `isa_version = 2`
   требует отдельной явной версии контейнера/правил и не переиспользует v1
   байты. `WorldConfig`/`ManifestV1`/`GenomeRefV1` уже несут `isa_version` —
   миры ISA v2 создаются/мигрируются явно, смешение ISA в одном мире
   запрещено (HGT/crossover между версиями отклоняется).
2. **Version-aware decode/descriptors/VM.** `Instruction::opcode`/descriptor
   должны принимать ISA-версию (или отдельный v2 decoder), чтобы слово с
   opcode `45..49` в v1-геноме осталось `UnknownOpcode`, а в v2-геноме
   исполнилось как новый opcode. `GeneVm` проверяет `genome.isa_version` и
   использует соответствующую таблицу стоимости/fault-семантики.
3. **Opcode 45..49.** `NOP` (45), `MOV` (46), `XOR` (47), `SHIFT` (48),
   `RAND` (49); номера `50..63` остаются зарезервированными/неизвестными.
   Стоимости: простые `NOP/MOV/XOR/SHIFT` — `1u`, `RAND` — `2u` (проект).
   `RAND` требует явного VM-owned состояния/детерминированной функции; выбор
   (`rng_state: u64` в `VmState` + SplitMix64 или stateless-хеш от
   архитектурного состояния) фиксируется отдельным ADR до реализации, так как
   меняет `VmSnapshot`/`state_hash`.
4. **Ассемблер/дизассемблер/мутатор.** Мнемоники и roundtrip только для
   `isa_version = 2`; мутации обязаны сохранять валидность ISA-версии;
   v1-геномы и их digest не меняются.
5. **Conformance/golden/fuzz.** Добавить v2-векторы (включая v1-геном со
   словом opcode 45 → `UnknownOpcode`, v2-геном с теми же байтами → `NOP`),
   property/fuzz на version-aware decode, golden VGEN v2-ISA и отчёт
   `docs/isa-v2.md`; существующие v1 golden/фикстуры не трогать.

### 4. Follow-up карточки (предложения для доски)

1. **ViewportFrameV2 wire codec + goldens/fuzz** — реализовать кодек
   `ViewportCapabilitiesV2`/`ViewportFrameV2` (Keyframe/Delta/Page/Chunk/
   Sample)/`FrameGapV2`/`ViewportAckV2` по ADR-0020 и
   `sim-protocol-v2-viewport.md`; тесты лимитов/сортировки/дублей, отсутствие
   влияния на `state_hash`; v1 без изменений.
2. **ISA v2: explicit isa_version + opcodes 45..49 + conformance** — шаги 1–5
   выше; отдельный ADR (например, ADR-0024) до кода; решить `RAND` semantics
   (VM-local state extension) и зафиксировать миграцию/несовместимость.
3. **ISA v2 sticky overflow faults + deferred regulation/regulatory bias** —
   семантика `Overflow` fault, флаг/версия, аддитивный тег `SimV2VmFault = 6`,
   conformance; отдельный ADR по regulatory bias/deferred regulation.
4. **VM tick continuation (ISA v2)** — сохранение mid-gene IP/контекста между
   тактами, стоимость, детерминизм, snapshot v2 extension/StateRootHash
   update, replay/migration.
5. **VGEN v3 gene provenance/stable names** — новый `format_version = 3` с
   опциональным блоком provenance/имён, `migrate_v2_to_v3`, roundtrip/golden/
   hash-тесты; v1/v2 заморожены.
6. **Debugger v2 conditional predicates/watchpoint expressions** — versioned
   host wire для произвольных предикатов, genome-scope, hit count и
   наблюдения на фазы; MemoryWrite (kind 8) и GeneVM memory conditions уже
   доступны.
7. **UI для v2.3 DTO и mutation events** — панель Energy Debugger на
   `GetEnergyLedger`, отображение mutation-событий в Event Log/Lineage UI,
   индикатор `MemoryWrite` watchpoint; без изменения протокола.

## Рассмотренные альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Реализовать ISA v2 opcodes поверх текущего `ISA_VERSION = 1`/`opcode()` без версии генома | Слово с opcode 45 в legacy v1-геноме перестало бы быть `UnknownOpcode`, меняется поведение/`state_hash`/golden; нарушение «never reuse opcode numbers» и v1-совместимости |
| Включить `Mutation` schema 1 payload на месте `0x2003` | Меняет принятую v1-семантику зарезервированного ID и существующий тест `UnsupportedMessageType(0x2003)`; выбран отдельный `event_schema_version = 2` только для Mutation, legacy-байты не тронуты |
| Переиспользовать minor 2 или существующий ID для Energy ledger | Нарушает permanent ID/minor контракт; выбран новый `0x400E/0x500E` и minor `3` |
| Ввести память-watchpoint новым полем в существующий `BreakpointSpecV1` | Ломает байты v1-команд; выбран новый `BreakpointSpecKindV1 = 8` |
| Сделать `sticky overflow`/continuation/regulatory bias opt-in флагом в v1 | Меняет семантику v1/fixtures и требует версии состояния/миграции; отложено в ISA v2 с явным ADR |

# ADR-0022. StateRootHash v2 и полнота авторитетной схемы

Статус Accepted

## Задача

v1 `state_hash` манифеста (`VGSTATE1`) считается по дескрипторам секций и
зависит от страниц/тайлов/опционального журнала; `Simulation::state_hash`
(`vitagene-sim-state-v1` / `...-v2`) покрывает runtime-поля, но не является
placement-independent корнем логического состояния. Для длинных вселенных
нужны точный `age_ticks: u64`, глобальные и scoped счётчики инструкций `u128`,
явный аудит внешнего вещества, полный учёт очередей/резервов/таймеров/RNG/линии
и однозначное владение transport/signal-полями связей. При этом нельзя менять
на месте `ManifestV1`, `VGSTATE1`, v1/v2 секции, `VGS` v1/v2 и существующие
golden-байты.

## Решение

### 1. Новый домен и формула логического корня

Вводится отдельный версионированный корень `StateRootHash` v2
(`vitagene_protocol::state_root_v2`), не заменяющий и не переинтерпретирующий
`VGSTATE1`/`vitagene-sim-state-v1`:

```text
root_domain       = b"vitagene-state-root-v2"
leaf_domain       = b"vitagene-state-root-v2/leaf"
collection_domain = b"vitagene-state-root-v2/collection"
algorithm_version = 2 (u16 LE)

leaf_digest(kind, key, value) =
    BLAKE3(leaf_domain || kind_le_u16
           || key_len_le_u32 || key
           || value_len_le_u32 || value)

collection_digest(kind, schema_version, leaves sorted by typed key) =
    BLAKE3(collection_domain || kind_le_u16 || schema_version_le_u16
           || leaf_count_le_u32 || leaf_digest_1 || ... || leaf_digest_n)

descriptor = kind_le_u16 || schema_version_le_u16
          || leaf_count_le_u32 || collection_digest[32]

StateRootHashV2 =
    BLAKE3(root_domain || algorithm_version_le_u16
           || collection_count_le_u32
           || descriptor_1 || ... )      // collection kinds ascending
```

Правила:

- Каждая обязательная логическая коллекция всегда присутствует в корне, даже
  пустая (`leaf_count = 0`). Число коллекций фиксировано для версии 2.
- Внутри коллекции листья сортируются по типизированному каноническому ключу
  (числовой порядок, включая signed `i64` координаты блоков), а не по memcmp
  little-endian байтов и не по порядку вставки. Дубликаты ключей — ошибка.
- Несколько коллекций имеют singleton-ключ (пустые байты); ключи `Id(u64)`,
  `Pair(u64,u64)` и `FieldBlock { layer: u16, block_y: i64, block_x: i64 }`
  кодируются фиксированной шириной little-endian (8/16/18 байт). Значения
  кодируются каноническим little-endian без `usize`, padding и float.
- `schema_version` коллекции в версии 2 равен `1` и входит в
  collection digest и корень. Смена состава/семантики записи, ключей, формул или
  доменов требует нового `algorithm_version`/домена (v3) и ADR; «тихая»
  перегенерация golden-векторов запрещена.
- Логический блок поля — фиксированная константа спецификации `64×64`
  клеток, обрезаемая по `width_cells × height_cells`; `geometry.chunk_size`
  в корень не входит.
- `WorldSnapshotV2.geometry.chunk_size`, `scheduler.sim_state_hash`,
  `scheduler.surface.markers` (derived digest, проверяется restore-ом) и
  `WorldSnapshotV2.replay` (журнал) исключены из корня. Изменение любого из них
  меняет legacy v2 section `state_hash`, но не `StateRootHashV2`.

### 2. Логические коллекции и покрытие

Постоянные `collection_kind` (числа не переиспользуются):

| Kind | Коллекция | Ключ | Значение (канонические поля) |
| --- | --- | --- | --- |
| 1 | `WorldConfig` | singleton | семантический `WorldConfigV2` без `chunk_size` |
| 2 | `SchedulerControl` | singleton | `tick`, `sim_time_q32_32`, `phase`, `next_tick`, `settled_reservations`, `released_reservations` |
| 3 | `SchedulerCounters` | singleton | `SimCountersV2` + все extension-счётчики (combat/surface/transmission/abiotic/mutation/conjugation/differentiation/phenotype), отсутствующие расширения нормализуются в нули |
| 4 | `AuditLedger` | singleton | `initial_matter_raw`, `initial_energy_pool_raw`, `heat_raw`, `external_energy_input_raw`, `external_matter_input_raw`, `matter_decay_sink_raw` |
| 5 | `Allocator` | `Id(allocator_kind)` | `next_*`: 1 cell, 2 bond, 3 genome, 4 lineage event, 5 organism, 6 reservation |
| 6 | `Cell` | `Id(CellId)` | все поля `CellStateV2` + нормализованные envelope-поля (`envelope_q16`, `envelope_integrity_q16`, `phenotype_maintained`) |
| 7 | `VmState` | `Id(CellId)` | полный `VmStateV2`: регистры, память, IP, active_gene, fuel, flags, faults, last_fault, halted, epigenome, tick |
| 8 | `Bond` | `Id(BondId)` | физическая связь: концы, слоты, rest length, stiffness, damping, strain_ticks |
| 9 | `TransmissionJunction` | `Id(BondId)` | neural-like junction: weight, threshold, delay, decay, направления, potential и FIFO pending ring |
| 10 | `Genome` | `Id(GenomeId)` | digest + канонические bytes |
| 11 | `LineageEvent` | `Id(event_id)` | полная `LineageRecordV2`, включая повторные `genome_id` (VIT-112), parents, edges, mutation_kind, tick, cell/lineage, birth_depth, fate, digest |
| 12 | `RngStream` | `Id(stream_id)` | algorithm id/version (`PCG32` = 1/1), state, increment (odd) |
| 13 | `PhysicsState` | singleton | `solver_version` |
| 14 | `PhysicsBody` | `Id(CellId)` | pos/vel/radius/mass/alive/remainders |
| 15 | `FieldState` | singleton | width, height, channel count, chemistry cumulative sinks |
| 16 | `FieldBlock` | `FieldBlock { layer, block_y, block_x }` | dense row-major clipped `64×64` блок; слои: channel current `2*c`, next `2*c+1`, flow = 44, organic fuel = 45, organic detritus = 46 |
| 17 | `PendingAction` | `Pair(CellId, queue_index)` | полный `ActionEnvelopeV2` (FIFO-индекс входит в ключ) |
| 18 | `DivideRequest` | `Id(CellId)` | пустое значение (set) |
| 19 | `Heading` | `Id(CellId)` | `heading_raw: i32` |
| 20 | `PendingAttach` | `Id(CellId)` | partner cell, tick |
| 21 | `PendingHgt` | `Id(CellId)` | donor genome, donor cell, tick |
| 22 | `Reinforcement` | `Id(CellId)` | amount_raw, expires_tick |
| 23 | `Reservation` | `Id(reservation_id)` | tick, phase, source cell, ordinal, kind, target, channel, amount_raw |
| 24 | `OrganismComponent` | `Id(organism_id)` | cells, creation_tick, predecessors |
| 25 | `OrganismEdge` | `Pair(cell_a, cell_b)` | пустое значение (set) |
| 26 | `CareerState` | singleton | capacity, evicted |
| 27 | `CareerRecord` | `Id(CellId)` | live/archived tag + полная `CellCareerSummary` |
| 28 | `InstructionCounter` | `Pair(scope, cell_id)` | `u128` LE; scope 0 = global (cell_id 0), scope 1 = per-cell |

Аудит полноты (old → new):

- `age_ticks: u32` v1 DTO → `u64` в `CellStateV2`/`Cell`; существующая
  lossless-миграция v1→v2 расширяет точно, границы `0`, `u32::MAX`,
  `u32::MAX+1`, `u64::MAX` покрыты golden-вектором SRH2-05.
- Очереди намерений, резервы/фазы/таймеры, lifecycle `Replicating`/
  `ReadyToDivide`/`Dead`, `headings`, pending attach/HGT, reinforcement
  deadlines, epigenome/polarity и phenotype/envelope-состояние уже имели
  версионированные поля v2 extension v7–v11; теперь они явно представлены
  логическими коллекциями корня и проверяются мутационной матрицей.
- Владение transport/signal: физический `Bond` владеет только механическими
  полями; `BondPageV1.transport_state`/`pending_signals`/`flags` не являются
  физической связью. В v2 сигнальное/нейронное состояние находится в
  `SchedulerTransmissionV2.junctions` (extension v3), которое и входит в корень
  коллекцией `TransmissionJunction`. Миграция v1→v2 отвергает ненулевые
  phantom-поля вместо синтеза нулей/значений.
- Глобальный счётчик инструкций `SimCountersV2.vm_instructions: u64` заморожен
  для совместимости; новый `u128` счётчик и scoped по клеткам счётчики входят в
  `InstructionCounter` и additive-расширение v12.
- Generic `accumulators`/`scheduled_events` в текущем runtime отсутствуют; ADR
  не выдумывает фиктивные листья. Реальные таймеры (lifecycle ticks, attach/HGT
  ticks, `expires_tick` reinforcement) сохраняются как абсолютные тики вместе с
  `tick` (относительный дедлайн выводится как `deadline - tick`) и входят в
  корень.
- RNG: runtime имеет два stateful `Pcg32`-потока (`simulation`, `mutation`);
  оба входят в `RngStream` с фиксированными algorithm id/version (1/1). Тестовый
  RNG/будущие per-cell потоки не появляются, пока не реализованы в runtime.
- Careers — наблюдённые записи, не влияющие на будущие тики, но входящие в
  checkpoint/лидерборд-состояние; по решению VIT-34 они включены в корень
  (`CareerState`/`CareerRecord`), чтобы одинаковые checkpoint-и давали
  одинаковый логический корень и мутация career-полей детектировалась.
- Replay/journal и производная аналитика остаются вне корня; они хранятся в
  optional-секциях/манифесте/catalog и не подменяют авторитетные поля.

### 3. Additive-расширение scheduler v2: extension v12

`SchedulerStateV2.long_state: Option<SchedulerLongStateV2>` добавляется только
как новое хвостовое расширение с версией 12 (флаги/секции
combat/surface/transmission/abiotic/mutation/conjugation/differentiation/
action_state/phenotype/careers в том же порядке, что v11, с явным флагом
extended phenotype, затем):

```text
u8 version = 12
... существующие optional sections ...
i64 external_matter_input_raw
u128 vm_instructions_u128 (LE)
u32 count + [u64 cell_id, u128 instructions] (строго по cell_id)
```

Свойства:

- При `long_state = None` байты v1..v11 и все существующие v2 golden/фикстуры
  не меняются. Legacy-захват `Simulation::to_snapshot_v2` заморожен и всегда
  записывает `long_state = None` (сохраняет существующие checkpoint ID и
  scientific-corpus golden); полный захват — новый API
  `Simulation::to_snapshot_v2_complete`, который пишет v12 только при
  не-default значениях (ненулевой external matter, `u128` счётчик != legacy
  `u64`, непустые scoped-счётчики). `Simulation::state_root_v2` использует
  полный захват. Для старого снимка без v12, который нужно поднять до полного
  представления, выполняется пересъёмка/миграция через полный захват.
- Старые reader-ы отвергают `version = 12` типизированной ошибкой
  `InvalidPayload("unsupported v2 scheduler extension version 12")` (честный
  отказ, без «попробовать оба формата»). Новый reader принимает v1..v12.
- `external_matter_input_raw` теперь хранится явно (ранее v2 восстанавливал его
  из replay); при отсутствии v12 restore сохраняет прежний replay-fallback, а
  корень нормализует поле в 0. Для старых v2-снимков с ненулевым внешним
  веществом, записанным только в replay, миграционное правило: переснять
  состояние текущим runtime или явно заполнить v12 (иначе логический корень
  отражает нормализованное значение). Legacy `Simulation::state_hash` уже
  покрывает `external_matter_input_raw` и `vm_instructions: u64`, но не новые
  `u128`/scoped поля; поэтому legacy-хеш и golden-ы не изменились.
- `ManifestV1.state_hash`/`CheckpointId`/`snapshot_schema_version = 2` не
  меняются. `StateRootHashV2` вычисляется API
  `WorldSnapshotV2::state_root_v2()` / `Simulation::state_root_v2(world_id)` /
  `LoadedCheckpointV2::state_root_v2()` и не записывается в поле v1
  `state_hash`.

### 4. First-divergence и честность

`diff_state_root_v2(left, right)` возвращает `StateRootV2DiffReport`
(`vitagene.state-root-v2.diff` v1): корни, `equal`, первое расхождение на
уровне коллекции (schema/leaf_count/digest/missing) и первое расхождение листа
в каноническом порядке (коллекция, типизированный ключ/hex, вид
`value_changed`/`missing_in_left`/`missing_in_right`) с leaf digest-ами.
Отчёт содержит `STATE_ROOT_V2_DIFF_HONESTY_CAVEAT`: первое расхождение в
каноническом порядке снимка показывает **где** логические состояния различны,
но не обязательно первый причинный тик/поле, породившее расхождение (та же
семантика честности, что у replay `FirstMismatchingCheck`). Коллекционные
digest-ы также доступны в `StateRootV2::collections()`.

### 5. Версионирование, миграция и структура

- v1 `ManifestV1`/`VGSTATE1`/`ObjectKind`/`VGO1`/`.vgs` v1 и v2
  (`VGIX` v2, manifest v2) остаются неизменными; v1 `WorldSnapshot`/секции и
  golden-фикстуры не трогаются.
- Lossless-миграция v1→v2 остаётся прежней (`migrate_v1_to_v2`): расширяет
  `age u32→u64` без потерь, отвергает phantom-поля (`orientation`/`phenotype`,
  `exec_state`/`timers`, `transport_state`/`pending_signals`/`flags`) и
  непредставимые scheduler-поля через `LosslessImpossible`, не мутирует
  оригинал; структурная совместимость не равна поведенческой.
- Старые v2-снимки (extension ≤11) читаются; отсутствующие v12-поля
  нормализуются документированным образом. Понижение v2→v1 запрещено.
- Неполный/несогласованный захват (дубликаты ключей, отсутствующая коллекция,
  висячая ссылка phenotype на несуществующую клетку, неподдерживаемая версия
  расширения/схемы, повреждённый payload) даёт типизированную ошибку
  (`StateRootV2Error`/`ProtocolError`), без паники и без подстановки нулей.
- Golden-векторы `SRH2-00..08` хранятся в
  `crates/vitagene-protocol/tests/fixtures/state_root_v2_vectors.json` вместе с
  legacy v2 section hash; тесты проверяют layout/mutation/first-divergence,
  roundtrip/continuation, persistence и отсутствие регрессий v1/v2.

## Последствия

- Появился переносимый между раскладками/потоками корень, пригодный для
  сравнения логических состояний и диагностики расхождений; при этом frozen
  v1/v2 форматы и `CheckpointId` не изменились.
- Плоский отсортированный корень требует O(состояние) памяти/времени и
  пересчитывается целиком; Merkle/инкрементальный вариант — отдельная версия
  домена и бенчмарк-задача.
- Для длинных вселенных доступны `age_ticks: u64`, глобальные/scoped `u128`
  счётчики инструкций и явный audit-ledger внешнего вещества; старые снимки
  без v12 остаются читаемыми с документированными defaults/fallback.
- Проверки: `cargo test -p vitagene-protocol`, `-p vitagene-scheduler`,
  `-p vitagene-persistence` (включая новые `state_root_v2*` тесты) и clippy с
  `-D warnings` для затронутых крейтов.

## Уточнение применения при сохранении и воспроизведении

Новые сохранения хоста, снимки до и после вмешательства, резерв для отката
и обычный экспорт CLI используют полный захват. В CLI исторический экспорт
доступен через `--export-profile legacy-v11`. Он не пишет расширение v12
и привязку генезиса. При записи контрольной точки использует историческую
сводку расходов за жизнь клетки, исключая новые затраты на пигменты из
`envelope_raw`. Это сохраняет побайтовую совместимость архивов. Расход
энергии мира остаётся тем же. В режиме `current` по умолчанию в сводке
учитывается вся оплаченная стоимость стенки и пигментов.

Для старого одиночного основателя запись генезиса содержала локальный
`GenomeId`. Два разных первых генома могли получить один номер. У сравнения
по старому `Simulation::state_hash` есть дополнительное ограничение — в нём
нет, например, ёмкости запаса энергии. Новые журналы JSONL и манифесты
прогона получают дополнительную привязку `genesis_binding_v1` к каноническому
конфигу, содержимому первого генома и исходной записи генезиса. Двоичный
журнал остаётся прежним. Привязка восстанавливается из снимка по первому
геному в хранилище, которое сохраняет порядок присвоения идентификаторов.
У полных журналов без привязки для подтверждения результата требуется
контрольное значение в проверяемом интервале. Это позволяет читать старые
архивы и явно сообщать, когда их недостаточно для проверки.

## Ссылки

- [research/state-root-hash-v2.md](../research/state-root-hash-v2.md) — дизайн-вход VIT-68.
- [save-format-v1.md](../protocol/save-format-v1.md) — расширение v12 и версии.
- [persistence-spec.md](../persistence-spec.md) — контракт сохранения/восстановления.
- [ADR-0005](0005-persistence-cas-and-vgs.md), [ADR-0010](0010-distribution-ready-invariants.md),
  [ADR-0012](0012-external-interventions-and-provenance.md),
  [ADR-0013](0013-functional-phenotype-and-trait-economy.md),
  [ADR-0019](0019-heritable-epigenome-and-oriented-division.md),
  [ADR-0021](0021-cell-careers-and-leaderboards.md).

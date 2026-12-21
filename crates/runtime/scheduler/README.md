# vitagene-scheduler

**Слой:** L4 · **Статус:** реализовано (вертикальный срез этапа 1)

Оркестратор фиксированного шага симуляции, детерминированного разрешения
намерений, границ коммита, аудита сохранения и канонического хеша состояния.
Крейт headless (`#![forbid(unsafe_code)]`), без GPU/UI-зависимостей, только
целочисленная/Q16.16 арифметика в авторитетном состоянии.

## Публичный API

- `SimConfig` — `world: WorldConfig`, `seed`, `initial_cells`, `max_cells`,
  `initial_spacing`, `light_uniform_raw`, `light_gradient_raw_per_cell`,
  `light_gradient: Option<LightGradient>`, `light_cycle: Option<LightCycle>`,
  `nutrients_uniform_raw`, `nutrient_patches: Option<NutrientPatchPattern>`,
  `toxins_uniform_raw`, `temperature_uniform_raw`,
  `abiotic: AbioticConfig` (VIT-113: `decomposition_rate_q16`,
  `oxygen_uniform_raw`, `carbon_dioxide_uniform_raw`,
  `toxin_patches: Option<ToxinPatchPattern>`,
  `temperature_patches: Option<TemperaturePatchPattern>`,
  `temperature_cycle: Option<TemperatureCycle>`,
  `temperature: TemperatureConfig`; все дефолты нейтральны),
  `initial_fuel_raw_per_cell`, `initial_detritus_raw_per_cell`, `chemistry:
  ChemistryConfig`, `cadence: CadenceConfig`, `cell: CellConfig`, `metabolism:
  MetabolismConfig`, `vm: VmConfig` (в `Default` `trace_capacity = 0` для
  пропускной способности; стоимости/бюджет прежние), `physics: PhysicsConfig`,
  `morphogenesis: MorphogenesisConfig`, `mechanics: MechanicsConfig`,
  `combat: CombatConfig`, `offspring: OffspringConfig`, `metrics_max_rows`.
  `Default` — малый
  Genesis-подобный мир 32×32 поля (1 wu), 8 стартовых клеток, свет 1.0,
  нутриенты 24q на поле-ячейку, `max_cells = 4096`. `SimConfig::validate() ->
  Result<(), SimConfigError>`; `SimConfig::morphogenesis_config()` возвращает
  эффективную копию `MorphogenesisConfig` с синхронизированным `physics`.
- `MechanicsConfig` — параметры и стоимости физических механик (Q16.16 raw):
  `MOVE` (`move_base_cost_raw = 64`, `move_per_unit_cost_raw = 256`,
  `move_max_distance = 2.0`), `ROTATE` (`rotate_cost_raw = 64`), `THRUST`
  (`thrust_base_cost_raw = 64`, `thrust_per_force_cost_raw = 256`,
  `thrust_max_force = 4.0`), `EMIT` (`emit_base_cost_raw = 128`,
  `emit_per_strength_cost_raw = 256`, `emit_max_strength = 1.0`),
  `TRANSFER` (`transfer_cost_raw = 64`), `EXCHANGE`/`INTEGRATE`
  (`hgt_exchange_cost_raw = 128`, `hgt_integrate_cost_raw = 512`,
  `hgt_contact_factor ≈ 1.2`), `partner_search_radius = 4.0`; публичные
  константы `DEFAULT_*` и `HEADING_FULL_TURN_RAW = 65_536`. Курс поворота
  Q16.16: `1.0 = полный оборот`, направление движения/тяги квантуется в
  16 фиксированных направлений `division_direction((heading_raw >> 12) & 15)`
  (шаг 22.5°, 0 = `+X`).
- `CombatConfig` — параметры базовых атак/защиты и дозового ответа токсинов
  (ruleset 2, `Ruleset::Ecology`): `PUNCTURE` (`puncture_cost_raw = 8u`,
  `puncture_damage_raw = 0.5`), `DIGEST` (`digest_cost_raw = 4u`,
  `digest_max_dose_raw = 1.0`, `digest_damage_raw = 0.25`,
  `digest_energy_raw = 192u`, `digest_heat_divisor = 4`,
  `digest_biomass_ratio = 2`), `REINFORCE` (`reinforce_base_cost_raw = 2u`,
  `reinforce_per_amount_cost_raw = 2u` за `1.0`, `reinforce_max_amount_raw =
  1.0`, `reinforce_duration_ticks = 120`), материальная экскреция токсина
  (`toxin_excretion_base_cost_raw = 1u`, `toxin_excretion_per_q_cost_raw = 2u`
  за `1q`, `toxin_excretion_max_raw = 1q`) и дозовый урон поля `Toxins`
  (`toxin_damage_per_q_tick_raw = 512` Q16.16 повреждения за `1q` на базовый
  тик). Константы `DEFAULT_*` и `TOXIN_EXCRETION_CHANNEL = 5` (`EMIT TOXINS`)
  публичны. Значения по умолчанию сохраняют поведение и хеши ADR-0014.
- Детерминированные паттерны полей (целые/Fx, без float):
  `LightGradient { min_raw, max_raw, axis: LightAxis::{X,Y} }` +
  `light_gradient_raw_at(...)` (точные концы, целочисленная интерполяция по
  `dimension-1`); `NutrientPatchPattern { seed, count, radius, inside_raw,
  outside_raw }` + `nutrient_patch_centers(...)` (PCG32-поток
  `NUTRIENT_PATCH_STREAM`, диски в поле-ячейках без заворачивания);
  `LightCycle { period_ticks, on_ticks, on_level_raw, off_level_raw }` +
  `LightCycle::level_raw_at(tick)` (фаза `tick % period_ticks < on_ticks`;
  поле `Light` переустанавливается равномерно каждый базовый тик). Паттерны
  входят в `state_hash` и digest генезиса; взаимоисключимые световые паттерны
  отклоняются `SimConfigError::ConflictingLightPatterns`.
- `CadenceConfig` — `base_hz` (60), `environment_hz` (20), `perception_hz`
  (30, обязан совпадать с `genevm_hz`), `genevm_hz` (30), `metabolism_hz` (10),
  `physics_hz` (60, обязан совпадать с `base_hz`), `evolution_hz` (30),
  `statistics_hz` (1).
- `Simulation`:
  - `new(config, &Genome)`, `new_with_founders(config, &[Genome])`,
    `new_with_founders_at(config, &[Genome], Option<&[Vec2]>)`, `from_asm(config,
    source)`, `from_genome_bytes(config, bytes)` — создают состояние тика 0;
    стартовые геномы интернируются, слоты циклически назначаются на решётку
    `founder_positions` или на явные детерминированные позиции (нормализуются
    границей мира и входят в digest генезиса v3), в `ReplayLog` пишется запись
    `ScenarioChange` с BLAKE3-дайджестом генезиса (включает все геномы ростера
    по порядку; `Simulation::genesis_digest()/genesis_digest_hex()`);
  - `step() -> Result<(), SimError>`, `run_ticks(n)`;
  - `spawn_cell_at(genome, pos)` — только на тике 0 до первых шагов (для
    сценариев/тестов; обновляет начальный аудит-леджер);
  - `kill_cell(id, DeathCause) -> Result<Option<DeathOutcome>, SimError>` —
    явная смерть с возвратом ресурсов и записью тепла;
  - `audit() -> BalanceAudit`, `summary() -> SimSummary`;
  - `state_hash() -> [u8; 32]`, `state_hash_hex() -> String`;
  - `snapshot_frame(frame_id, world_id, branch_id, revision) ->
    Result<SimFrameV1, SimError>` (protocol v1 Full-кадр, валидируется;
    `FrameCellV1.phenotype_color_index` заполняется RGB555-индексом из
    кэшированного визуального фенотипа);
  - производный визуальный фенотип (VIT-83): эфемерный кэш
    `GenomeId -> PhenotypeV1/VisualPhenotypeV1` — `phenotype_cache_stats()`,
    `clear_phenotype_cache()`, `rebuild_phenotype_cache()`,
    `invalidate_phenotype_cache(genome_id)`; функции `visual_phenotype`,
    `phenotype_rgb8`, `visual_phenotype_for_genome`. Кэш не входит в
    snapshot/`state_hash`, не потребляет RNG; геномы без валидной `PHN1`
    получают нейтральный default. Host v2.1 запросы `GetPhenotype`
    (`0x4009`) и `GetPhenotypeTable` (`0x400A`) читают фенотип по
    genome/cell и отдают compact slot table для всех живых клеток;
    v1 `CellDetailsV1.phenotype_q16_16` заполняется `wall_thickness_q16`
    (0 для default) без изменения v1 layout;
  - журнал наблюдений карьеры и рейтинги (ADR-0021, VIT-138/VIT-140):
    `career(id)`, `careers()`, `careers_evicted()`, `career_retention()`,
    `career_snapshot()`, `set_career_retention(capacity)`; host v2.2 запросы
    `GetCellScorecard` (`0x400B`), `GetGenomeLeaderboard` (`0x400C`), `GetGenomeScorecard`
    (`0x400D`) читают committed-записи карьеры, фильтруют/группируют их,
    считают метрики и двумерный Pareto-фронт через `vitagene_analytics::fitness`
    и отдают уникальные portrait-слоты страницы через тот же кэш фенотипа;
    наблюдения не читаются `state_hash`/RNG, а снимок карьеры сохраняется
    аддитивной секцией snapshot v2 (прежние секции не меняются); запросы
    read-only и не меняют мир, RNG, `revision` или `state_hash`;
  - аксессоры: `tick()`, `config()`, `cadence()`, `world()`, `cells()`,
    `bodies()`, `bonds()`, `genomes()`, `chemistry()`, `catalog()`,
    `components()`, `lineage()`, `counters()`, `metrics()`, `last_metrics()`,
    `replay_log()`, `vm_state(id)`, `last_chemistry_report()`,
    `organic_fuel()`, `organic_detritus()`, `heat_raw()`,
    `external_energy_input_raw()`, `pending_metabolic_count()`,
    `cell_heading_raw(id)`, `pending_hgt_genome(id)`.
- `SimCounters` — рождения/смерти, replication/division starts/rejections,
  mutation events, VM ticks/instructions/faults/energy, metabolic
  applied/rejected/deduplicated, unsupported actions, счётчики механик
  (`moves`, `rotates`, `thrusts`, `attach_requests`, `attaches`,
  `attach_rejections`, `detaches`, `transfers`, `emits`, `receives`, `repairs`,
  `hgt_exchanges`, `hgt_integrations`, `hgt_rejections`,
  `bond_upkeep_charged`, `bond_upkeep_ruptures` и raw-энергия по каждой
  механике), боевые счётчики (`punctures`, `digests`, `reinforces`,
  `toxin_excretions`, `toxin_excreted_raw`, `toxin_damage_raw`,
  `damage_mitigated_raw` и raw-энергия по каждой боевой механике), счётчики
  фаз (chemistry/metabolism/evolution/physics/stats), диагностическое
  `physics_heat_raw`.
- `BalanceAudit`, `SimSummary`, `WorldBounds`, `SimConfigError`, `SimError`.
- `ActionEnvelope`, `ActionConflictClass`, `ActionTarget`,
  `action_conflict_class`, `action_target`, `order_action_envelopes`,
  `intent_priority`, `metabolic_key`, `encode_envelope`/`encode_intent` —
  канонический конверт намерения (ADR-0010), проекция `kind`/`target`/`payload`
  и тотальный порядок разрешения.
- `ReservationLedger`, `ReservationKey`, `ReservationKind`, `Reservation`,
  `ReservationRequest`, `ReservationError` — детерминированный реестр
  резервов ресурсов/связей/делений; `Simulation::reservation_ledger()` и
  `Simulation::pending_action_envelopes()` для наблюдения/трассировки.
- `WorldEnv`, `field_cell_coords`, `sample_local_light_raw` — адаптер
  `EnvironmentExchange` к полям мира и локальным органическим сеткам.
- `build_sense_inputs`, `cell_radius`, `cell_mass`, `founder_positions`.

## Конвейер тика

`Tick 0` — полностью материализованное начальное состояние; первый
обрабатываемый тик — `Tick(1)`. Каждая фаза проверяет `Tick::is_due(rate,
base)`. Порядок фаз: **Environment → Perception+GeneVM+Action resolution →
Metabolism & Signaling → Physics → Evolution → Commit/Statistics**.

| Частота | Тики (60 Гц база) | Фазы |
| --- | --- | --- |
| 20 Гц | 3, 6, 9, … | `Chemistry::step` (диффузия/распад, проверка `StepReport::is_conserved`) + в ruleset 2 абиотическое разложение `D → N` вне клеточной очереди (ledger `decomposition_processed_raw`, потенциал `D→N` в `heat_raw`) |
| 30 Гц | 2, 4, 6, … | восприятие, `GeneVm::run_tick`, разрешение non-metabolic намерений + mutual `ATTACH`, evolution |
| 10 Гц | 6, 12, 18, … | `accumulate_light`, применение metabolic-намерений |
| 60 Гц | каждый | физика `step_physics_with_flow` (flow-поле по умолчанию 0) |
| каждый базовый тик | 1, 2, 3, … | возраст, базовая поддержка `maintenance_cost_raw` (1u), upkeep связей при `tick % bond_upkeep_interval_ticks == 0` (1u/сторона каждые 6 тиков), sweep смерти |
| 1 Гц | 60, 120, … | `PopulationMetrics` + `MetricsTimeSeries` |

### Восприятие и GeneVM (30 Гц)

Для живых клеток в порядке возрастания `CellId` строится `SenseInputs`:
`NUTRIENTS`, `LIGHT`, `TEMPERATURE`, `OXYGEN`, `TOXINS`, `SIGNAL`,
`PHEROMONE` — билинейные пробы полей; `ENERGY` = `energy_raw * 256` (энергия
клетки в Q16.16 `u`, поэтому `WHEN ENERGY >= 1536` сравнимо с целыми `u`);
`BIOMASS` = `b_raw`; `INTEGRITY` = `membrane_integrity_raw`; `AGE` = возраст в
Q16.16 тиках; `NEIGHBORS` = число соседей в радиусе `3*radius` из
пространственного индекса; `DAMAGE` = `damage_raw`; `WASTE` = `d_raw`;
`WATER`/`KIN` = 0. Градиенты полевых каналов — центральная разность по X
`sample(pos + cell_size) - sample(pos - cell_size)`. `SCAN` заполняет
`NEIGHBORS`/`FOOD`/`DANGER`/`SIGNAL`. Все 16 слотов `received_signals`
(`RECEIVE slot -> Rd`) заполняются локальной билинейной пробой поля `Signal`
(в v1 один физический сигнальный канал; `channel` в `EMIT` проверяется на
`0..16`).

Топливо VM = `cell.energy_raw`: перед `run_tick` в `VmState.fuel`
записывается энергия клетки, после тика `cell.energy_raw = vm.state.fuel`,
разница `spent` один раз добавляется в `heat_raw` (двойного списания нет).
`VmState` (регистры, память, эпигеном, faults, fuel, tick) хранится по
`CellId` в `BTreeMap` и входит в хеш; дочерняя клетка получает свежий
`VmState::new(0)` (эпигеном/регистры не наследуются, ADR-0007). Буфер
`CellActions` ограничен `VmConfig::max_actions_per_tick`.

### Разрешение действий (30 Гц)

Каждое намерение оборачивается в канонический `ActionEnvelope { tick, phase,
source_cell, source_gene_reference, source_instruction_address,
action_ordinal, intent, reservation_ref }`, где `intent` — неизменённый
`ActionIntent` (payload); `kind()`, `target()` (`ActionTarget`) и
`payload_bytes()` дают каноническую проекцию `kind/target/payload` без
изменения 45-op ISA. `source_gene_reference`/`source_instruction_address`
честно равны `None`: API VM v1 (`run_tick`/`run_tick_summary`) не отдаёт
происхождение отдельного интента, а debugger-трасса диагностическая и не
меняет авторитетные конверты. `reservation_ref` заполняется только при
наличии реального резерва (например, в сохранённых/трассируемых записях);
VM-конверт создаётся с `None`.
Приоритеты v1 (больше — раньше): `ABSORB 90`, `SYNTHESIZE 80`, `CONVERT 70`,
`REPAIR 60`, `REPLICATE 50`, `DIVIDE 40`, остальные 0. Тотальный порядок:
приоритет desc, `CellId` asc, тик asc, `action_ordinal` asc, `phase` asc,
канонические байты конверта asc (tie-break делает результат независимым от
порядка входа даже для вручную собранных дубликатов ключей).
`resolve_action_envelopes` — публичная точка детерминированного пакетного
разрешения (та же, что используют последовательный, быстрый и параллельный
VM-пути).

**Конфликтные кластеры и резервы.** `ATTACH`/`DETACH` (связи/слоты),
`TRANSFER` (пулы донора и вместимость получателя), `DIVIDE`/`REPLICATE`
(слот деления) и контактные `DIGEST`/`PUNCTURE`/`REINFORCE` (атака/защита)
образуют многообъектные кластеры по конкретным клеткам/каналам. Перед любой
мутацией интент атомарно резервирует нужные ключи через `ReservationLedger`
(`EnergyDebit`, `PoolDebit`, `PoolCredit`, `BondSlot`, `Attachment`,
`Division`, `ContactAttack`, `ContactDefense`); при успехе резерв
`settle`-ится (потребляется), при отказе/истечении/смерти — `release`-ится
без частичных изменений. Резервы с монотонными `next_id`, счётчиками
settle/release и активными записями входят в аддитивное расширение
`SchedulerStateV2.action_state` (версия расширения 8) и восстанавливаются на
границе коммита; `world_epoch` остаётся эфемерной метаинформацией шлюза и не
персистится (ADR-0010 §5). `DIVIDE` дедуплицируется по клетке и слоту
деления, `ATTACH` удерживает направленный резерв до взаимного образования
связи или истечения окна, `TRANSFER` не может дважды потратить один пул или
превысить вместимость получателя, атака на мёртвую цель атомарно
отклоняется.

- `REPLICATE` → `CellStore::start_replication(cell_id, tick, L, &CellConfig)`;
  при успехе `copy_cost = 64u + L*u` (сырая цена из `ReplicationStart`)
  добавляется в `heat_raw`; при отказе состояние не меняется
  (`replication_rejections`).
- `DIVIDE` → принимается, если клетка уже `ReadyToDivide`; если клетка
  `Replicating` и копия завершается на этом базовом тике
  (`started_tick + duration_ticks <= tick`), планировщик продвигает автомат
  `CellStore::advance_replication` до `ReadyToDivide` и принимает запрос.
  Иначе — атомарный отказ.
- `EXPRESS`/`SILENCE` — уже применены внутри VM-тика (эпигеном);
  принимаются как no-op. `RECEIVE` — no-op (значение уже прочитано VM из
  `received_signals`), увеличивает счётчик `receives`.
- `MOVE { heading, distance }` — сдвиг по 16-направленной таблице на
  `min(distance, move_max_distance)` (минус — атомарный отказ); стоимость
  `move_base + ceil(move_per_unit * distance)`, списывается из энергии и
  добавляется в `heat_raw`; позиция нормализуется границей мира, обновляются
  индекс мира и тело физики.
- `ROTATE { delta }` — курс клетки хранится в `headings: BTreeMap<CellId,
  i32>` (Q16.16 обороты, `rem_euclid(65_536)`); стоимость `rotate_cost_raw`.
- `THRUST { force }` — знаковая сила вдоль текущего курса, ограничена
  `±thrust_max_force`; скорость ограничивается `physics.max_speed`; стоимость
  `thrust_base + ceil(thrust_per_force * |force|)`.
- `ATTACH { target }` — Q16.16-селектор `target`: неотрицательная целая часть
  (`target >> 16`) — ранг соседа в детерминированном списке живых клеток в
  радиусе `partner_search_radius`, отсортированном по `(distance_sq, CellId)`.
  Запрос попадает в `pending_attach`; взаимные запросы (окно
  `attach_intent_window_ticks`, оба направления) разрешаются
  `resolve_attach_requests` в конце фазы действий. При образовании связи обе
  стороны платят `bond_creation_energy_per_side` (8u) → `heat_raw`, клеткам
  выставляются `bond_slots`/`bond_id`, `ComponentTracker::add_bond`
  объединяет организмы; при материальной цене `B` переводится в локальный
  детрит (потенциал `B`=`D`, аудит закрыт). При отказе пара удаляется из
  `pending_attach`, растут `attach_rejections`/`action_rejected`.
- `DETACH { target }` — селектор ранжирует только связанных партнёров;
  односторонний разрыв (`detach_pair`) без стоимости (VM уже оплатил
  инструкцию): слоты связей обеих клеток очищаются, компоненты пересчитываются
  (`resolve_removals`), `detaches += 1`.
- `TRANSFER { substance: u8, amount, target }` — требует существующей связи с
  выбранным партнёром; `substance` — канал ресурсов `0..5` (`N,F,B,M,D,X`),
  `amount` — Q16.16 `q`; перенос атомарен при достатке ресурса у источника и
  вместимости `MetabolismConfig::capacity_raw` у получателя; материя
  сохраняется, стоимость `transfer_cost_raw` → `heat_raw`.
- `EMIT { channel: u8, strength }` — `channel < 16`, `strength > 0`
  ограничивается `emit_max_strength`; добавляет Q16.16 `strength` в поле
  `Signal` в поле-ячейке клетки (насыщение `i32`); стоимость
  `emit_base + ceil(emit_per_strength * strength)` → `heat_raw`. `Signal` —
  нематериальный канал, вне материального/энергетического реестра; распад и
  диффузия — химией (`decay_rate=1/4`, `diffusion_rate=1/4`). В ruleset 2
  (`Ecology`) канал `TOXIN_EXCRETION_CHANNEL = 5` (`EMIT TOXINS, Ramount`)
  зарезервирован под материальную экскрецию: до `strength` (≤
  `toxin_excretion_max_raw`) из пула клетки `X` переносится в локальную
  поле-ячейку `Toxins` без потери массы (тот же ресурс меняет корзину),
  стоимость `toxin_excretion_base + ceil(per_q * amount)` → `heat_raw`;
  при `X <= 0` — атомарный отказ. В legacy-правилах канал 5 сохраняет
  прежнюю сигнальную маршрутизацию.
- `REPAIR { amount }` — лечит `min(amount, damage_raw)` через `Cell::repair`
  по цене `CellConfig::repair_cost_raw(actual)` (12u за 1.0 повреждения);
  энергия списывается `Cell::repair`, то же значение добавляется в `heat_raw`;
  при отсутствии повреждений — атомарный отказ.
- `EXCHANGE { partner }` — выбирает живого соседа по селектору в пределах
  `partner_search_radius` и проверяет физический контакт
  `dist <= hgt_contact_factor * (r_a + r_b)`; при успехе платит
  `hgt_exchange_cost_raw`, сохраняет `PendingHgt { donor_genome, donor_cell,
  tick }` в `pending_hgt` (входит в `state_hash`).
- `INTEGRATE { locus }` — требует `pending_hgt`; детерминированно встраивает
  ген донора `donor.genes[locus % len]` в локус реципиента
  `locus % (genes.len() + 1)` (либо заменяет ген `locus % genes.len()`, если
  вставка нарушает лимиты формата), валидирует и интернирует новый геном
  (`GenomeStore::intern_genome`, старый геном не мутируется), заменяет
  `cell.genome`, добавляет запись `LineageGraph::add_hgt_transfer` с
  вертикальным родителем-реципиентом и горизонтальным донором (горизонтальное
  ребро не увеличивает `birth_depth`), платит `hgt_integrate_cost_raw` →
  `heat_raw` и снимает `pending_hgt`. Отказы инкрементируют
  `hgt_rejections`/`action_rejected`.
- `PUNCTURE { target }` (ruleset 2) — выбирает живого соседа по селектору и
  требует физический контакт; при неоплате/вне контакта — атомарный отказ.
  Списывает `puncture_cost_raw` (8u) в `heat_raw`, наносит
  `puncture_damage_raw` (1/2 целостности) через `Cell::apply_damage` с учётом
  активного `REINFORCE`; при `membrane_integrity <= 0` или
  `damage >= max_damage_raw` немедленно убивает цель (`MembraneRuptured`/
  `DamageLimitExceeded`) с полным возвратом вещества/тепла.
- `DIGEST { target, amount }` (ruleset 2) — тот же выбор цели/контакт; доза
  `amount` ограничена `digest_max_dose_raw` (1.0), стоимость
  `digest_cost_raw` (4u) → `heat_raw`; переносит до `2q B`, `1q M` и `192u`
  свободной энергии цели (не трогая резерв дочери) в пулы атакующего; из
  изъятой энергии `ceil(E / digest_heat_divisor)` уходит в тепло; урон
  `0.25 * dose` (минимум 1 raw) применяется через `REINFORCE` и может убить
  цель немедленно. Аудит массы/энергии закрыт точно.
- `REINFORCE { amount }` (ruleset 2) — за
  `reinforce_base + ceil(reinforce_per_amount * granted)` энергии (→
  `heat_raw`) добавляет ограниченную (до `reinforce_max_amount_raw`) защиту
  `amount_raw` на `reinforce_duration_ticks` базовых тиков; повторное
  действие суммирует остаток (с потолком) и обновляет срок. Защита 1:1
  поглощает входящий урон `PUNCTURE`/`DIGEST` и локальных токсинов, уменьшает
  `damage_mitigated_raw`, удаляется при исчерпании/истечении и входит в
  `state_hash`/snapshot v2.
- В legacy-правилах `PUNCTURE`/`DIGEST`/`REINFORCE` по-прежнему атомарно
  отклоняются (`action_rejected`, `unsupported_actions`), а поле `Toxins` не
  наносит дозового урона.
- Любая стоимость механики списывается из `cell.energy_raw` и ровно на ту же
  raw-величину добавляется в `heat_raw` (энергетический аудит закрыт);
  материальный перенос/конвертация `B→D` при создании связи сохраняют
  материю и потенциал.

### Метаболизм (10 Гц) и поддержка (каждый тик)

Метаболические намерения (`ABSORB`/`SYNTHESIZE`/`CONVERT`) из VM-тиков
накапливаются в очереди по клеткам (лимит `PENDING_METABOLIC_LIMIT = 64` на
клетку между метаболическими тиками) и исполняются на ближайшем 10 Гц тике.
Байты каналов — **пространство ресурсов `vitagene-metabolism` v1**:
`0 = N, 1 = F, 2 = B, 3 = M, 4 = D, 5 = X`; прочие значения отклоняются
(`UnsupportedChannel`). (В `vitagene-genome::Channel` `Biomass = 6`, а имена
`Fuel/Membrane/Detritus` отсутствуют; поэтому эталонный геном использует
числовые id 0..5.)

На метаболическом тике:

1. `accumulate_light(cell, env)` для каждой живой клетки: `a' = min(1, a + I)`,
   где `I` — локальный свет поля (`sample_field(Light)` в Q16.16 `[0,1]`).
2. Ожидающие намерения: клетки упорядочиваются по максимальному приоритету
   ожидающего интента (desc), затем `CellId` (asc). Внутри клетки — сначала
   `ABSORB` (канал asc), затем реакции в каноническом порядке каталога
   `0, 2, 1, 3, 4, 5, 6, 8`. На каждый ключ (`Absorb(channel)` или
   `Reaction(id)`) применяется только самое раннее (тик, ordinal) намерение;
   дубли считаются `metabolic_deduplicated`. Итог: не более 1q на вид реакции
   и не более одного поглощения на канал ресурса за клетку за метаболический
   тик. Каждое намерение исполняется `apply_intent` с `WorldEnv` (поля
   `Nutrients`/`Toxins` по ближайшей поле-ячейке; локальные сетки `organic_fuel`
   и `organic_detritus` по поле-ячейке); отказ атомарен (`metabolic_rejected`).
   Из `ReactionEffect` в леджер пишутся `heat_raw` и `external_energy_raw`.
3. Поддержка: каждый базовый тик `advance_age(1)` и `charge_maintenance` (1u);
   при нехватке энергии `MaintenanceOutcome::Died` → смерть; затем истечение
   `REINFORCE`, в ruleset 2 — дозовый урон токсинов: для каждой живой клетки
   `dose = floor(local_toxins_raw * toxin_damage_per_q_tick_raw / 1.0)` по
   билинейной локальной пробе поля `Toxins` (учитывается длительность —
   урон накапливается каждый базовый тик, и защита `REINFORCE`); при
   достижении порога целостности/повреждений клетка умирает с причиной
   `ToxinDamage`. После этого sweep нежизнеспособных (`energy_raw <= 0` →
   `MaintenanceUnpaid`, `membrane_integrity_raw <= 0` → `MembraneRuptured`,
   `damage_raw >= max_damage_raw` → `DamageLimitExceeded`).

Смерть (`kill_cell` / `charge_maintenance` outcome): `B+M+F+D` → локальная
сетка детрита в поле-ячейке клетки; `N` → поле `Nutrients`; `X` → поле
`Toxins`; `outcome.heat_raw` (остаток энергии + потеря потенциала `F -> D`)
→ `heat_raw`; тело/связи/`VmState`/pending/запросы деления/`headings`/
`pending_attach`/`pending_hgt` удаляются, слоты связей партнёров очищаются;
при отсутствии других живых клеток с этим геномом узел линии помечается
`Extinct`. Разрывы связей по физике (перегрузка/разрыв) и upkeep-нехватке
также очищают `bond_slots` обеих клеток и пересчитывают компоненты.

### Эволюция (30 Гц)

Для всех живых клеток (снимок `CellId` на начало фазы) вызывается
`advance_replication`. Для `ReadyToDivide` с принятым `DIVIDE`:

1. Засчитываем попытку. Если достигнут предел численности, отклоняем
   запрос до поиска позиции. При отсутствии заявок индекс тел не строится.
2. Ищем свободное место в пространственном индексе по 16 направлениям
   в порядке от курса или от направления, рассчитанного по номеру клетки.
   Если места нет, клетка остаётся готовой к делению. Правила 3 проверяют
   расстояние до родителя с учётом переноса через край мира.
3. До вызова генератора мутаций проверяем, хватит ли энергии обеим клеткам
   при заданных долях и округлении. Учитываем цену деления, точности
   копирования и наследования меток.
4. При успехе создаём дочь со своим телом и состоянием GeneVM, добавляем
   её в мир и граф связности. Каждая мутация имеет собственный номер
   события, даже если эта программа уже встречалась. В правилах 3 масса
   и радиус тела родителя меняются в этом же тике до следующего деления.
   Правила 1 и 2 сохраняют прежнюю задержку до фазы физики.
5. Погашаем или освобождаем активные резервы по ключу в порядке выдачи.
   Индекс восстанавливается из записей снимка. По завершении фазы
   очищаем очередь и оставшиеся резервы деления.

[Экспериментальный профиль правил 3](../../../docs/adr/0029-division-geometry-and-attachment-pairs.md)
выбирается явно. По умолчанию продолжают действовать правила 2.

### Аудит сохранения

`BalanceAudit` вычисляется из текущего состояния:

- Материя v1: `N` (поле `Nutrients` + клетки), `F` (сетка `organic_fuel` +
  клетки), `B` (клетки), `M` (клетки), `D` (сетка `organic_detritus` +
  клетки), `X` (поле `Toxins` + клетки). `Light`, `Temperature`, `Signal`,
  `Oxygen`, `CO2` не входят в материальный реестр v1.
- Потенциал: единый глобальный `potential_raw = trunc(W / (Q_RAW/U_RAW))`, где
  `W = Σ_r matter_raw[r] * potential_u_per_q[r]` по агрегированным итогам
  ресурсов (порядок `N,F,B,M,D,X`). Раунд один раз по общему взвешенному
  запасу (а не по каждому виду ресурса), поэтому переносы веществ с равным
  потенциалом (`B`/`M`/`D` — 48u/q) не создают дрейф ±1 raw, а смерть/реакции
  считают дельту потенциала от того же глобального леджера.
- Энергия: `energy_pool = Σ cell.energy_raw + potential`;
  `energy_residual = initial_energy_pool + external_energy_input_raw -
  energy_pool - heat_raw`.
- Материя: `matter_residual = matter_total + matter_decay_sink - initial_matter`.
- `balanced == (matter_residual == 0 && energy_residual == 0)`.
- Смерть: тепло фиксируется как точная дельта `E + P_before - P_after` по
  глобальному взвешенному запасу (`weighted_matter_sum`, поддерживается
  инкрементально на реакциях/смерти), а не как локально округлённый потенциал
  клетки; поэтому дробные `F` (после делений) не накапливают невязку.
  Возвращаемый `DeathOutcome` из `Simulation::kill_cell` синхронизирует
  `heat_raw`/`energy_out_raw` с леджером (VIT-76: S2 patchy тик 1974, S3
  периодический стресс тик 2032, prom512 тик 2143).

Начальный леджер фиксируется на тике 0 (включая спавны через
`spawn_cell_at`). Распад материальных полей `Nutrients`/`Toxins` в
`SimConfig::validate` запрещён (`MatterDecayUnsupported`) — диффузия
сохраняется химией точно, распад разрешён только для нематериальных каналов
(`Signal`, `Light` и т.д.). Тепло физики (`PhysicsStepReport::total_heat`)
носит диагностический характер (`counters.physics_heat_raw`) и не входит в
`U`: кинетическая энергия в v1 не учитывается в энергетическом реестре.

### `state_hash`

BLAKE3-256 по канонической байтовой сериализации (`"vitagene-sim-state-v1"`):
ключевые поля конфига, `tick`, `SimCounters`, накопленные леджеры
(`initial_*`, `heat`, `external`, `matter_decay_sink`), состояния потоков
`Pcg32`, все текущие буферы полей мира (по каналам), flow-поле, кумулятивные
стоки химии, `organic_fuel`/`organic_detritus`, интернированные геномы
(`GenomeId` + канонические байты), клетки (все пулы/состояние/жизненный цикл/
слоты связей), `VmState` по клеткам, pending-конверты и `divide_requests`,
`headings` (курсы клеток), `pending_attach`, `pending_hgt`, параметры
`MorphogenesisConfig`/`MechanicsConfig`, тела (позиция/скорость/радиус/масса/
remainders) и связи, отображение клетка→организм + `next_organism_id`, записи
линии в порядке `(birth_depth, genome_id)`. Non-default `CombatConfig` и
активные записи `REINFORCE` добавляются в конец канонического потока с
маркерами (`0x43`/`0x52`), поэтому дефолтные миры (включая golden VIT-121)
сохраняют прежний хеш; боевые счётчики — диагностические и переносятся
snapshot-расширением, не меняя legacy-поток. Метрики и replay-журнал намеренно
не входят (производные/внешний журнал).

### `SimFrameV1`

`snapshot_frame` заполняет Full-кадр: `schema_version = 1`,
`frame_kind = Full`, `tick`, `revision`, `world_id`/`branch_id` (от
вызывающего), `world_epoch = 0`, `summary` (cell_count/bond_count/
field_tile_count = 0/state = Paused/speed 1:1/sim_time_q32_32 = tick/base_hz/
median_birth_depth_q16_16/max_birth_depth), клетки по возрастанию `CellId`
(координаты/скорость/радиус/энергия raw Q16.16, `kind` = короткий отпечаток
генома, `visual_flags`, `phenotype_color_index` = RGB555-индекс из
кэшированного визуального фенотипа), связи по `BondId`, `field_tiles = []`.
Кадр проходит `SimFrameV1::validate()` и кодируется/декодируется протоколом
v1; wire-layout не изменён. Полный 8-битный RGB и плотные слоты доступны
через `GetPhenotypeTable` (`PhenotypeTableV1`).

## Semantic LOD v0 (`vitagene_scheduler::lod`)

Read-only view для агентов/heads-up UI; не является состоянием симуляции и не
меняет `state_hash`/RNG/счётчики. Публичный API: `Simulation::lod_view(&LodQuery)
-> Result<LodReport, LodError>`, `build_lod_report(...)`, `LodLevel`
(`World=0`, `Chunks=1`, `Cells=2`, `CellDetail=3`, `parse`, `from_number`),
`LodQuery` (`world()`, `chunks()`, `cells(offset, limit)`,
`cell_detail(Option<CellId>)`, `for_level`). `LodQuery::validate()` проверяет
`limit` (`1..=4096`, default 256), `offset` — простой row offset.

- **L0 `world`**: `SimSummary`/`BalanceAudit` поля (tick сверху, `live_cells`,
  `births/deaths`, `genomes`, `lineage_nodes`, `bonds`, `free_energy_raw`,
  `matter_total_raw`, `heat_raw`, `external_energy_input_raw`,
  `matter_residual_raw`, `energy_residual_raw`, `balanced`, `bounds`) плюс
  производные `mean_energy` (`EnergyReading {raw,u,e_q16}`), `max_birth_depth`,
  `median_birth_depth_x2`, `organism_count`; `species_count` и перечисленные
  `unavailable` поля — `Unavailable` с причиной.
- **L1 `chunks`**: все чанки мировой сетки (`world.iter_chunks` размеры),
  отсортированы по `(chunk_x, chunk_y)`; агрегаты по клеткам, отнесённым к
  ближайшей поле-ячейке: `cell_count`, производные `mean_energy`,
  `dominant_genome_digest_prefix` (BLAKE3 префикс 16 hex, tie-break по
  digest), `bounds`; пустой чанк — `Unavailable`.
- **L2 `cells`**: страница клеток по возрастанию `CellId` (`offset`, `limit`,
  `total_cells`, `returned`, `has_more`, `next_offset`); на клетку `cell_id`,
  `position_raw`, `radius_raw`, `energy_raw`, производные `energy_u` и
  `energy_e_q16`, `age_ticks`, `birth_depth`, `genome_digest_prefix`, `alive`;
  нетрекаемые поля перечислены в `unavailable`.
- **L3 `cell_detail`**: запрошенная (`--lod-cell`) или минимальная живая
  клетка: пулы `n/f/b/m/d/x_raw`, `membrane_integrity_raw`, `damage_raw`,
  `light_accumulator_raw`, `birth_tick`, `genome_id`, `lifecycle`, производный
  `organism_id`; глубокие поля (`vm_state`, `sensors`, `action_resolution`,
  `lineage_history`, `species`, `energy_ledger`) — `Unavailable`.

Формат значений: `LodValue<T>::Available { value, derived }` (JSON
`{"status":"available","value":...,"derived":true|false}`) или
`Unavailable { reason }` (JSON `{"status":"unavailable","reason":"..."}`);
`Option` используется только для действительно необязательных фактов
(`bounds`, `next_offset`). Единицы в `LodReport::units`: `1u = 256 raw`,
`1E = 65536 raw`, `1q = 65536 raw`; `energy_e_q16` — raw Q16.16 в E.
`LodReport` содержит `schema = "vitagene.semantic-lod"`, `schema_version = 1`,
`level`, `level_name`, `read_only: true`, `authoritative: false`, `tick`,
`state_hash`, `units`, `data`; сериализация через `serde` (`Serialize`) в
фиксированном порядке полей, без HashMap. Тесты покрывают уровни/валидацию
limit, пагинацию, `Unavailable`, детерминизм JSON, неизменность
`state_hash`/счётчиков и совпадение с контрольным прогоном после LOD.

### Эфемерный VFX-capture (ADR-0025, VIT-161)

`TickCapture` (доступен через `tick_capture()`/`take_tick_capture()`) фиксирует
наблюдательные факты тика и полностью очищается в начале каждого `step()` (и
при ошибке шага); capture не входит в `state_hash`, snapshots, `ManifestV1`,
аудит, RNG и replay. Добавлены аддитивные записи:

- `CapturedTransfer { tick, source, target, bond_id: Option<u64>, substance, amount_raw }`
  — успешный `TRANSFER` по bond-соседу после списания/зачисления; `substance`
  — канал `N/F/B/M/D/X` (`0..=5`), `amount_raw` — фактически перенесённое
  положительное количество; `bond_id` ищется по паре клеток (`None` только в
  деградированном состоянии). Отдельного переноса `energy_raw` нет.
- `CapturedDamage { tick, cell_id, kind: DamageKind, requested_raw,
  envelope_mitigated_raw, pigment_mitigated_raw, reinforcement_mitigated_raw,
  applied_raw }` — разбивка стадий `apply_damage_chain`. Пишутся только
  неконтактные виды (`Toxin`, `Photo`, `Thermal`, `Other`); контактный урон
  `PUNCTURE`/`DIGEST` берётся из `CapturedContact` и в `damage` не дублируется.
  Старый `CapturedToxinDamage` сохранён и заполняется вместе с `DamageKind::Toxin`.
- `CapturedDeath` расширен последней позой до удаления (`x_q16_16`,
  `y_q16_16`, `radius_q16_16`); цвет/фенотип не тащится — UI использует
  последний отрисованный кадр или кэш фенотипа по `genome_id`.
- `CapturedSignalEmit { tick, cell_id, channel, strength_raw }` — broadcast
  `EMIT` в поле сигналов (`handle_emit`); neural bond-канал
  `CapturedTransmission` остаётся отдельным и `CapturedSignalEmit` не порождает.

Тесты `vfx_capture_tests` покрывают `TRANSFER` по всем веществам и отказы,
контактный capture без дублирования, разбивку toxin/photo/thermal/envelope/
pigment/`REINFORCE`, смерть с pose/причиной, разделение broadcast/neural
`EMIT` и неизменность `state_hash`/аудита/кадра при наблюдении capture.

### Эмиссия VFX-событий хостом (ADR-0025, VIT-162)

На границе завершённого тика `host::HostCore::commit_completed_tick` вызывает
`emit_vfx_events(&TickCapture)` и кладёт протокольные события в существующую
наблюдательную очередь `SimHost::drain_events()` (сериализуется в
`SimEventBatchV1`):

- `CapturedContact` → `CellAttack` (`Puncture`/`Digest`, все raw-поля,
  `ruptured`); `CapturedDamage` (неконтактные `Toxin`/`Photo`/`Thermal`/
  `Other`; `Contact*` не дублируется) → `CellDamage`; `CapturedTransfer` →
  `CellTransfer`; `CapturedTransmission`/`Fire`/`Plasticity` →
  `TransmissionImpulse`/`TransmissionFire`/`TransmissionPlasticity` (со знаком
  `amplitude_raw`, `due_tick` и `strengthened`); `CapturedSignalEmit` →
  `SignalEmit`. Новые payload-ы кодируются со схемой событий v3.
- `CapturedDeath` → `CellDied` (`cause_code 1..=7` стабильно из `DeathCause`;
  `age_ticks` и `returned_matter_raw` берутся из архивной записи карьеры
  `Simulation::career`, без выдумывания). `CapturedDivision` → `CellBorn`,
  только если дочерняя клетка ещё присутствует на границе коммита (координаты,
  `birth_depth`, genome ref и `parent_cell_id` консистентны); иначе запись
  пропускается без фабрикации.
- Порядок внутри тика детерминирован: категории `CellBorn`, `CellDied`,
  `CellAttack`, `CellDamage`, `CellTransfer`, `TransmissionImpulse`,
  `TransmissionFire`, `TransmissionPlasticity`, `SignalEmit`, внутри каждой —
  сортировка по стабильному ключу; `sequence` монотонен.
- Эмиссия только читает наблюдения и не меняет `state_hash`, RNG, аудит,
  snapshot/кадр и replay; capture по-прежнему очищается на каждом `step()`.
- Явный детерминированный счётчик потерь: `SimHost::lost_event_count()`
  учитывает переполнение ограниченной очереди событий (вытеснение старейшего
  события; разрыв виден по скачку `sequence`) и пропущенные capture-записи,
  которые нельзя отобразить консистентно (например, смерть при
  `career_retention == 0` или вытесненной записи карьеры). Тихих потерь нет.

Тесты `vfx_events_tests` проверяют roundtrip `TickCapture → SimEventBatchV1`
для всех VFX-типов, `CellBorn`/`CellDied`, порядок `sequence`, схему v3,
неизменность state_hash/RNG/аудита/кадра и счётчик потерь; VIT-166 добавляет
проверку, что capture/события не меняют `snapshot_v2` (байты секций),
`state_root_v2` и `replay_log().snapshot()`.

## Ограничения вертикального среза

- Реализованы `MOVE`/`ROTATE`/`THRUST`, взаимный `ATTACH`/односторонний
  `DETACH` с созданием/обслуживанием связей и разрывом, `TRANSFER` по связи,
  `EMIT`/`RECEIVE` через поле `Signal`, `REPAIR`, `EXCHANGE`/`INTEGRATE` с
  HGT-записью в линии, а в ruleset 2 — `PUNCTURE`/`DIGEST`/`REINFORCE`,
  материальная экскреция `EMIT TOXINS` и дозовый урон поля `Toxins`
  (в legacy-правилах эти намерения по-прежнему отклоняются). `FlowField` не
  заполняется.
- Множественные сигнальные каналы (`SignalingConfig`) реализованы; в legacy
  конфигурации один физический канал `Signal`, а `EMIT TOXINS` в ruleset 2
  зарезервирован под экскрецию `X`. Множители оболочки/пигментов и геномная
  устойчивость к токсинам относятся к VIT-87/88/89 и здесь не добавлены.
- `INTEGRATE` переносит один ген донора без переноса/ремаппинга пула констант
  донора: ссылки `LOAD POOL[idx]` в перенесённом гене трактуются в пуле
  констант реципиента (выход за границы даёт безопасный VM-fault
  `InvalidAddress`). Совместимость/иммунитет/вирусы и вероятность HGT не
  реализованы; `locus` детерминированно задаёт ген донора и слот вставки.
- `MOVE`/`THRUST` используют 16-фиксированных направлений (без тригонометрии);
  ориентированное деление по курсу пока не подключено (`plan_division_spawn`
  получает `None`, как раньше).
- Кинетическая энергия и тепло физики не входят в энергетический аудит `U`.
- Пространство имён каналов метаболизма (0..=5) не совпадает с именами
  `vitagene-genome::Channel` для B/M/F/D (см. выше) — геномы используют
  числовые id; исправление в других крейтах вне владения этой задачи.
- Однопоточное исполнение (детерминированный порядок стабильных ID);
  параллельный бэкенд и распределённый планировщик — позже.
- `reproduce_genome` выбирает вид мутации равномерно; mutation profile/
  copy-fidelity/HGT — позже (VGEN v2); HGT-мутации в scheduler детерминированы
  без RNG (`locus`), но постоянный пользовательский профиль HGT не добавлен.
- Snapshot v2 и `.vgo`-сериализация реализованы в `snapshot_v2`; аддитивные
  расширения `WorldConfig` и `SchedulerState` (включая версию 8:
  `action_state` с фазой коммита, `next_tick`, `next_reservation_id`,
  счётчиками settle/release и активными резервами) сохраняют байты старых
  дефолтных снимков и восстанавливаются без replay. В VIT-87 добавлены
  аддитивные расширения версии 9: `PhenotypeMechanicsConfigV2`
  (`WorldConfigV2.phenotype`, только при не-default конфиге) и
  `SchedulerPhenotypeV2` (`SchedulerStateV2.phenotype`: счётчики стенки и
  `CellEnvelopeStateV2` для клеток с отличием от `(e=0, q_env=Q, false)`);
  при default конфиге и отсутствии стенки/счётчиков они не кодируются и
  байты/хеши legacy-снимков не меняются. Очереди
  `pending_metabolic`/`pending_attach`/`divide_requests`, `action_ordinal`,
  фазы конвертов и провенанс-поля входят в v2-секцию scheduling state;
  v1 `state_hash` не меняет семантику (реестр не добавлен в legacy-поток).
- Функциональная стенка (VIT-87, ADR-0013) исполняется в метаболической фазе
  10 Гц в каноническом порядке `CellId`: поддержание/деградация стенки →
  световой аккумулятор → существующие метаболические интенты (с множителем
  диффузии для `ABSORB` каналов `N/F/D/X`) → постройка стенки из свободного
  `M` и энергии; базовая поддержка и `sweep_unviable` сохраняют прежний
  порядок. Входящий урон проходит защиту стенки и списывается в
  `envelope_integrity_q16` до `damage_raw`/`membrane_integrity`; `REPAIR`
  сначала лечит стенку, затем клетку по существующей ставке `12u`/единицу.
  `Cell::preview_death_with_config`, `cell_matter_snapshot` и
  `BalanceAudit::matter_cells_raw` включают `M_env(e)` ровно один раз, поэтому
  рост/деградация/смерть закрывают `matter_residual_raw == 0` и
  `energy_residual_raw == 0`. Счётчики стенки (`envelope_build_energy_spent_raw`,
  `envelope_maint_paid_raw`, `envelope_maint_unpaid_ticks`,
  `envelope_thickness_degraded_q16`, `envelope_repair_energy_spent_raw`) входят
  в `state_hash`: доменный блок `0x50` (`vitagene-phenotype-v1`) добавляется
  только при не-default `PhenotypeMechanicsConfig`, непустом состоянии стенки
  или ненулевых счётчиках, поэтому миры без `PHN1`/default-конфиг сохраняют
  прежний `vitagene-sim-state-v2` байт-в-байт. Для будущего `StateRootHash v2`
  конфиг фенотипа, поля стенки клеток и счётчики стенки должны входить в
  логические коллекции/листья; производные `PhenotypeV1`/`VisualPhenotypeV1`
  и `M_env(e)` (вычисляемая из `envelope_q16`) в корень не входят.
- `LeaderboardPageV1`/`ScorecardV1` (VIT-140, ADR-0021) — производные
  read-only host-ответы v2.2 (protocol minor 2): агрегаты по committed-журналу
  карьеры, `FitnessMetricsV1` из `vitagene_analytics::fitness` (partial
  записи исключаются, complete living right-censored, lifespan только по
  complete dead), Pareto по двум настраиваемым осям, previews только для
  страницы через эфемерный кэш фенотипа; в `state_hash`/снапшоты/события не
  входят. Полная спецификация — в
  [docs/protocol/sim-protocol-v2-queries.md](../../../docs/protocol/sim-protocol-v2-queries.md)
  §5.10.
- Реестр резервов ограничен детерминированными ключами и не заменяет
  распределённый транспорт/`PlacementEpoch` (отложены ADR-0010);
  `source_gene_reference`/`source_instruction_address` остаются `None` до
  появления происхождения интентов в публичном API VM.

## Проверка

```sh
cargo test -p vitagene-scheduler
cargo clippy -p vitagene-scheduler --all-targets -- -D warnings
```

Тесты (58 + 1 `#[ignore]` длинный, включая 4 host-теста `SimHost`, 3 теста
действий, 10 тестов механик VIT-55, 6 тестов семантического LOD v0 и
регрессии VIT-76: дробная смерть `F->D` на тике 0, prom512 до тика 2200 с
закрытым аудитом на каждом тике и пиковыми счётчиками тика 2143, плюс
`#[ignore]` 4000-тиковый prom512 с детерминизмом `state_hash`):
`MOVE` (точный сдвиг/клэмп дистанции/цена), `ROTATE`+`THRUST` (курс/скорость/
heat), взаимный `ATTACH` (слоты/компоненты/цена), upkeep и разрыв при нехватке
энергии, `DETACH`, `TRANSFER` по связи и отказ без связи, `EMIT`/`RECEIVE`
через поле `Signal`, `REPAIR`, `EXCHANGE`/`INTEGRATE` (новый геном, HGT-запись
линии, детерминизм, отказ по дистанции контакта), очистка связей/слотов/
pending при смерти и валидация `MechanicsConfig`/`MorphogenesisConfig`; тик 0,
расписание и границы
1/2/3/6/60, детерминизм и различие seed, сохранение энергии VM без двойного
списания, первое деление G0 на тике 104 с аудитом на каждом тике для
одного и восьми основателей, мутация и линия, смерть от голода и явное убийство с
возвратом ресурсов, конфликт двух клеток за одну поле-ячейку, диффузия химии
на 20 Гц, roundtrip `SimFrameV1`, валидация конфига, `spawn_cell_at`, маппинг
сенсоров, хеш с pending-стеком; эталонные G1/G2: деление G1 при свете,
экономия энергии и выживание G1 в темноте дольше G0, тусклая ветка G1 без
реакций, набор энергии G2 на детрите и гибель без него; паттерны S1–S3:
точные значения градиента, пятен и светового цикла в выбранных
ячейках/тиках, детерминизм хеша, короткие прогоны с закрытым аудитом и
отклонение некорректных паттернов; LOD v0: явная лестница уровней,
`Unavailable`/`derived`, сортировка чанков, пагинация и валидация limit,
неизменность `state_hash`/счётчиков/RNG и совпадение с контрольным прогоном.

Спецификация: [docs/02-architecture.md](../../../docs/02-architecture.md),
[ADR-0002](../../../docs/adr/0002-headless-deterministic-simulation.md),
[ADR-0006](../../../docs/adr/0006-simulation-contract.md),
[ADR-0007](../../../docs/adr/0007-isa-v1-kept-and-semantics.md),
[ADR-0009](../../../docs/adr/0009-economy-v1.md),
[ADR-0010](../../../docs/adr/0010-distribution-ready-invariants.md),
[ADR-0020](../../../docs/adr/0020-100k-viewport-capture-and-gpu-field-compute.md),
[docs/persistence-spec.md](../../../docs/persistence-spec.md).

Модуль `viewport_capture` (VIT-101) — bounded/кооперативный захват
v1-совместимых `SimFrameV1` с явными лимитами клеток/связей/байт/работы,
типизированными ошибками/`FrameGap` и неблокирующей очередью; v1
`snapshot_frame`/golden/`state_hash` не меняются.

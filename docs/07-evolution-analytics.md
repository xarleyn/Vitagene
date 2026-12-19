# 07. Эволюция, история и аналитика

Vitagene должен не только симулировать эволюцию, но и делать её **наблюдаемой и
воспроизводимой**: от отдельной мутации до судьбы целой линии, от метрик популяции
до восстановления любого сохранённого состояния. Долговременное хранение и
checkpoint-ы описаны отдельно в [persistence-spec.md](persistence-spec.md).

## 7.1. Наследственность и граф происхождения

Каждое значимое изменение генома регистрируется как запись:

| Поле | Смысл |
| --- | --- |
| `genome_id` | Идентификатор нового генома (handle интернированного генома) |
| `genome_digest` | Хеш канонического представления (BLAKE3, 256 бит) |
| `parent_ids` | Родители по вертикальным рёбрам; HGT-фрагменты хранятся отдельными типизированными рёбрами DAG |
| `mutation_kind` | Тип мутации (point, substitution, insertion, deletion, duplication, inversion, translocation, regulatory, crossover, HGT-фрагмент, genome duplication, …). Вес (спектр) вида мутаций задаётся наследуемым mutator locus VGEN v2; crossover-hook имеет отдельный вес и при срабатывании пишется как `crossover` |
| `tick` | Тик возникновения |
| `cell_id` / `lineage_id` | Клетка и линия, где возникло изменение |
| `birth_depth` | Глубина по вертикальной линии: founder = 0; потомок = `max(depth вертикальных родителей) + 1`; **HGT не увеличивает глубину** |
| `fate` | Наблюдаемая судьба: закрепилась, вымерла, существует; потомки/популяция |

Из-за горизонтального переноса генов происхождение — не одно дерево, а **DAG**
(ориентированный ациклический граф) с типизированными рёбрами
(`VerticalMutation`, `Replication`, `Crossover`, `HGT`, `UserInjection`). Повторное
независимое возникновение одного и того же интернированного `GenomeId`
различается идентификатором события/вхождения (`LineageEventId`): каждая
вертикальная мутация, конвергенция и HGT-интеграция пишутся отдельным событием,
даже если `genome_id` уже известен; `birth_depth = max(depth вертикальных
родителей) + 1`, HGT-рёбра не вертикальны и глубину не увеличивают. Секция
`LineageStateV2` хранит повторные записи (`event_id`) и типизированные `edges`;
`state_hash` покрывает их additive-блоком `0x4c` только для таких новых путей.
Для просмотра в UI допускается агрегированное дерево/«река» видов, но источник
истины — DAG.

Наблюдаемость мутационного аппарата (VIT-111): `SimCounters` хранит счётчики
`mutation_kind_counts[9]`, `crossover_mutations` и
`fidelity_energy_spent_raw`. Они входят в additive snapshot v2 extension
(`SchedulerMutationV2`) и в `state_hash` для VGEN v2-миров; глобальный
`OffspringConfig.fidelity_cost_per_full_raw` сохраняется в extension v6
конфигурации. Все выборы мутаций используют один stateful `Pcg32`-поток
`STREAM_MUTATION`, который входит в RNG-состояние checkpoint/replay.

Конъюгация/crossover (VIT-112, ADR-0017): при `ConjugationConfig.enabled` и
`crossover_weight > 0` у обоих родителей `INTEGRATE` создаёт потомка с
`MutationKind::Crossover` и двумя `Crossover`-рёбрами; `birth_depth = max
вертикальных родителей + 1`. Счётчики `conjugation_crossovers` и
`conjugation_energy_spent_raw` (дополнительная стоимость crossover, помимо
`EXCHANGE`/`INTEGRATE`, списывается в `heat_raw` и проходит audit) входят в
additive `SchedulerConjugationV2` (extension v6) и блок `0x58` `state_hash`;
конфигурация — `ConjugationConfigV2` (extension v7 конфигурации). Без неё мировые хеши и снимки байт-идентичны legacy.

Эпигеном и дифференцировка (VIT-110, ADR-0019): режимы наследования
`Reset`/`Symmetric`/`Asymmetric`, ориентированное деление и доли резервов
задаются `DifferentiationConfig`; стоимость наследования меток попадает в
`heat_raw` и счётчики `epigenome_inheritance_events`,
`epigenome_inheritance_marks`, `epigenome_inheritance_energy_spent_raw`,
`oriented_divisions` (additive `SchedulerDifferentiationV2`, extension v7
scheduler; конфигурация — `DifferentiationConfigV2`, extension v8). В
`state_hash` эти поля входят доменным блоком `0x44` только при не-default
конфигурации/ненулевых счётчиках. Дифференцированное состояние клетки — маска
активных генов; для аналитики доступен детерминированный маркер
`DifferentiationMarker { gene_count, active_genes, mask_digest }`
(`vitagene_analytics::differentiation_marker`,
`Simulation::differentiation_state`), при не-default конфигурации его младшие
16 бит пишутся в `CellObservation.kind` как аналитический тег (не класс ткани).

Логический `StateRootHash` v2 (VIT-34, ADR-0022) включает полные записи линии
(`LineageEvent` по `event_id`, включая повторные `genome_id` и `Crossover`/
HGT-рёбра), `Genome`, `RngStream`, allocation-счётчики, эпигеном/полярность в
`VmState`/`Cell`, phenotype/envelope-поля и career-ledger; excluded остаются
только производная аналитика, replay/journal, layout (`chunk_size`) и
derived-маркеры. `age_ticks: u64` и `u128` global/scoped instruction counters
сохраняются additive scheduler extension v12, не меняя legacy golden-байты.

## 7.2. Поколения и демография

В асинхронном мире клеток нет единого «поколения мира». Используются:

- **глубина рождения** для каждой линии/клетки (только вертикальные рёбра);
- популяционная метрика поколения — по умолчанию **медиана глубины рождения
  живых клеток** (может уменьшаться при вымирании старых линий; у пустой
  популяции медианы нет); для чётного `n` точное значение хранится в удвоенных
  единицах `generation_x2: u64 = lower + upper`, чтобы не терять точность и не
  упираться в насыщение Q16.16;
- `p95` и `max` глубины, распределение по линиям, скорость размножения.

Именно эти метрики используются триггерами checkpoint-ов (по умолчанию каждые
**100** шагов медианной глубины; интервал настраиваемый). Состояние детектора
хранит `next_generation_threshold` и `highest_threshold_emitted`, чтобы смена
шага/перезагрузка не открывали старые пороги повторно. Детали политики
триггеров — в [persistence-spec.md](persistence-spec.md), раздел 6.

## 7.3. Что такое «вид» в Vitagene

Вид — **аналитическая категория**, а не класс в движке и не жёсткая сущность
симуляции. Кластеризация выполняется по совокупности:

- генетическая дистанция (сходство/различие геномов, включая длину и структуру генов);
- морфологические признаки (размер организма, число клеток, связи, форма);
- поведенческие признаки (статистика действий, сигналов, пищевые стратегии).

Границы видов настраиваемы и могут пересматриваться; при HGT и ретикулярной
эволюции «вид» — удобная метка для UI/аналитики, а не онтологическая истина.
Важно: никакие правила кластеризации не влияют на симуляцию и отбор.

## 7.4. Метрики

Обязательные метрики (собираются на 1 Гц и по событиям):

| Группа | Метрики |
| --- | --- |
| Популяция | Число клеток, организмов (компонент связности), колоний; плотность по чанкам |
| Разнообразие | Число уникальных геномов, генетическое разнообразие, число кластеров/видов, вымершие линии |
| Геном | Средняя/медианная длина генома, число генов, доля некодирующих участков, стоимость экспрессии |
| Энергетика | Средняя энергия клетки, эффективность метаболизма, производство/потребление, баланс массы/энергии |
| Жизненный цикл | Продолжительность жизни, возрастная структура, смертность, апоптоз, деление |
| Сложность | Размер организма, число специализаций, число связей, разнообразие активных генов |
| Поведение | Частота действий по типам, эффективность поиска пищи, сигнальная активность |
| Экология | Биомасса, O₂/CO₂, nutrients, токсины, скорость разложения, трофические уровни |
| История | Checkpoint-ы, milestone-события, fork-и, вымершие виды в архиве |

**Суммы полей.** В последней выборке симуляции `PopulationMetrics.field_totals_raw`
хранит сумму по всем ячейкам каждого поля в `i64` с 16 дробными битами.
Для получения числа квантов вещества сумму делят на 65 536.
Совместимое представление `field_totals` и ответ `GetAnalytics` используют
`AnalyticsFieldTotalV1` с 32-битным значением. Каналы, сумма которых
выходит за пределы `i32`, в этом представлении отсутствуют. Отсутствие
поля означает «недоступно», а настоящий ноль передаётся явно. Для более
старых строк временного ряда суммы полей не сохраняются.

Метрики — производные данные: они не должны влиять на симуляцию (кроме явно
задокументированных детекторов milestone-событий, состояние которых сохраняется в
checkpoint-е, чтобы не дублировать события после reload).

Целевые формулы v1 (tuning defaults, не влияют на физику):

- разнообразие: `H = -Σ p_i log2 p_i`, `G_eff = 2^H`, Gini-Simpson
  `D_S = 1 - Σ p_i²`, где `p_i` — доля клеток с геномом `i`;
- сложность организма: `μ = E_b - V + 1`, `C = log2(1 + V) + log2(1 + μ) + log2(U)`
  (`V` — клетки, `E_b` — активные связи, `U` — число специализаций);
- энергоэффективность `η = E_useful / (E_external + E_chemical_consumed)`, `null`
  при нулевом знаменателе;
- скорость размножения `R = births / (Σ population_t / 60)`;
- продолжительность жизни `L = (death_tick - birth_tick) / 60`; живые клетки —
  цензурированные наблюдения.

Реализация этих формул в `vitagene-analytics` (модуль `derived` и поля
`shannon_entropy` / `effective_genomes` в `PopulationMetrics`) — целочисленная
и Q16.16 с фиксированным округлением; детали аппроксимаций, границ насыщения
и цензурирования описаны в
[`crates/vitagene-analytics/README.md`](../crates/vitagene-analytics/README.md).

Scorecards лидерборда (модуль `fitness`, ADR-0021) считаются по
`CellCareerSummary` / `CareerCounters` теми же целочисленными и Q16.16
средствами, без составного балла с весами и без выдуманных нулей:

- полная запись начинается с рождения (`observed_from == birth_tick`);
  частичные записи исключаются из метрик и из завершённой продолжительности
  жизни (их число отдаётся отдельно `ScorecardV1.partial`);
- завершённая продолжительность жизни (`lifespan_ticks`, `seconds_q16`)
  считается только по полным записям с наблюдённой смертью; живая клетка
  right-censored, её возраст показывается отдельно (`career_age_ticks`) и не
  смешивается с продолжительностью жизни;
- `efficiency_q16 = useful_raw / (external_raw + chemical_raw)` (η);
  `matter_efficiency_q16 = built_raw / converted_raw`;
  `energy_per_child_raw = spent_raw() / offspring`,
  `matter_per_child_raw = converted_raw / offspring`;
  `energy_rate_q16 = (useful_raw + prey_energy_raw) / observed_seconds`,
  `matter_rate_q16 = built_raw / observed_seconds`,
  `reproduction_q16 = offspring / observed_seconds`,
  `innovation_q16 = (mutations + hgt_integrations) / observed_seconds`;
  `foraging_q16 = (useful_raw + prey_energy_raw) /
  (external_raw + chemical_raw + spent_raw())`;
  `defense_q16 = mitigated_raw / (mitigated_raw + damage_taken_raw)`;
  `absorption_success_q16`, `attack_success_q16`, `repair_success_q16`,
  `transfer_success_q16` — успехи / попытки соответствующей категории;
- групповые значения — отношение сумм по всем полным записям (не среднее
  отношений), с `Option`/`None` при нулевом знаменателе, нулевом наблюдённом
  времени или отсутствии нужных наблюдений; положительный знаменатель и
  нулевой числитель дают честный `0`;
- скорости энергии и вещества в исходных единицах за секунду используют все
  64 бита существующих полей с 16 дробными разрядами (беззнаковый Q48.16).
  При ранжировании и расчёте фронта по этим осям планировщик сравнивает
  исходные отношения сумм к числу тиков до округления и насыщения. Частота
  общая для снимка. Сохранённые ранее ограниченные значения необратимы.
- остальные Q16.16-отношения обрезаются к нулю и насыщаются на `Fx::MAX`, raw-значения —
  на `u64::MAX`, групповые суммы — в `u128`;
- фронт Парето двумерный по двум настраиваемым осям
  (`ParetoAxes { x, y }`, по умолчанию `Efficiency` × `Reproduction`), обе
  оси максимизируются, равные точки остаются на фронте, а `None` не
  трактуется как ноль; фронт строится сортировкой за `O(n log n)`
  детерминированно. Anti-Goodhart: долгоживущая неактивная клетка не получает
  высокую Efficiency/Reproduction, а спам попыток действий не повышает
  success-ratio.

Детали формул, границ насыщения и API (`metrics_for_career`,
`metrics_for_group`, `pareto_flags*`) — в `crates/vitagene-analytics/README.md`
и модуле `fitness`.

Наблюдаемые профили метрик для рейтингов/политик отбора (цензурирование,
`partial`/`evicted`, единицы и Парето-фронт без композитного балла) описаны в
[research/selection-experiments.md](research/selection-experiments.md); они не
влияют на симуляцию и не являются fitness-функцией ядра.

Детекторы milestone-ов (целевое поведение; текущая реализация в
`vitagene-analytics` упрощена до сверки):

- **Population crash:** замер раз в 60 тиков; окно — 60 предыдущих замеров;
  baseline — медиана окна; требуется полное окно и `baseline >= 20`;
  срабатывание `P_now <= 0.2 * baseline`; cooldown 3600 тиков; после срабатывания
  сохраняется baseline, повторное взведение — только после cooldown, роста
  популяции до `>= 0.5 * saved_baseline` и 10 подряд замеров выше порога;
- **Extinction:** `previous > 0 && current == 0`, одно событие на эпизод;
  пустой мир на tick 0 события не даёт; при совпадении с crash в одном тике
  события коалесцируются в один `MilestoneEvent` с двумя причинами;
- **New lineage (цель v1):** дистанция `D >= 0.35` до ближайшего подтверждённого
  предкового представителя, ≥8 живых потомков-кандидатов, устойчивость ≥600
  тиков, ≥2 успешных вертикальных передачи нового признака;
- **Multicellular:** см. [05-multicellularity-and-intelligence.md](05-multicellularity-and-intelligence.md)
  и [12-big-research-decisions.md](12-big-research-decisions.md) (двухуровневые
  достижения Stable Multicellularity / Reproducing Multicellular Lineage).

Для v1 сохраняются integer/Q16.16 значения; всё, что влияет на детекторы,
хранится в checkpoint-е (`DetectorState`), а полные временные ряды — в
Parquet/аналитике.

### 7.4.1. История рейтингов, экспорт и Hall of Fame (VIT-143)

Наблюдательные снимки рейтинга — канонический JSON-артефакт
`LeaderboardSnapshotV1` (`vitagene_protocol::leaderboard_archive`,
`vitagene.leaderboard-snapshot` v1) с BLAKE3 digest и версиями
ruleset/ISA/snapshot schema/palette/phenotype/fitness/protocol minor. Он
хранит `world_id`/`branch_id`/`tick`/`state_hash`/`SnapshotRefV1`, query
filters/sort/top-N, top-N строк с `career_ref` и scorecard-агрегатами, а также
явные `partial`/right-censored/evicted/truncated счётчики. Снимок не входит в
`state_hash`, `ManifestV1`, `ObjectKind`, `.vgo`/`.vgs` и не расходует RNG;
хранится только в sidecar v2/research artifact store
(`vitagene-persistence::LeaderboardArchive`, см.
[persistence-spec.md](persistence-spec.md)).

Чистые функции `vitagene_analytics::leaderboard_archive`:
`build_leaderboard_snapshot` повторяет семантику фильтров/групп/сортировки/
Парето host-запроса v2.2; `export_leaderboard` отдаёт детерминированные
JSON/CSV/Markdown с units/raw/derived, явными `Unavailable: <reason>` и
censored/partial-пометками (отсутствующие значения — `null`/пометка, не ноль;
CSV экранирует запятые/кавычки/переводы строк). `compare_snapshots` возвращает
`Comparable` только при совпадающих версиях ruleset/ISA/snapshot/palette/
phenotype/fitness/protocol minor, query-дескрипторе и `base_hz`, иначе явный
`Incomparable { reasons }` без тихого diff; разные миры/ветки/seed-прогоны с
одинаковыми версиями сравнимы (полный `ruleset_hash` конфига включает seed и
остаётся провенансом). `build_hall_of_fame` строит доски best-by-category по
`RankingMetric` с `Unavailable` для неопределённых категорий и эволюцией по
тикам и поколениям (`max_depth`), детерминированно дедуплицируя одинаковые
digest-ы.

CLI: `vitagene-headless --leaderboard-out FILE ...` генерирует снимок из
финального состояния прогона; `vitagene-headless leaderboard
import|export|verify|list|pin|hall-of-fame|compare` архивирует/проверяет/
экспортирует снимки. Pinned-артефакты переживают prune и давление квоты;
unpinned expired удаляются с возвратом квоты. Подмена blob-а/JSON/digest
отклоняется типизированными ошибками. Тесты — `tests/leaderboard.rs` в
`vitagene-protocol`, `vitagene-analytics`, `vitagene-persistence` и
`apps/headless`.

## 7.5. Визуализация

- **Графики популяций и метрик** во вкладке Timeline: население, виды,
  разнообразие, энергия, длина генома; наведение/выбор интервала, переход к тику.
- **Дерево/граф эволюции:** узлы — геномы/виды/линии, рёбра — наследование и HGT;
  подсветка вымерших, закреплённых и «живых» ветвей; фильтры по времени.
- **Карточка вида:** численность, ареал, геном-консенсус, поведенческие признаки,
  первое появление, тренд.
- **Архив вымерших видов:** сохранённые геномы и метаданные; можно изучить,
  восстановить в лабораторном мире или экспортировать (явное действие игрока).
- **Сравнение геномов:** diff инструкций/генов, происхождение, стоимость.

## 7.6. Снапшоты, checkpoint-ы и replay

Три взаимодополняющих механизма:

1. **Checkpoint (снапшот состояния)** — полное логическое состояние мира на
   границе коммита; самодостаточен, не требует проигрывания от генезиса.
   Хранится в CAS как манифест + immutable `.vgo` объекты (см.
   [persistence-spec.md](persistence-spec.md)).
2. **Replay** — журнал внешних детерминированных входов (команды, правки среды,
   seed, конфиг, версии). Дополняет checkpoint-ы, но не заменяет их.
3. **Аналитика** — Parquet/Arrow агрегаты и временные ряды; переживают pruning
   тяжёлых состояний, если сохранены отдельно.

Ветвление: загрузка старого checkpoint-а для просмотра не меняет историю;
продолжение симуляции с него по умолчанию создаёт новую ветку, разделяющую
неизменяемые объекты CAS с родительской (copy-on-write на уровне объектов).
Слияние миров в MVP не поддерживается.

## 7.7. Эксперименты и пакетные прогоны

CLI (`vitagene-headless`) умеет:

- запускать сценарий с `--seed`, `--ticks`, конфигом и сохранять checkpoint-ы;
- перечислять/восстанавливать/форкать checkpoint-ы, экспортировать/импортировать
  `.vgs`, проверять целостность, запускать GC (dry-run/apply);
- проводить пакетные серии (разные seed-ы, параметры среды, directed evolution) и
  складывать метрики в Parquet;
- сравнивать несколько миров (Multiverse): метрики, геномы, устойчивость.

Точные CLI-команды persistence — в [persistence-spec.md](persistence-spec.md),
раздел 12; команды появятся на этапах 1–9 дорожной карты.

## 7.8. Связь с крейтами

| Крейт | Ответственность |
| --- | --- |
| `vitagene-lineage` | DAG происхождения, записи мутаций, демография линий |
| `vitagene-analytics` | Метрики, временные ряды, Parquet-агрегаты |
| `vitagene-persistence` | CAS, манифесты, checkpoint-ы, ветки, retention, GC, `.vgs` |
| `vitagene-replay` | Журнал входов, совместимость и проверка replay |
| `vitagene-protocol` | DTO истории/метаданных и версии схем |

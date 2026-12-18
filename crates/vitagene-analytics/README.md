# vitagene-analytics

**Слой:** L5 · **Статус:** реализовано (foundation + target detectors + derived metrics, 38 тестов)

Метрики и исторические агрегаты.

## Ответственность

- `PopulationMetrics` / `MetricRow` / `MetricsTimeSeries`: популяция, Genome
  diversity (`unique_genomes`, `diversity` = уникальные геномы / клетки),
  Gini-Simpson `1 - Σ(c_i²)/N²` в Q16.16 (`gini_simpson`), Shannon
  `H = -Σ p_i log2 p_i` в битах (`shannon_entropy`) и эффективное число
  геномов `G_eff = 2^H` (`effective_genomes`) в Q16.16, медиана глубины
  рождения в `Fx` и точная `median_birth_depth_x2: Option<u64>`, p95/max,
  энергия, возраст, размеры организмов, канонические суммы полей.
- Производные формулы из `docs/07` §7.4 (модуль `derived`, чистые функции,
  не влияют на симуляцию):
  - `shannon_entropy_bits(&[u64]) -> Option<Fx>` — Shannon H по счетам типов;
  - `effective_type_count(Fx) -> Fx` — `G_eff = 2^H`;
  - `organism_complexity(cells, active_bonds, specializations)` —
    `μ = max(0, E_b - V + 1)`,
    `C = log2(1 + V) + log2(1 + μ) + log2(U)`, возвращает `OrganismComplexity`
    с разложением (`cells`, `active_bonds`, `cycle_rank`, `specializations`,
    `complexity`);
  - `energy_efficiency(useful, external, chemical_consumed) -> Option<Fx>` —
    `η = E_useful / (E_external + E_chemical_consumed)`;
  - `reproduction_rate(births, population_tick_sum) -> Option<Fx>` —
    `R = births / (Σ population_t / 60)`;
  - `LifespanObservation` / `lifespan_stats(&[LifespanObservation])` —
    `L = (death_tick - birth_tick) / 60` в секундах с явным разделением
    умерших (uncensored) и живых (right-censored) наблюдений.
- Milestone-детекторы (`MilestoneDetector`, `DetectorState`):
  - **Generation:** пороги по умолчанию каждые 100 шагов медианы глубины
    рождения; состояние хранит `next_generation_threshold`,
    `highest_threshold_emitted` (и per-lineage аналоги), high-water;
    сравнение порогов идёт по точной `median_x2`.
  - **Population crash:** замер раз в `sample_interval_ticks` (60 тиков),
    окно `crash_window_samples` (60 замеров), baseline — floor медианы
    предыдущих замеров, требуется полное окно и `baseline >= 20`, триггер
    `P_now <= 0.2 * baseline` (равенство срабатывает), cooldown 3600 тиков,
    сохранение baseline и повторное взведение после cooldown + 10 подряд
    замеров `>= 50%` сохранённого baseline. Всё состояние в
    `CrashDetectorState`.
  - **Extinction:** `previous > 0 && current == 0`, одно событие на эпизод,
    повторное взведение при возврате жизни; пустой мир на tick 0 события не
    даёт; совпадение с crash в одном тике коалесцируется в один
    `MilestoneEvent` с двумя причинами.
  - **New lineage:** `distance >= 0.35` (Fx), `living_descendants >= 8`,
    `vertical_transmissions >= 2`, устойчивость `>= 600` тиков, линия ещё не
    эмитировалась; состояние сохраняет streak/emitted-набор.
  - **Multicellular:** connected, размер и устойчивость + воспроизводство.
- Аналитическая кластеризация «видов» по генетической дистанции, морфологии и
  поведению (эвристика, не правило симуляции).

## Формулы, фиксированная арифметика и округление

Все значения хранятся в Q16.16 (`Fx`) и считаются детерминированно, без
`f32`/`f64` в метриках и авторитетном состоянии.

- **Shannon H и G_eff.** Вход — целые счётчики геномов по клеткам. Внутри
  `log2` целого считается целочисленным repeated squaring с 40 дробными
  битами (Q40), взвешенная сумма делится с округлением к ближайшему и один раз
  округляется half-away-from-zero до Q16.16. Точность ограничена шагом Q16.16
  (`2^-16 ≈ 1.53e-5` бит); пустая популяция/нулевая сумма → `None`. Сумма
  счётчиков насыщается на `u64::MAX` (для реальных популяций недостижимо).
  `G_eff = 2^H` считается через двоичные квадратные корни в Q40 и округляется
  до Q16.16; `H <= 0` → `1.0`, `H >= 15` насыщается в `Fx::MAX`
  (`2^15 = 32768` уже не помещается в Q16.16).
- **Сложность организма C.** `μ = max(0, E_b - V + 1)`: для согласованного
  связного графа `E_b >= V - 1`, а при несогласованных/устаревших данных
  цикломатическое число прижимается к 0, чтобы не брать логарифм от
  неположительного числа. `V == 0` или `U == 0` → `None`. Три логарифма
  суммируются в Q40 и один раз округляются до Q16.16. `cycle_rank` в
  результате ограничен `u32::MAX`.
- **Энергоэффективность η.** Знаменатель суммируется в `i128` до деления,
  чтобы не насыщаться раньше времени. `E_external + E_chemical_consumed <= 0`
  → `None`; отношение обрезается к нулю к Q16.16 и насыщается диапазоном `Fx`.
- **Скорость размножения R.** `population_tick_sum` — интеграл численности по
  тикам (`Σ population_t` в клетко-тиках); деление на `BASE_TICK_HZ = 60`
  переводит его в клетко-секунды, поэтому `R` — рождения на клетку в секунду.
  Нулевой интеграл → `None`; положительный интеграл и ноль рождений → `0`.
  Отношение обрезается к нулю к Q16.16 и насыщается диапазоном `Fx`.
- **Продолжительность жизни L.** `duration_ticks = end_tick - birth_tick`
  (насыщающее вычитание: `end_tick < birth_tick` даёт 0 вместо паники),
  `duration_seconds = duration_ticks / 60` в Q16.16. `LifespanStats`:
  - `deaths` / `censored` — число умерших и живых (right-censored) записей;
  - `mean_death_seconds` — среднее только по умершим (полная
    продолжительность); `None`, если смертей нет;
  - `mean_observed_seconds` — среднее по всем наблюдениям, включая
    цензурированные (смещено вниз, помечено явно);
  - `max_observed_ticks` и `censored_fraction = censored / observed`.
  Оценка кривой выживаемости (Kaplan-Meier) в v1 не реализована.

## Границы

- Производные данные: не влияют на симуляцию и отбор.
- Lossy-сводки — только отдельные объекты аналитики, не авторитетное состояние.
- Не владеет историей происхождения (это `vitagene-lineage`) и checkpoint-ами
  (это `vitagene-persistence`).
- Протокольные DTO `DetectorState` и Parquet/Arrow-выгрузки — вне этого
  крейта (отдельные слои).
- Формулы C, η, R, L принимают агрегаты/наблюдения отдельными аргументами:
  `CellObservation` их не содержит, поэтому они не встроены в
  `PopulationMetrics` и не требуют изменений протокольных DTO или
  планировщика.

Спецификация: [docs/07-evolution-analytics.md](../../docs/07-evolution-analytics.md).

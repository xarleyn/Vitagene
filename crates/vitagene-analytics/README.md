# vitagene-analytics

**Слой:** L5 · **Статус:** реализовано (foundation + target detectors, 25 тестов)

Метрики и исторические агрегаты.

## Ответственность

- `PopulationMetrics` / `MetricRow` / `MetricsTimeSeries`: популяция, Genome
  diversity (`unique_genomes`, `diversity` = уникальные геномы / клетки),
  Gini-Simpson `1 - Σ(c_i²)/N²` в Q16.16 (`gini_simpson`), медиана глубины
  рождения в `Fx` и точная `median_birth_depth_x2: Option<u64>`, p95/max,
  энергия, возраст, размеры организмов, канонические суммы полей.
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

## Границы

- Производные данные: не влияют на симуляцию и отбор.
- Lossy-сводки — только отдельные объекты аналитики, не авторитетное состояние.
- Не владеет историей происхождения (это `vitagene-lineage`) и checkpoint-ами
  (это `vitagene-persistence`).
- Протокольные DTO `DetectorState` и Parquet/Arrow-выгрузки — вне этого
  крейта (отдельные слои).

Спецификация: [docs/07-evolution-analytics.md](../../docs/07-evolution-analytics.md).

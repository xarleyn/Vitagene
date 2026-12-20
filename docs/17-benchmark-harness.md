# 17. Измерение производительности ядра (VIT-75, VIT-30)

- [Замеры 20 декабря 2026 года](../benchmarks/baseline-2026-12-20/REPORT.md)
  охватывают 300 тиков после прогрева, три мира с мутациями, сравнение
  четырёх планов исполнения и запись полных снимков на диск.
- [Исходные замеры 19 декабря](../benchmarks/REPORT.md) сохраняют короткое
  окно E10K в 60 тиков для сравнения с первым выпуском стенда.
- **Связанные документы:**
  [benchmark-plan-10k-100k-1m.md](research/benchmark-plan-10k-100k-1m.md) (VIT-64,
  схема `vitagene.bench-report` v1),
  [benchmarks/REPORT.md](../benchmarks/REPORT.md),
  [benchmarks/README.md](../benchmarks/README.md),
  [crates/vitagene-bench/README.md](../crates/vitagene-bench/README.md),
  [02-architecture.md](02-architecture.md), [08-roadmap-and-quality.md](08-roadmap-and-quality.md).

## Что добавлено

Новый крейт `crates/vitagene-bench` (подхватывается workspace `crates/*`;
корневой `Cargo.toml` не менялся):

1. **Criterion-цели** (`harness = false`, `criterion = "=0.8.2"` в
   dev-dependencies):
   - `scheduler` — тик P1K/P10K (`Simulation::step`), прогон на 30 тиков,
     [массовая гибель клеток](#массовая-гибель-клеток);
   - `genevm` — `GeneVm::run_tick` для `g0_phototroph`/`Idle;HALT` и
     `step_instruction`;
   - `state_hash` — `Simulation::state_hash()` на 1k/10k после 10 тиков;
   - `persistence` — CAS `put_raw`/`get_payload`/dedup (64 KiB) и
     `WorldRepository::commit_snapshot`/`load_checkpoint` на
     `WorldSnapshot::fixture_v1()`;
   - `gpu_readback` (опционально, `--features gpu`) — `OffscreenRenderer` на
     1080p/1440p, skip без адаптера.
2. **End-to-end CLI `vitagene-bench`** (`run`/`suite`/`list`) — JSON по схеме
   `vitagene.bench-report` v1 с фиксированным порядком полей, `BTreeMap` вместо
   `HashMap`, per-tick latency (nearest-rank p50/p95/p99/max), throughput,
   `SimCounters`-дельты измеряемого окна, отдельный замер `state_hash`,
   RSS/peak через OS API, окружение (CPU/ядра/RAM/GPU/ОС/питание/rustc/lock),
   `git_commit` и команда в `artifacts.notes`.
3. **Воспроизводимость и детерминизм:**
   - `suite` запускает каждый повтор отдельным процессом;
   - CI95 медианы — детерминированный percentile bootstrap (SplitMix64,
     2000 ресемплов);
   - `BenchReport::deterministic_json()` — проекция `schema/benchmark_id/status/
     invalid_reason/engine/config(без repeat_index)/checks`; suite проверяет её
     побайтовую идентичность между повторами и помечает точку `invalid` при
     расхождении или `audit_balanced=false`.
4. **Baseline 2026-12-19** (commit `7beb82b`, AMD эталонном ПК / GPU /
   Windows 11 Pro / rustc 1.100.1, release): сырые JSON и Criterion-лог в
   `benchmarks/REPORT.md`, сводка — `benchmarks/REPORT.md`.
   Ключевые медианы: P1K 718.98 ticks/s (CI 715.23–720.17), P10K 61.68 ticks/s
   (CI 59.11–64.12), E10K 9.37 ticks/s (CI 8.82–9.71; короткий срез 60 тиков
   через первое деление 10 000→20 000, один тик деления ~4.9 с).

## Как читать результаты

- `run` и `suite` принимают `--workers 1`, `2`, `4` и `8`. При нескольких
  исполнителях GeneVM работает группами клеток, затем планировщик объединяет
  результаты в порядке идентификаторов. Время серий сравнивают при одинаковом
  числе исполнителей, на одном ПК и при одинаковом профиле мира.
- В E10K на сетке 448×448 расстояние между основателями составляет 4 единицы
  мира, частота мутаций — 250 000 на миллион. По умолчанию после 60 тиков
  прогрева измеряются ещё 60. Для проверки скорости при заполнении мира
  укажите `--ticks 300 --warmup-ticks 60 --seeds 42,43,44 --repeats 5`
  в `suite`. Поле `status=ok` подтверждает корректность серии. Достижение
  целевой скорости проверяется отдельно.
- Сборка с `--features phase-timings` заполняет `metrics.phases_ms` и
  подробности в `artifacts.notes`. Каждая фаза имеет собственную выборку
  по вызовам, пропущенные фазы не дают нулей. GeneVM включает восприятие.
  Время измеряет стенд. Основную скорость фиксируют с таймерами фаз,
  отключёнными по умолчанию.
- В обычной серии `metrics.state`, `metrics.persistence`, `golden_match`,
  `dto_byte_equal` и `checkpoint_byte_equal` не заполняются. Отдельный
  пример `baseline_10k` измеряет полный путь записи и восстановления v2.
  Длительные тесты `evolving_workers` и `evolving_restore` проверяют
  эталонные хеши, секции снимков и продолжение симуляции. Поля
  `ruleset_hash` и `render` в отчётах CPU остаются пустыми.
- Формат отчёта/схемы меняется только через `schema_version` и заметку в
  `benchmarks/README.md`; канонические форматы сохранений и `state_hash` v1 не
  затрагиваются.

## VIT-101: bounded capture benchmark (100k synthetic)

Отдельный бинарь harness (схема `vitagene.bench-report` v1 не меняется):

```sh
cargo run --release -p vitagene-bench --example viewport_capture_100k -- --samples 30
```

Он строит детерминированный 100k пассивный мир (704×704, `Idle; HALT`, seed 42),
измеряет bounded capture (`vitagene_scheduler::viewport_capture`) с явными
лимитами (8 MiB / 1 000 000 единиц работы), проверяет 100k memory cap,
кооперативные слайсы, очередь cap 2 и переполнения (`cell_limit`/`byte_limit`/
`work_budget` → typed error/`FrameGap`, без паники). Результат на эталонной
машине (rustc 1.100.1, release, два прогона по
30 samples): capture CPU p50 3 930–5 233 мкс, p95 4 527–6 151 мкс, max
4 547–6 193 мкс (порог p95 ≤ 8 333 мкс выполнен), учитываемая память
5 200 000 байт ≤ 8 388 608, RSS peak 186.8–187.3 МиБ.
Подробности, ADR/протокол и пробелы 100k persistence churn — в
[scalability-100k-1m-path.md](research/scalability-100k-1m-path.md),
[ADR-0020](adr/0020-100k-viewport-capture-and-gpu-field-compute.md),
[sim-protocol-v2-viewport.md](protocol/sim-protocol-v2-viewport.md). Это не
замер 1M.

## Массовая гибель клеток

Группа Criterion `scheduler_mass_death` замеряет один вызов
`Simulation::step` на профилях P1K и P10K. В обоих мирах используются
штатные основатели и расположение клеток. Начальная энергия каждой клетки
на одну минимальную единицу ниже стоимости обслуживания. В первом тике
погибают все 1 000 или 10 000 клеток. Это сценарий изолированных клеток.
Стоимость разделения крупных колоний он не измеряет.

Перед замером контрольный запуск проверяет число смертей, отсутствие живых
клеток и физических тел, баланс вещества и энергии. В журнал выводятся
`state_hash` до и после тика. Создание мира, проверка, хеширование и
освобождение памяти мира вынесены за границы измеряемого вызова.

Для сравнения двух ревизий нужен один и тот же файл
`crates/vitagene-bench/benches/scheduler.rs`, общий каталог результатов
Criterion и одинаковые параметры сборки. На исходной ревизии запустите

```sh
cargo bench --locked -p vitagene-bench --bench scheduler -- scheduler_mass_death --save-baseline before-death
```

На новой ревизии запустите

```sh
cargo bench --locked -p vitagene-bench --bench scheduler -- scheduler_mass_death --baseline before-death
```

Сравнивайте длительность тика и число обработанных клеток в секунду только
при совпадении обоих хешей на каждой паре профилей.

### Замер 20 декабря 2026 года (VIT-207)

Rust 1.100.1, профиль `bench`, по 10 выборок
Criterion. За основу взят `6cf827e` с файлом измерения из `c17cac6`.
Второй запуск выполнен в том же каталоге с изменениями движка из `c17cac6`.
Время в таблице — центральная оценка Criterion и границы интервала в мс.

| Профиль | До, мс | После, мс | Отношение оценок |
|---|---:|---:|---:|
| P1K | 1,2273 (1,1782–1,2609) | 0,5194 (0,4805–0,5592) | 2,36× |
| P10K | 77,490 (72,282–83,501) | 7,5551 (7,4421–7,6688) | 10,26× |

Хеши обоих запусков совпали побайтно. Для воспроизведения приведены
полные значения до и после шага.

```text
P1K  d210100c6d66ad2675dd08c7e9c491fb3c72e482673ccdb36db9ca243cf08b02 -> 5bf4137a07498ea9e87148812378d57a4c1360043533971d9c2a2d671d750175
P10K 91cca9cf662d2031cd81ddcdba7137bf551b3944231d9c2768fac3d0e4829374 -> 5099911c763d9aa26e9b80f3428d637951cdf1f83772a9036f8d4d4776c681a9
```

Этот выигрыш относится к одному тику массовой гибели. Для обычного роста
популяции, колоний со связями и скорости отрисовки нужны отдельные замеры.

### Массовая гибель от атак, 20 декабря 2026 года (VIT-207)

В группе `scheduler_contact_death` каждая пара состоит из нападающей клетки
и цели. Пары разнесены в пространстве. Первый удар `PUNCTURE` приходится на
тик 2, второй убивает цель на тике 4. В замер входит только четвёртый тик
с одним исполнителем. Подготовка мира, хеширование и освобождение памяти
происходят за рамками замера. Проверяются число ударов и смертей, количество
уцелевших клеток и тел, баланс вещества и энергии.

Для обоих запусков использован срез `6b40f5d` с файлом измерения из
`2e2abd0`. Второй запуск включает изменения в `actions.rs` и `lifecycle.rs`
из `2e2abd0`. Платформа и профиль те же, по 10 выборок Criterion.
В таблице приведены центральные оценки с интервалами. Последний столбец —
отношение центральных оценок длительности.

| Профиль | Погибло изначальных клеток | До, мс | После, мс | Отношение |
|---|---:|---:|---:|---:|
| P1K | 500 из 1 000 | 2,9336 (2,7056–3,1195) | 2,1128 (2,0440–2,2157) | 1,39× |
| P10K | 5 000 из 10 000 | 140,17 (133,46–147,70) | 29,227 (28,131–30,246) | 4,80× |

Для повторения запустите первую команду на исходной версии, вторую на
исправленной. Сохраните общий каталог результатов Criterion.

```sh
cargo bench --locked -p vitagene-bench --bench scheduler -- scheduler_contact_death --save-baseline contact-6b40f5d
cargo bench --locked -p vitagene-bench --bench scheduler -- scheduler_contact_death --baseline contact-6b40f5d
```

Хеши обоих запусков на входе и на выходе совпали.

```text
P1K  cf73ceb63306f074d4e2e1626ac67dfeaa464e82d8cda7f9814234fd991376af -> 204ecdb3d64df1116de4fe9232fb86838e54399f518c6ad0d6db575b1dbe1e6a
P10K 69091a8e95c0712d9403b88e52ac000dc30e792782014132487f7abe69881474 -> 9c9d2d2c995fa09adf00ddfe703e1398f10961bdfe7407c6964a8158d1a9f462
```

Для плотных скоплений и серий, где смерти чередуются с разрывами связей
`DETACH`, нужны отдельные измерения.

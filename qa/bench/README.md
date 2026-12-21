# vitagene-bench

**Назначение:** воспроизводимый Criterion-набор и end-to-end runner для
`vitagene.bench-report` v1 по плану
[`docs/research/benchmark-plan-10k-100k-1m.md`](../../docs/research/benchmark-plan-10k-100k-1m.md)
(VIT-64/VIT-75). Крейт только измеряет: он не меняет семантику симуляции, RNG,
`state_hash`, форматы или DTO.

## Состав

- `src/config.rs` — замороженные профили (`P1K`, `P10K`, `E10K`), правило
  auto-мира `--bench` (шаг ~2.2 wu, округление до 16) и именованные константы.
- `src/runner.rs` — один end-to-end прогон `Simulation`: warmup, измеряемое
  окно с per-tick latency, `state_hash` отдельно после окна, RSS/peak working
  set, сборка JSON-отчёта.
- `src/report.rs` — типы схемы `vitagene.bench-report` v1 (фиксированный порядок
  полей, `BTreeMap`), детерминированная проекция
  `BenchReport::deterministic_json()`, UTC `run_id`.
- `src/env.rs` — сбор окружения (CPU/ядра/RAM/GPU/драйвер/ОС/схема питания на
  Windows через CIM/PowerShell; Linux — `/proc` + `/etc/os-release`),
  `rustc --version`, профиль Cargo, версия `wgpu` из `Cargo.lock`, digest
  `Cargo.lock`, `git rev-parse HEAD`.
- `src/memory.rs` — `GetProcessMemoryInfo` (Windows) / `/proc/self/status`
  (Linux): steady working set и kernel peak.
- `src/stats.rs` — nearest-rank перцентили, mean/sample std/CV,
  детерминированный percentile bootstrap медианы (SplitMix64, 2000 ресемплов).
- `src/suite.rs` — драйвер серии: по одному дочернему процессу на повтор,
  агрегат `*-aggregate.json`, проверка совпадения детерминированной проекции.
- `benches/` — Criterion-цели (`harness = false`):
  - `scheduler.rs` — passive P1K/P10K тик-пропускная способность;
  - `genevm.rs` — `GeneVm::run_tick`/`step_instruction` на G0 и `Idle;HALT`;
  - `state_hash.rs` — стоимость `Simulation::state_hash()` на 1k/10k;
  - `persistence.rs` — CAS `put_raw`/`get_payload`/dedup на 64 KiB и
    `WorldRepository` commit/load на `WorldSnapshot::fixture_v1()`;
  - `gpu_readback.rs` — опционально (`--features gpu`), `OffscreenRenderer`
    render+readback 1080p/1440p, graceful skip без адаптера.

## CLI

```sh
vitagene-bench list
vitagene-bench run --benchmark-id P10K [--seed 42] [--ticks 300] [--warmup-ticks 60]
                   [--repeat-index 1] [--workers 1] [--notes TEXT] [--out report.json]
                   [--deterministic-out det.json] [--environment-json env.json]
vitagene-bench suite --out-dir DIR [--benchmarks P1K,P10K,E10K] [--seeds 42]
                     [--repeats 5] [--ticks N] [--warmup-ticks N] [--workers 1]
                     [--notes TEXT]
```

`--workers` принимает `1`, `2`, `4` или `8`. При `workers>1` VM-фаза идёт
батчами по 64 клетки на scoped OS-потоках (`std::thread::scope`) с
каноническим слиянием по `CellId`; рантайм-план не входит в `state_hash`,
`SimConfig`, checkpoint или replay. Отчёт пишет фактические `workers`,
`parallel_backend` и `checks.determinism.workers_hashes` для своего плана.
`run` без `--out` печатает JSON в stdout; с `--out` пишет файл. `suite` пишет
`<ID>-seed<seed>-w<workers>-r<n>.json` и
`<ID>-seed<seed>-w<workers>-aggregate.json`, а также передаёт дочерним
процессам единожды снятое окружение через
`VITAGENE_BENCH_ENVIRONMENT_JSON` (чтобы не опрашивать PowerShell 5N раз).

## Профили

| ID | Scale | Profile | Мир | Genome | Мутации | Ticks (warmup / measured) |
| --- | ---: | --- | --- | --- | --- | --- |
| `P1K` | 1 000 | passive | 80×80 auto, spacing 2.2 wu, energy 4096u | `Idle; HALT` (1 инстр.) | off | 60 / 300 |
| `P10K` | 10 000 | passive | 224×224 auto, spacing 2.2 wu, energy 4096u | `Idle; HALT` (1 инстр.) | off | 60 / 300 |
| `E10K` | 10 000 | evolving | 448×448 явный, spacing 4.0 wu, Light=1.0, Nutrients=24q/field cell | `g0_phototroph.asm` (7 инстр.) | on, 250 000 ppm | 60 / 60 |

`E10K` — короткий throughput-срез через первое деление (10 000→20 000,
`births=10 000`, `mutations=2 261` в измеряемом окне), а не биологический
прогон. Мир 448×448 со spacing 4.0 выбран потому, что на 224×224/spacing 2.2
деления отклоняются `NoSpace` и популяция не растёт. Расширенное окно
`--ticks 300 --warmup-ticks 60` также измерялось в VIT-57 (см. ниже): оно
упирается в повторные `NoSpace`-попытки деления ~19k `ReadyToDivide` клеток и
пока не проходит порог 60 тик/с, поэтому не объявляется полным gate.

## Семантика JSON-отчёта

- Поля верхнего уровня и вложенных объектов — строго по §7.2 плана; `null`
  используется там, где метрика неприменима/недоступна, причина — в
  `artifacts.notes`.
- `config.ticks` равен измеряемому окну (`measured_ticks`), warmup отдельно.
- `checks.births/deaths/mutations/vm_instructions` и `live_cells_start/end/mean`
  — по измеряемому окну после warmup (mean — по post-step сэмплам).
- `metrics.throughput` — вокруг `Simulation::step()` в измеряемом окне;
  `state_hash` вызывается 5 раз после окна (`metrics.hash`), hex-форматирование
  в тайминг не входит.
- `metrics.phases_ms` — `null`: scheduler не экспортирует per-phase таймеры.
- `metrics.state` — `null`/`{}`: snapshot DTO-пайплайн в harness не подключён.
- `metrics.persistence` и `render` — `null` для симуляционных прогонов.
- `statistics.raw_runs` в агрегате содержит все повторы (`run_index`, `wall_secs`,
  `ticks_per_sec`, latency, checks, `report_file`).
- Детерминированная проекция (`deterministic_json`) включает `schema`,
  `schema_version`, `benchmark_id`, `status`, `invalid_reason`, `engine`,
  `config` (с нормализованным `repeat_index=0`), `checks`; исключает `run_id`,
  окружение, тайминги, статистику и `artifacts`. Suite помечает точку `invalid`,
  если проекции повторов различаются.
- `run_single` помечает отчёт `invalid` при `audit_balanced=false`.

## Criterion

```sh
cargo bench -p vitagene-bench
# только конкретная цель
cargo bench -p vitagene-bench --bench state_hash
# опциональный GPU readback (WGPU_BACKEND: vulkan или dx12)
WGPU_BACKEND=dx12 cargo bench -p vitagene-bench --features gpu --bench gpu_readback
```

Параметры (`sample_size`, `measurement_time`) заданы в самих bench-файлах
(3–5 с, 10–100 сэмплов), чтобы не висеть в CI; тяжёлые P10K/P1M конфигурации в
Criterion не добавлялись. Criterion не заменяет end-to-end: он не измеряет RSS
процесса, capture pause и полный тик с эволюцией.

## Проверки

```sh
cargo fmt -p vitagene-bench -- --check
cargo test -p vitagene-bench
cargo clippy -p vitagene-bench --all-targets -- -D warnings
cargo build --release -p vitagene-bench
cargo check -p vitagene-bench --features gpu --benches
```

## VIT-57: 10k evolving gate (2026-12-19)

Сборка release, Rust 1.100.1. Обе версии измеряли на одном компьютере,
один seed 42, один и тот же `E10K` (448×448, 10k G0-фототрофов, мутации
250 000 ppm, warmup 60 + measured 60), 5 независимых процессов на точку;
«до» — чистый HEAD-архив `81b82cb` без правок VIT-57.

| Метрика (E10K, workers=1) | До (HEAD-архив) | После (VIT-57) |
| --- | ---: | ---: |
| ticks/s, медиана 5 прогонов | 8.61 (7.60–8.89) | **106.28** (94.71–107.88) |
| p50 / p95 / p99 / max тика, мс | 27.0 / 107.2 / 5908.6 / 5908.6 | 6.16 / 30.95 / 34.02 / 34.02 |
| state_hash (tick 120) | `9fbbffca…05444` | `9fbbffca…05444` (совпадает) |
| пик RSS, МиБ | 79.7 | 71.0 |

`P10K` (warmup 60 + measured 300): 61.34 → **208.78** ticks/s, state_hash
`33f7ddb6…74aba` совпадает. `E10K` workers 2/4/8 (по одному прогону):
103.87 / 101.02 / 113.23 ticks/s, state_hash побайтово тот же. Расширенное
окно `E10K --ticks 300 --warmup-ticks 60` (workers=1): **~50 ticks/s**
(p50 8.65 мс, p95 46.6 мс) из-за ~19k повторных `NoSpace`-попыток деления на
каждый evolution-тик; это оставшееся ограничение, не gate.

Команды воспроизведения:

```sh
cargo build --release -p vitagene-bench
target/release/vitagene-bench run --benchmark-id E10K --seed 42 \
  --ticks 60 --warmup-ticks 60 --workers 1 --out e10k.json
target/release/vitagene-bench run --benchmark-id E10K --seed 42 \
  --ticks 60 --warmup-ticks 60 --workers 8 --out e10k-w8.json
target/release/vitagene-bench run --benchmark-id P10K --seed 42 \
  --ticks 300 --warmup-ticks 60 --workers 1 --out p10k.json
```

## Ограничения

- [Первая серия](../benchmarks/REPORT.md) фиксирует состояние до VIT-57.
  текущий backend поддерживает `workers=1/2/4/8` (параллельна только
  chunked VM-фаза; физика/метаболизм/эволюция пока последовательны).
- Плотные SoA-арены для `CellStore`/`vm_states` не внедрялись: оптимизации
  VIT-57 включают batch-VM со скалярным отчётом и переиспользованием буферов,
  парную физику с плотными CSR-бакетами, коарс-индекс для radius-запросов,
  без-аллокационный compact metabolism, пространственно-ускорённое
  планирование делений и детерминированную параллельную VM-фазу.
- `golden_match`, `dto_byte_equal`, `checkpoint_byte_equal` — `null`: golden
  реестр и DTO/checkpoint сравнение не входят в VIT-75.
- `ruleset_hash` — `null`: публичного поля с правилами мира в scheduler нет;
  идентичность сборки фиксируется `engine_build`, `isa_version`,
  `state_hash_algorithm`, `cargo_lock_blake3` и `git_commit` в notes.
- Per-phase таймеры, capture pause/очередь сохранений, реальные snapshot-размеры
  и GPU-матрица остаются за VIT-23/VIT-28; расширенный 300-тиковый evolving
  gate упирается в повторные `NoSpace`-деления (см. выше).
- `serde_json` без feature `float_roundtrip` может округлять тайминговые `f64`
  на 1 ULP при повторном чтении отчёта; детерминированные поля целочисленные
  или хеши и не затрагиваются.

## VIT-101: bounded viewport capture 100k

Отдельный бинарь (схема `vitagene.bench-report` v1 не меняется):

```sh
cargo run --release -p vitagene-bench --example viewport_capture_100k -- --samples 30
```

Строит 100 000 пассивных клеток (704×704, `Idle; HALT`, seed 42), измеряет
bounded capture с лимитами 8 MiB / 1 000 000 единиц работы, проверяет memory
cap (5 200 000 байт учитываемой памяти), кооперативные слайсы (13 слайсов по
8 192), очередь cap 2, переполнения `cell_limit`/`byte_limit`/`work_budget` →
typed error/`FrameGap` без паники. В сборке Rust
1.100.1 release (два прогона по 30 samples): p50 3 930–5 233 мкс, p95
4 527–6 151 мкс, max 4 547–6 193 мкс при явном пороге p95 ≤ 8 333 мкс.
Детали:
[docs/research/scalability-100k-1m-path.md](../../docs/research/scalability-100k-1m-path.md).

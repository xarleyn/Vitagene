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
                   [--repeat-index 1] [--notes TEXT] [--out report.json]
                   [--deterministic-out det.json] [--environment-json env.json]
vitagene-bench suite --out-dir DIR [--benchmarks P1K,P10K,E10K] [--seeds 42]
                     [--repeats 5] [--ticks N] [--warmup-ticks N] [--notes TEXT]
```

`--workers` принимает только `1`: параллельный бэкенд не реализован
(VIT-57/VIT-32), отчёт честно пишет `workers=1`, `parallel_backend=false`.
`run` без `--out` печатает JSON в stdout; с `--out` пишет файл. `suite` пишет
`<ID>-seed<seed>-w1-r<n>.json` и `<ID>-seed<seed>-w1-aggregate.json`, а также
передаёт дочерним процессам единожды снятое окружение через
`VITAGENE_BENCH_ENVIRONMENT_JSON` (чтобы не опрашивать PowerShell 5N раз).

## Профили

| ID | Scale | Profile | Мир | Genome | Мутации | Ticks (warmup / measured) |
| --- | ---: | --- | --- | --- | --- | --- |
| `P1K` | 1 000 | passive | 80×80 auto, spacing 2.2 wu, energy 4096u | `Idle; HALT` (1 инстр.) | off | 60 / 300 |
| `P10K` | 10 000 | passive | 224×224 auto, spacing 2.2 wu, energy 4096u | `Idle; HALT` (1 инстр.) | off | 60 / 300 |
| `E10K` | 10 000 | evolving | 448×448 явный, spacing 4.0 wu, Light=1.0, Nutrients=24q/field cell | `g0_phototroph.asm` (7 инстр.) | on, 250 000 ppm | 60 / 60 |

`E10K` — короткий throughput-срез через первое деление (10 000→20 000,
`births=10 000`, `mutations=2 261` в измеряемом окне), а не биологический
прогон; полный 300-тиковый gate §6.1 остаётся за VIT-57. Мир 448×448 со
spacing 4.0 выбран потому, что на 224×224/spacing 2.2 деления отклоняются
`NoSpace` и популяция не растёт.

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

## Ограничения

- Baseline фиксирует однопоточное состояние до VIT-57 (dense SoA/batch GeneVM/
  Rayon); `workers=2/4/8` отклоняется.
- `golden_match`, `dto_byte_equal`, `checkpoint_byte_equal` — `null`: golden
  реестр и DTO/checkpoint сравнение не входят в VIT-75.
- `ruleset_hash` — `null`: публичного поля с правилами мира в scheduler нет;
  идентичность сборки фиксируется `engine_build`, `isa_version`,
  `state_hash_algorithm`, `cargo_lock_blake3` и `git_commit` в notes.
- Per-phase таймеры, capture pause/очередь сохранений, реальные snapshot-размеры
  и GPU-матрица появятся вместе с VIT-57/VIT-23/VIT-28.
- `serde_json` без feature `float_roundtrip` может округлять тайминговые `f64`
  на 1 ULP при повторном чтении отчёта; детерминированные поля целочисленные
  или хеши и не затрагиваются.

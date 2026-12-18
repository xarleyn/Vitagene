# vitagene-headless

**Приложение:** headless CLI · **Статус:** реализовано (вертикальный срез этапа 1)

Полноценный клиент ядра без UI и GPU-рендеринга: запускает детерминированную
симуляцию `vitagene-scheduler` из командной строки, печатает сводки, финальный
аудит сохранения, счётчики и канонический хеш состояния, поддерживает
JSON-сценарии и режим замера пропускной способности (`--bench`). Не зависит от
`gpui` и `apps/desktop`.

## CLI

```text
vitagene-headless [OPTIONS]
  --seed <u64>            мастер-seed RNG (по умолчанию 42)
  --ticks <u64>           число базовых тиков (по умолчанию 120; bench — 30)
  --cells <u32>           стартовые клетки (по умолчанию 8; bench — 1000)
  --width <u32>           ширина сетки полей мира (обычно 32; bench — авто)
  --height <u32>          высота сетки полей мира (обычно 32; bench — авто)
  --max-cells <u32>       лимит живых клеток (обычно 4096; bench — 2*cells+16)
  --genome <path>         ассемблер основателя (по умолчанию
                          genomes/reference/g0_phototroph.asm)
  --scenario <json>       JSON-сценарий поверх SimConfig::default()
                          (явные CLI-аргументы перекрывают сценарий)
  --summary-every <n>     печатать summary каждые n тиков; 0 — отключить (60)
  --report-json <path|->  записать канонический Run Manifest JSON в файл (или stdout при `-`)
  --no-timing             не включать недетерминированный блок `runtime` в манифест
  --bench                 режим бенчмарка (пассивный HALT-геном, 4096u клетки)
  --help, -h              справка
  --version, -V           версия
```

Код возврата: `0` при успехе; `2` при ошибке аргументов; `1` при ошибке
чтения/сборки/симуляции или нарушении аудита сохранения.

## Примеры

Из корня репозитория:

```sh

# Быстрый прогон G0-фототрофа: 8 клеток, к тику 100 каждая делится -> 16 клеток
cargo run -p vitagene-headless -- --seed 42 --ticks 100 --cells 8

# Детерминизм: одинаковые аргументы -> одинаковый state_hash
cargo run -q -p vitagene-headless -- --seed 42 --ticks 100 --cells 8

# Сценарий Genesis (JSON) и сценарий голодания в темноте (8 смертей, аудит закрыт)
cargo run -q -p vitagene-headless -- --scenario scenarios/genesis_phototroph.json
cargo run -q -p vitagene-headless -- --scenario scenarios/dark_starvation.json

# Свой геном / мир
cargo run -q -p vitagene-headless -- --genome genomes/reference/g0_phototroph.asm \
  --seed 7 --ticks 60 --cells 4 --width 24 --height 24 --summary-every 20

# Замер пропускной способности (release обязателен для честных чисел)
cargo build --release -p vitagene-headless
./target/release/vitagene-headless --bench --cells 1000 --ticks 30
./target/release/vitagene-headless --bench --cells 10000 --ticks 30
```

## Формат вывода

- Строка заголовка: `scenario=... seed=... ticks=... cells=... genome=...
  genome_instructions=... world=WxH cell_size_q16=... max_cells=...
  summary_every=...`.
- Периодические `summary: tick=... live_cells=... births=... deaths=...
  free_energy_raw=... matter_total_raw=... heat_raw=...
  external_energy_input_raw=... matter_residual_raw=...
  energy_residual_raw=... balanced=true|false` (если `--summary-every > 0`).
- Финальные строки: `final: ...`, `audit: ...`, `metrics: ...`,
  `counters: ...`, `replay: ...`, `state_hash: <64 hex>`.
- `--bench` печатает `bench_config: ...` и
  `bench: elapsed_ms=... ticks_per_sec=... ns_per_tick=... live_cells=...
  births=... deaths=... balanced=... hash=...` (время измеряется только вокруг
  шагов симуляции; `state_hash` считается после замера; числа с плавающей
  точкой используются только в отчёте о времени, не в состоянии мира).

## Режим `--bench`

- Геном: встроенный `GENE Idle; HALT; END` (1 инструкция, 2u VM-стоимости за
  30 Гц тик + 1u поддержки за базовый тик = 120u/с).
- Стартовая энергия клеток: `4096u` (максимум ёмкости), чтобы пассивная
  популяция не умирала в окне замера; мутации/деление не участвуют.
- Мир автоматически подбирается под число клеток: шаг решётки ~2.2 wu
  (`spacing_raw = 144179`), ширина/высота = `ceil(extent/65536)` с округлением
  вверх до 16 (1k клеток → мир 80×80, 10k → 224×224); `max_cells = 2*cells+16`.
- Сценарий/геном в `--bench` не используются; можно перекрыть `--seed`,
  `--width`, `--height`, `--max-cells`, `--ticks`.

### Измеренный baseline (release)

Замер `--bench` с seed 42, 300 тиков; `elapsed` — только шаги симуляции
(`state_hash` считается после замера); peak working set — опрос
`WorkingSet64` процесса во время прогона (шаг 20 мс).

| Клеток | Мир | Тиков | `elapsed_ms` | `ticks_per_sec` | `ns_per_tick` | Peak WS |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1 000 | 80×80 | 300 | 453.38 | 661.69 | 1 511 280 | 6.5 MiB |
| 10 000 | 224×224 | 300 | 4 817.52 | 62.27 | 16 058 403 | 23.9 MiB |

Контрольный 30-тиковый прогон: 1k — 41.60 мс (721.20 ticks/s), 10k — 466.21 мс
(64.35 ticks/s). Это пассивная нагрузка (геном `Idle`/`HALT`, 1 инструкция,
без рождений/смертей/мутаций и связей) на одном потоке. 10k пассивных клеток
идут примерно на 4% быстрее реального времени 60 Гц (16.06 мс/тик против
бюджета 16.67 мс); полноценный 10k-сценарий с делениями и активными VM
пока не измерялся и не заявляется как пройденный gate. Основные ограничители
масштабирования: однопоточный обход `BTreeMap` клеток/VM-состояний, аллокации
`GeneVm::run_tick` на каждую клетку-тик и `BTreeMap`-бакеты в физике.

## Run Manifest (`--report-json`)

Флаг `--report-json <path|->` пишет канонический JSON-манифест прогона (при
`-` JSON допечатывается в stdout после обычных строк вывода). Схема:
`schema = "vitagene.run-manifest"`, `schema_version = 1`. Поля идут в
фиксированном порядке сериализации (без HashMap):

- `engine`: имя/версия CLI, `isa_version = 1`, `genome_format_version = 1`,
  `protocol_schema_version = 1`, `sim_protocol = "sim-protocol-v1"`,
  `state_hash_algorithm = "blake3-256"`, алгоритм/версия RNG;
- `scenario`: имя, путь (если есть), описание, `seeds_planned`,
  `summary_every`;
- `seed`, `ticks`;
- `world`: геометрия/границы/лимиты, `light` (равномерный/градиент/цикл),
  `nutrients` (равномерные/пятна), токсины/температура/локальные `F`/`D`,
  скорости диффузии/распада по каналам, cadence и mutation;
- `genomes`: ссылка основателя (`role`, `path`, `source_blake3` по тексту
  `.asm`, `canonical_blake3` по каноническим VGEN-байтам в store, число
  инструкций и генов);
- `final_summary`, `audit`, `counters`, `replay` (сводка журнала и курсор,
  `next_seq`), `state_hash`;
- `runtime` (`elapsed_ms`) — единственное недетерминированное поле; при
  `--no-timing` оно отсутствует, поэтому весь файл побайтово воспроизводим.
  Без `--no-timing` детерминированная часть (всё, кроме `runtime`) также
  побайтово/семантически совпадает на повторных запусках.

Манифест пишется только после успешной проверки `balanced`; ошибка записи
(например, несуществующий каталог) возвращает ненулевой код выхода.
`--report-json` не поддерживается вместе с `--bench`.

```sh
cargo run -q -p vitagene-headless -- --scenario scenarios/genesis_phototroph.json \
  --report-json out/genesis.json --no-timing
```

## Тесты

`cargo test -p vitagene-headless` — юнит-тесты парсинга аргументов, сценария
JSON (включая `light_gradient`/`light_cycle`/`nutrient_patches`), авто-размера
bench-мира, малого прогона и равенства суммарной массы S2 patchy/uniform
контроля, плюс интеграционные `tests/cli.rs` (запуск собранного бинарника):
побайтовый детерминизм вывода для `--seed 42 --ticks 100 --cells 8` (16 живых
клеток, 8 рождений, баланс 0/0), ненулевые коды ошибок, сценарии
`genesis_phototroph`/`dark_starvation`, короткие прогоны S1–S3, побайтовый
детерминизм `--report-json` (с `--no-timing` и сравнение детерминированной
части с `runtime`), совпадение `state_hash` манифеста со stdout, ошибка
плохого пути отчёта, `--report-json -`, малый `--bench`,
`--help`/`--version`.

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md)
(раздел 12), [docs/08-roadmap-and-quality.md](../../docs/08-roadmap-and-quality.md).

# vitagene-headless

**Приложение:** headless CLI · **Статус:** реализовано (вертикальный срез этапа 1)

Полноценный клиент ядра без UI и GPU-рендеринга: запускает детерминированную
симуляцию `vitagene-scheduler` из командной строки, печатает сводки, финальный
аудит сохранения, счётчики и канонический хеш состояния, поддерживает
JSON-сценарии и режим замера пропускной способности (`--bench`). Не зависит от
`gpui` и `apps/desktop`.

## Распределённые расчёты

- [Один живой мир на нескольких ПК](../../docs/23-network-genevm.md).
  Ведущий распределяет программы клеток по SSH, собирает намерения и
  сохраняет полный мир в `.vgs`. Для проверки достаточно двух процессов
  на одном ПК.
- [Серии независимых миров](../../docs/21-research-grid.md) и
  [сравнение ветвей](../../docs/22-evolution-tree.md) доступны через
  `grid --help` в обычной сборке.
- [Виртуальные узлы](../../docs/24-virtual-cluster.md) позволяют воспроизвести
  задержки и отказы без запуска других процессов.

```sh
cargo run --release --locked -p vitagene-headless --features network-cluster -- cluster run --worker local --worker local --ticks 120 --verify
```

## CLI

```text
vitagene-headless [OPTIONS]
  --seed <u64>            мастер-seed RNG (по умолчанию 42)
  --ticks <u64>           число базовых тиков (по умолчанию 120; bench — 30)
  --cells <u32>           стартовые клетки (по умолчанию 8; bench — 1000)
  --width <u32>           ширина сетки полей мира (обычно 32; bench — авто)
  --height <u32>          высота сетки полей мира (обычно 32; bench — авто)
  --max-cells <u32>       лимит живых клеток (обычно 4096; bench — 2*cells+16)
  --genome <path>         ассемблер основателя (по умолчанию встроенный G0,
                          genomes/reference/g0_phototroph.asm)
  --scenario <json>       JSON-сценарий поверх SimConfig::default()
                          (явные CLI-аргументы перекрывают сценарий;
                          относительный геном внутри сценария ищется от каталога сценария)
  --assets-dir <dir>      корень ассетов (genomes/, scenarios/); приоритет выше env
                          VITAGENE_ASSETS_DIR и каталогов рядом с exe/install root
  --summary-every <n>     печатать summary каждые n тиков; 0 — отключить (60)
  --report-json <path|->  записать канонический Run Manifest JSON в файл (или stdout при `-`)
  --lod-level <0..3>      семантический LOD JSON финального тика: 0 world,
                          1 chunks, 2 cells, 3 cell_detail (имена тоже принимаются)
  --lod-out <path|->      записать LOD JSON в файл (без флага или `-` — stdout)
  --lod-offset <u32>      offset страницы L2 cells (по умолчанию 0)
  --lod-limit <u32>       limit страницы L2 cells 1..=4096 (по умолчанию 256)
  --lod-cell <u64>        id клетки для L3 cell_detail (по умолчанию минимальный живой)
  --hash-checks <path>    записать периодические state-hash проверки прогона (JSON)
  --hash-every <ticks>    интервал проверок в тиках (по умолчанию 1000; нужен --hash-checks)
  --compare-hash-files <a.json> <b.json>
                          сравнить два файла hash-check и напечатать отчёт
  --compare-hash-format <json|text>
                          формат отчёта сравнения (по умолчанию json)
  --metrics-out <path>    записать канонический metrics-series v1 JSON
  --checkpoint-out <dir>  commit v2 snapshot checkpoint через persistence в каталог репозитория
  --export-profile <current|legacy-v11> профиль экспорта, по умолчанию current
  --replay-out <path>     записать канонический replay JSONL, импортируемый ReplayLog
  --artifacts-out <path>  записать BLAKE3/размеры/schema-версии и ссылки на
                          manifest/metrics/replay/hash-checks/checkpoint
  --bundle-out <path>     записать канонический experiment-bundle v1 JSON
  --pre-registration <path> необязательный pre-registration файл (хеш в bundle)
  --device-info <path>    необязательный device-info файл (хеш в bundle)
  --verify-artifacts <path> проверить хеши файлов и restore/state_hash checkpoint
  --verify-bundle <path>  проверить experiment bundle, файлы и checkpoint
  --verify-report <path>  путь machine-readable verify-report (по умолчанию
                          `<target>.verify.json`)
  --no-timing             исключить время из отчёта, фиксировать время новой точки на эпохе Unix
  --bench                 режим бенчмарка (пассивный HALT-геном, 4096u клетки)
  --help, -h              справка
  --version, -V           версия, commit и build info
```

Код возврата: `0` при успехе; `2` при ошибке аргументов; `1` при ошибке
чтения/сборки/симуляции или нарушении аудита сохранения.

## Ассеты, data dir и первый запуск (без зависимости от репозитория)

Бинарник не использует `CARGO_MANIFEST_DIR` и не требует репозитория в CWD.
Единый резолвер ассетов (общий модуль для headless и desktop) ищет genome/
scenario в таком порядке:

1. явный `--assets-dir <dir>` (CLI);
2. переменная окружения `VITAGENE_ASSETS_DIR` (алиас `VITAGENE_ASSETS`);
3. каталоги рядом с исполняемым файлом и корнем установки:
   `<exe-dir>`, `<exe-dir>/assets`, `<exe-dir>/..`, `<exe-dir>/../assets`,
   `<exe-dir>/../share/vitagene` (и `<root>/assets` для каждого корня);
4. каталог `assets/` в исходном проекте при запуске из корня или из `target/debug`
   и `target/release` (корень определяется по `Cargo.toml` и `rust-toolchain.toml`).
5. встроенные геномы G0/G1/G2 и весь набор
   `genomes/reference/*.asm`, а также базовые сценарии `scenarios/*.json`.

Явный `--genome`/`--scenario` с относительным путём сначала проверяется от
текущего CWD (как обычно в CLI), затем в корнях ассетов и встроенном наборе.
Относительные пути внутри JSON-сценария (`genome`, элементы `founder_roster`)
разрешаются от каталога файла сценария (например
`../genomes/reference/g0_phototroph.asm` из `<install>/scenarios/`). Если ассет
не найден, ошибка перечисляет все проверенные пути и доступные встроенные имена.

Data dir (для desktop `default_repository_dir` и офлайн-обслуживания
`vitagene-headless worlds ...`):

- Windows: `%LOCALAPPDATA%/Vitagene`;
- Linux: `$XDG_DATA_HOME/vitagene` или `~/.local/share/vitagene`;
- `VITAGENE_DATA_DIR` переопределяет корень данных целиком (тесты/инструменты);
- `--data-dir <dir>` в maintenance-командах задаёт каталог явно;
- временный каталог используется **только** при явном тестовом флаге
  `VITAGENE_ALLOW_TEMP_DATA_DIR=1` (или `VITAGENE_TEST_TEMP_DATA_DIR=1`);
  молчаливого fallback в temp в релизе нет;
- каталог репозитория создаётся и проверяется на записываемость, ошибка
  возвращается явно; macOS не поддерживается (Windows + Linux).

`--version` печатает строку вида
`vitagene-headless 0.1.0 (commit <12 hex>, release, x86_64-pc-windows-msvc)`:
semver-версия из workspace, короткий commit (из `VITAGENE_BUILD_COMMIT` /
`GITHUB_SHA` или `git rev-parse`), профиль сборки и target triple.
При переходе на новый коммит той же ветки Cargo обновляет номер сборки.
Для архива без истории Git ревизию можно задать через переменную окружения.
Если её нет, команда покажет `unknown`. Незакоммиченные правки в номере
ревизии не отражаются.

## Релизная упаковка и контрольные суммы

Workflow `.github/workflows/release.yml` запускается на тег `v*` и вручную
(`workflow_dispatch`). Матрица: `windows-latest` (`.zip`) и `ubuntu-latest`
(`.tar.gz`); macOS исключён. Скрипт `scripts/package-release.cs` собирает
архивы `vitagene-{headless,mcp,bench,desktop}-<version>-<os>-<arch>`, кладёт
внутрь бинарник, `genomes/reference/*.asm`, `scenarios/*.json`, `LICENSE`,
`CHANGELOG.md`, `README.md` (и `README-headless.md` для headless), пишет
`.sha256` рядом с каждым архивом и общий `SHA256SUMS-<os>-<arch>.txt`. В
tar.gz бинарник получает права на исполнение. Перед упаковкой проверяется
согласованность версий пакетов (`version.workspace = true`), наличие LICENSE/
CHANGELOG и записи `[<version>]` в `CHANGELOG.md`.

```sh
# локальная проверка упаковщика
dotnet run --file scripts/package-release.cs -- --self-test

# локальная сборка архивов из release-сборки
cargo build --release -p vitagene-headless -p vitagene-mcp -p vitagene-bench -p vitagene-desktop
dotnet run --file scripts/package-release.cs -- --bin-dir target/release --out-dir dist --os windows --arch x86_64
```

После распаковки архива команда `vitagene-headless --scenario genesis_phototroph.json`
работает из любого текущего каталога. Программа ищет данные рядом с
исполняемым файлом. Если бинарник скопирован один, без `genomes/` и
`scenarios/`, используются встроенные G0/G1/G2 и базовые сценарии.

Версии и история изменений — в корневом `CHANGELOG.md` (semver-политика:
MAJOR для несовместимых форматов/протокола/ISA/CLI, MINOR для обратно
совместимых возможностей, PATCH для исправлений; все пакеты workspace имеют
единую версию).

## Примеры

Из корня репозитория:

```sh

# Восемь основателей G0 делятся на тике 104. На тике 120 живы 16 клеток.
cargo run -p vitagene-headless -- --seed 42 --ticks 120 --cells 8

# Детерминизм: одинаковые аргументы -> одинаковый state_hash
cargo run -q -p vitagene-headless -- --seed 42 --ticks 120 --cells 8

# Сценарий Genesis (JSON) и сценарий голодания в темноте (8 смертей, аудит закрыт)
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/genesis_phototroph.json
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/dark_starvation.json

# Свой геном / мир
cargo run -q -p vitagene-headless -- --genome assets/genomes/reference/g0_phototroph.asm \
  --seed 7 --ticks 60 --cells 4 --width 24 --height 24 --summary-every 20

# Замер пропускной способности (release обязателен для честных чисел)
cargo build --release -p vitagene-headless
./target/release/vitagene-headless --bench --cells 1000 --ticks 30
./target/release/vitagene-headless --bench --cells 10000 --ticks 30

# Semantic LOD v0 (read-only JSON финального тика; stdout или --lod-out)
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/genesis_phototroph.json \
  --summary-every 0 --lod-level 0 --lod-out -
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/dark_starvation.json \
  --summary-every 0 --lod-level 2 --lod-limit 4 --lod-out dark_l2.json

# Hash-check файлы и сравнение (first_mismatching_check)
cargo run -q -p vitagene-headless -- --seed 42 --ticks 60 --cells 2 --summary-every 0 \
  --hash-checks checks-a.json --hash-every 10
cargo run -q -p vitagene-headless -- --seed 42 --ticks 60 --cells 2 --summary-every 0 \
  --hash-checks checks-b.json --hash-every 10
cargo run -q -p vitagene-headless -- --compare-hash-files checks-a.json checks-b.json
cargo run -q -p vitagene-headless -- --compare-hash-files checks-a.json tampered.json \
  --compare-hash-format text
```

## Как увидеть расход кислорода ночью

Пример запуска из корня проекта охватывает две смены дня и ночи в [Дышащей Лагуне](../../assets/scenarios/breathing_lagoon.json).

```sh
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/breathing_lagoon.json --ticks 600 --summary-every 60 --gas-region 24,28
```

Для правил 4 строка `gas: scope=world` даёт запасы O₂, CO₂ и детрита
на момент `to` и потоки за интервал `(from, to]`. Параметр
`--gas-region X,Y` добавляет такой же отчёт для квадрата 8×8,
содержащего ячейку с этими координатами от нуля. Квадраты отсчитываются
от начала карты. У границы последний квадрат может быть меньше.
Промежуток начинается заново каждые 60 тиков при стандартной частоте.
Частота печати не меняет его длину. При остановке внутри промежутка
видна уже прошедшая часть. Первая ночь приходится на тики 240–299,
а отчёт с границами 240 и 300 охватывает тики 241–300.

Единице мира соответствуют 65 536 единиц `*_raw`. `produced_raw` и `consumed_raw`
показывают производство и расход O₂, `*_inflow_raw` дают чистый приток
от соседей. `grazed_raw` показывает фактически съеденные F, B и M.
`returned_nutrients_raw` даёт возврат N в воду при переработке детрита
и окислении X на свету. В правилах 6 часть детрита, перешедшая в яд,
учитывается здесь только при последующем окислении в воде.
`toxins_raw` показывает остаток X в воде на конец интервала.
`detoxified_raw` даёт количество X, превращённое в N внутри клеток
за интервал, включая X, который клетка могла произвести сама.
В [Лазурной Бухте](../../assets/scenarios/filter_bay.json) можно сравнить
пятно с центром в ячейке 11,11 и весь мир.

```sh
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/filter_bay.json --ticks 300 --summary-every 60 --gas-region 11,11
```

`shortages` считает отказы из-за нехватки O₂. Последние участники
обозначены номерами клеток. После смешивания детрита в воде установить
конкретного донора уже нельзя.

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
  скорости диффузии/распада по каналам, cadence, mutation и опциональная
  `kin` (`relatedness_threshold_q16`, `mutation_probability_ppm`) — секция
  `world.kin` печатается только при не-дефолтной kin-конфигурации (дефолты
  `32768`/`5000`), поэтому манифесты дефолтных сценариев не меняются;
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
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/genesis_phototroph.json \
  --report-json out/genesis.json --no-timing
```

## Semantic LOD v0 (`--lod-level`)

Флаг `--lod-level <0..3>` (или имя `world`/`chunks`/`cells`/`cell_detail`)
печатает детерминированный JSON read-only отчёта `vitagene.semantic-lod`
(schema_version 1) для финального тика. `--lod-out <path>` пишет его в файл;
без `--lod-out` или с `-` JSON допечатывается в stdout после обычных строк.
Отчёт не меняет состояние мира, RNG и `state_hash`; в нём есть `read_only:
true`, `authoritative: false`, `tick`, `state_hash`, таблица `units` и явный
лестничный уровень:

- **L0 `world`** — `live_cells`, `births`, `deaths`, `genomes`, `lineage_nodes`,
  `bonds`, `free_energy_raw`, `matter_total_raw`, `heat_raw`,
  `external_energy_input_raw`, `matter_residual_raw`, `energy_residual_raw`,
  `balanced`, `bounds`; производные `mean_energy` (raw/u/E), `max_birth_depth`,
  `median_birth_depth_x2`, `organism_count`; `species_count` и прочие
  нетрекаемые поля — `Unavailable` с причиной.
- **L1 `chunks`** — все чанки сетки (`chunk_size`, `chunks_x/y`,
  `chunk_count`), отсортированные по `(chunk_x, chunk_y)`; на чанк:
  `cell_count`, производные `mean_energy`, `dominant_genome_digest_prefix`,
  `bounds`; пустой чанк отдаёт `Unavailable` (не нули).
- **L2 `cells`** — страница клеток по возрастанию `CellId`: `offset`, `limit`
  (`1..=4096`, по умолчанию 256), `total_cells`, `returned`, `has_more`,
  `next_offset`; на клетку: `cell_id`, `position_raw`, `radius_raw`,
  `energy_raw`, производные `energy_u`/`energy_e_q16`, `age_ticks`,
  `birth_depth`, `genome_digest_prefix`, `alive`.
- **L3 `cell_detail`** — одна клетка (`--lod-cell <id>` или минимальный живой
  `CellId`) с пулами, целостностью, повреждением, светом, `birth_tick`,
  `genome_id`, `lifecycle`, производным `organism_id` и списком честных
  `Unavailable` (`vm_state`, `sensors`, `action_resolution`, `lineage_history`,
  `species`, `energy_ledger`).

Производные/сконвертированные значения лежат в
`{"status":"available","value":...,"derived":true}`, отсутствующие —
в `{"status":"unavailable","reason":"..."}`. Единицы: энергия — raw Q16.16
(`1u = 256 raw`, `1E = 65536 raw`, `energy_e_q16` = raw в единицах E), материя
— raw q (`1q = 65536 raw`), позиции/радиусы — raw Q16.16. Геномы указываются
префиксом BLAKE3 digest (16 hex-символов). Golden-файлы L0–L3 для
`genesis_phototroph` и `dark_starvation` лежат в `apps/headless/tests/golden/`
и сверяются побайтово.

## Hash-check файлы и сравнение (`--hash-checks`, `--compare-hash-files`)

`--hash-checks <path>` записывает детерминированный JSON
`vitagene.hash-checks` (schema_version 1) с проверками
`Simulation::state_hash()` на положительных кратных `--hash-every <ticks>`
(по умолчанию 1000; тик 0 не является периодической проверкой, как в
`HashCheckCadence`). Поля: `interval_ticks`, `checks: [{tick, hash(hex64)}]`.
Манифест `--report-json` не меняется.

`--compare-hash-files <a.json> <b.json>` (формат `--compare-hash-format
json|text`, по умолчанию json) печатает отчёт
`vitagene.hash-check-comparison` и завершается кодом 0 при успешном
построении отчёта (совместимость — в поле `compatible`/`status`; ошибки
чтения/парсинга — ненулевой код). Сравнение выравнивает проверки по тику и
выводит:

- `expected_check_count`, `actual_check_count`, `compared_check_count`
  (общие тики, сравнённые через `compare_state_hashes`),
  `matching_check_count`, `hash_mismatch_count`,
  `missing_in_actual_count`/`missing_in_actual`,
  `extra_in_actual_count`/`extra_in_actual`;
- `first_mismatching_check`: `kind` (`hash_mismatch`/`missing_in_actual`/
  `extra_in_actual`), `tick`, `prior_matching_check_tick`,
  `interval_start_tick`, `interval_end_tick`, `expected_hash`, `actual_hash`;
- `positional_first_divergence` — результат существующего
  `find_first_divergence` (сравнение по позиции для справки);
- `compatible`, `status` (`compatible`/`incompatible`), `reasons` с кодами
  (`hash_mismatch`, `missing_checks_in_actual`, `extra_checks_in_actual`,
  `hash_check_interval_mismatch`, `no_checks_compared`, `all_checks_match`) и
  `honesty_caveat` (также печатается в text-формате).

**Важно:** `first_mismatching_check` — первая несовпавшая *выборка*, а **не
обязательно** первый тик расхождения. Равенство state hash — точечная проба
немонотонного предиката: расхождение может случиться между проверками, а
совпадение хешей после расхождения не доказывает реконвергенцию. Отчёт честно
ограничивает интервал `[prior_matching_check_tick, mismatch_tick]` и не
заявляет большего.

## Reproducibility pack (`--metrics-out`, `--checkpoint-out`, `--replay-out`, `--artifacts-out`, `--bundle-out`, `--verify-*`)

По умолчанию CLI использует `--export-profile current`. В заголовке JSONL,
манифесте прогона и описании артефактов сохраняется `genesis_binding_v1`.
Привязка учитывает содержимое первого генома, запись генезиса и настройки
мира. Другой геном в том же локальном слоте приводит к ошибке
`genesis_mismatch` до первого тика. Версия манифеста остаётся равной 1.

Для старого полного журнала параметру `--hash-checks` нужен существующий файл с
контрольным значением в проверяемом интервале. Без него команда `replay`
завершится с кодом ошибки `unverified_genesis`. При продолжении из одной
контрольной точки внешний журнал не обязателен.

Профиль `--export-profile legacy-v11` предназначен для обмена со старыми
версиями и побайтовой сверки выпущенных архивов. Он опускает привязку и
расширение v12 со счётчиками инструкций клеток. При экспорте контрольной
точки применяется прежний способ подсчёта расходов за жизнь клетки, который
исключает новые затраты на пигменты из `envelope_raw`. Баланс энергии мира
одинаков в обоих режимах. Уже записанные суммы после загрузки не меняются.
Профиль не отключает проверку входного журнала. Если большая родословная
требует [компактной записи](../../docs/adr/0050-compact-organism-history.md),
экспорт контрольной точки в старом профиле завершается с подсказкой
выбрать `--export-profile current` до создания хранилища.

- **`--metrics-out <path>`** — канонический JSON `vitagene.metrics-series` v1:
  `engine` (seed/ticks/state_hash), `sample_interval_ticks`, `units` (единицы
  для каждого поля), `samples` в строгом порядке возрастания `tick` и сырыми
  целочисленными/Q16.16 значениями (`*_raw`). Опциональные метрики при
  отсутствии живых клеток сериализуются как `null`, а причина указывается в
  `samples[i].unavailable[field]`; метрики, которых нет в scheduler
  (например, `chemical_potential_eta`, `chemotactic_index_ci`), перечислены в
  `unavailable_metrics` с причиной `Unavailable: ...`. Повторный запуск даёт
  побайтово тот же файл.
- **`--replay-out <path>`** — канонический JSONL
  `vitagene.replay-journal` v1: первая строка `header` (schema/version, лимиты
  сегментов, `cursor`, счётчики), далее по одной строке `record` на запись
  (`segment`: индекс sealed-сегмента или `null` для active, `seq`, `tick`,
  `phase`, `kind`, `other_tag`, `payload_hex`). Импортируется
  `vitagene_replay::import_replay_jsonl` в `ReplayLog` с сохранением сегментов,
  active-записей и курсора; `export_replay_jsonl` воспроизводит те же байты.
- **`--checkpoint-out <dir>`** — открывает/создаёт `WorldRepository` в `<dir>`
  (детерминированные `world_id`/`branch_id` headless), снимает
  `Simulation::to_snapshot_v2_complete` и коммитит v2 checkpoint (`commit_snapshot_v2`,
  pinned, branch `headless`). В отчётах фиксируются `checkpoint_id`,
  `snapshot_schema_version = 2`, `manifest_state_hash` и ожидаемый
  `state_hash` симуляции.
- **`--artifacts-out <path>`** — JSON `vitagene.run-artifacts` v1: `run`
  (seed/ticks/state_hash/replay counts), ссылки `manifest`, `metrics`, `replay`,
  `hash_checks`, `checkpoint` с `blake3`/`size_bytes`/`schema`/`schema_version`,
  отсортированный `files` и `unavailable` с причинами для отсутствующих
  опций. Пути записываются относительными к каталогу отчёта, если файлы лежат
  рядом/внутри него (это делает отчёт и bundle воспроизводимыми между
  каталогами). Если `--report-json` не задан, канонический манифест без
  `runtime` автоматически пишется в `<artifacts>.manifest.json`.
- **`--verify-artifacts <path>`** — проверяет schema, наличие/размер/BLAKE3
  каждого файла, импортирует replay JSONL в `ReplayLog`, валидирует
  metrics-series (порядок тиков, причины null), проверяет manifest
  `state_hash`/seed/ticks, затем открывает checkpoint-репозиторий, проверяет
  `verify_checkpoint` (health), загружает v2 snapshot, восстанавливает
  `Simulation::from_snapshot_v2` и сравнивает `state_hash_hex` и тик. Для
  текущего профиля дополнительно сверяет привязку к генезису и
  `StateRootHashV2` до восстановления и после него.
  Результат — machine-readable `vitagene.verify-report` v1 (stdout и файл
  `--verify-report` или `<target>.verify.json`); при любой ошибке — ненулевой
  код выхода и `status = "failed"` с кодами (`file_missing`,
  `file_hash_mismatch`, `checkpoint_unhealthy`, `state_hash_mismatch` и т.д.).
- **`--bundle-out <path>`** — канонический `vitagene.experiment-bundle` v1:
  `bundle_id` (BLAKE3 канонического тела без `bundle_id`), `run` (seed/ticks/
  state_hash), встроенный канонический manifest (без `runtime`) + его hash/
  файл, `scenario` (schema `vitagene.scenario` v1, path/description/source
  blake3/size или причина `Unavailable`), `config` (schema
  `vitagene.world-config-summary` v1, ruleset, world_id,
  `protocol_schema_version`, `snapshot_schema_version = 2`, `world`), `genomes`
  digests, `journal` (сводка + опциональный replay file ref), `hash_checks`
  (Present/Unavailable с причиной), `metrics` (Present/Unavailable + последний
  sample), `aggregates` (`final_summary`/`audit`/`counters` из manifest),
  `checkpoint`/`artifacts` refs, `pre_registration`/`device_info` (Provided с
  blake3/size/schema_version или Unavailable с причиной) и явный `unavailable`
  блок для несделанных частей (multi-seed CI, CAS research store).
  Кодирование детерминированное (pretty JSON с фиксированным порядком полей,
  сортированными ключами в `Value`, trailing newline).
- **`--verify-bundle <path>`** — пересчитывает `bundle_id`, проверяет
  встроенный manifest/агрегаты (`balanced`), scenario/config/genome digests,
  file refs (manifest/replay/hash-checks/metrics/artifacts) и их семантику,
  вложенный artifacts verify, checkpoint restore/state_hash, а также
  hash/size опциональных pre-registration/device-info документов. Пишет тот же
  `vitagene.verify-report` и возвращает ненулевой код при провале.
- **`--pre-registration`/`--device-info`** — только метаданные документа в
  bundle (путь/hash/size/опциональный `schema_version` из JSON); содержимое не
  встраивается.

```sh
cargo run -q -p vitagene-headless -- --seed 42 --ticks 120 --cells 8 \
  --summary-every 0 --no-timing --report-json out/manifest.json \
  --metrics-out out/metrics.json --replay-out out/replay.jsonl \
  --hash-checks out/hash_checks.json --hash-every 20 \
  --checkpoint-out out/checkpoint --artifacts-out out/artifacts.json \
  --bundle-out out/bundle.json
cargo run -q -p vitagene-headless -- --verify-artifacts out/artifacts.json
cargo run -q -p vitagene-headless -- --verify-bundle out/bundle.json
```

## Offline store maintenance CLI (VIT-105)

Отдельные подкоманды для офлайн-обслуживания каталога/CAS (не меняют legacy
флаги симулятора; `--json` даёт стабильный структурированный вывод, ошибки
аргументов — код 2, провал проверки/операции — код 1):

```sh
vitagene-headless worlds list [--data-dir <dir>] --json
vitagene-headless worlds show|manifest --world <id|dir> --json
vitagene-headless checkpoints list|show|manifest --world <id|dir> [filters] --json
vitagene-headless verify --world <id|dir> --full --json
vitagene-headless fsck --world <id|dir> [--repair [--dry-run] [--repair-head]] --json
vitagene-headless gc --world <id|dir> --dry-run|--apply [--json]
vitagene-headless retention --world <id|dir> --dry-run|--apply [--json]
vitagene-headless backup --world <id|dir> --output <new-file> --json
vitagene-headless restore --backup <file> (--target <new-file>|--target-dir <new-dir>|--world <new-dir>) --json
vitagene-headless quota show|set|ledger --world <id|dir> --json
vitagene-headless research prune --world <id|dir> --tick <n> [--dry-run] --json
vitagene-headless pin|tag --world <id|dir> --checkpoint <id> ... --json
vitagene-headless export --world <id|dir> --checkpoint <id>... --output <file.vgs> --json
vitagene-headless import --vgs <file.vgs> --world <id|dir> --json
vitagene-headless migrate --world <id|dir> --checkpoint <id> --target-branch <hex> [--dry-run] --json
```

`verify --full` декодирует все v1/v2 секции и проверяет инварианты snapshot ↔
manifest; `fsck` пересобирает catalog/objects/checkpoint_objects/branches из
CAS-манифестов, меняет head только с `--repair-head`, не удаляет повреждённые
CAS-объекты, а `--dry-run` не создаёт и не меняет файлы. Тесты —
`tests/maintenance.rs`.

## Leaderboard snapshots: генерация, архив и экспорт (VIT-143)

Симуляционный прогон может сохранить канонический снимок лидерборда вне
`state_hash` и `.vgs` (JSON в research artifact store):

```sh
vitagene-headless --seed 42 --ticks 60 --cells 4 --summary-every 0 \
  --leaderboard-out out/leaderboard.json \
  [--leaderboard-group cells|genomes|lineages] \
  [--leaderboard-life all|alive|dead] \
  [--leaderboard-sort longevity|efficiency|reproduction|foraging|defense|innovation|energy_rate|matter_rate|offspring|actions|mutations|matter_efficiency|age] \
  [--leaderboard-top 1..=256] [--leaderboard-asc] \
  [--leaderboard-from-tick N] [--leaderboard-to-tick N] \
  [--leaderboard-min-age N] [--leaderboard-min-observations N] \
  [--leaderboard-pareto-x <metric>] [--leaderboard-pareto-y <metric>]
```

Снимок содержит `world_id`/`branch_id`/`tick`/`state_hash`/`SnapshotRefV1`,
версии ruleset/ISA/snapshot/palette/phenotype/fitness/protocol minor, query
filters/sort/top-N, top-N строк с `career_ref` + scorecard-агрегатами, summary
с `partial`/right-censored/evicted/truncated и BLAKE3 digest канонического JSON.
Опциональные флаги требуют `--leaderboard-out`; с `--bench`/verify/compare-hash
не комбинируются. Генерация не меняет `state_hash` и RNG.

Офлайн-архив и экспорт (`leaderboard` — maintenance-команда, `--json` для
машинного вывода; ошибки аргументов — код 2, провал проверки/tamper — код 1):

```sh
vitagene-headless leaderboard import --world W --input snapshot.json [--artifact id] [--job id] [--unpinned] [--expires-at-tick N] [--json]
vitagene-headless leaderboard list --world W [--json]
vitagene-headless leaderboard verify (--input snapshot.json | --world W [--artifact id]) [--json]
vitagene-headless leaderboard export (--input snapshot.json | --world W --artifact id) --format json|csv|markdown|snapshot [--output path|-]
vitagene-headless leaderboard pin --world W --artifact id [--unpin] [--json]
vitagene-headless leaderboard hall-of-fame (--world W | --input snapshot.json...) [--output path|-]
vitagene-headless leaderboard compare --left a.json --right b.json [--output path|-]
```

`export` в форматах `json`/`csv`/`markdown` отдаёт units/raw/derived и явные
`Unavailable`/censored-пометки (CSV экранирует запятые/кавычки/переносы, пустые
метрики не заменяются нулём); `snapshot` печатает канонический JSON снимка.
`import` по умолчанию `pinned=true`: pinned-артефакты переживают
`research prune` и давление квоты; `--unpinned --expires-at-tick` удаляются
prune-ом с возвратом квоты. `compare` возвращает `status=comparable` только при
совпадающих версиях/query/base_hz (разные миры/ветки/seed-ы сравнимы при
одинаковых правилах), иначе печатает `status=incomparable` и выходит с кодом 1.
`hall-of-fame` строит по загруженным/архивным снимкам доски с
best-by-category и эволюцией по тикам/поколениям. Тесты —
`tests/leaderboard.rs`.

## Тесты

`cargo test -p vitagene-headless` — юнит-тесты парсинга аргументов, сценария
JSON (включая `light_gradient`/`light_cycle`/`nutrient_patches`), авто-размера
bench-мира, малого прогона и равенства суммарной массы S2 patchy/uniform
контроля, плюс интеграционные `tests/cli.rs` (запуск собранного бинарника):
побайтовый детерминизм вывода для `--seed 42 --ticks 120 --cells 8` (16 живых
клеток, 8 рождений, баланс 0/0), ненулевые коды ошибок, сценарии
`genesis_phototroph`/`dark_starvation`, короткие прогоны S1–S3, `kin`-поля
schema v2 и смешанные kin-фикстуры S9–S11 (`g16`/`g17`/`g18`), побайтовый
детерминизм `--report-json` (с `--no-timing` и сравнение детерминированной
части с `runtime`), совпадение `state_hash` манифеста со stdout, ошибка
плохого пути отчёта, `--report-json -`, малый `--bench`,
`--help`/`--version`, golden LOD JSON для `genesis_phototroph` и
`dark_starvation` (L0–L3, пагинация, валидация limit, stdout), а также
hash-check файлы: одинаковые прогоны дают совпадающие проверки, сравнение
совместимо, подмена хеша даёт `first_mismatching_check` с интервалом
`[20, 30]`, удалённая проверка — `missing_in_actual` с `[30, 40]`, text-отчёт
содержит honesty caveat. `tests/reproducibility.rs` покрывает canonical
metrics-series (units, null + причины `Unavailable`, порядок тиков),
replay JSONL roundtrip в `ReplayLog`, checkpoint/artifacts/verify
success + tamper-fail с ненулевым кодом и machine-readable отчётом, а также
побайтовый детерминизм experiment-bundle v1 между разными каталогами и
verify-bundle (включая Provided pre-registration/device-info и порчу файлов).
`tests/release_smoke.rs` копирует бинарник (и ассеты) во временный каталог и
запускает его из другого CWD: упакованный архив, запуск без ассетов на
встроенных G0/G1/G2 и сценариях, `--assets-dir`/`VITAGENE_ASSETS_DIR`,
относительный геном от каталога сценария, ошибка со списком путей и расширенный
`--version`. `tests/unit/release_assets_tests.rs` покрывает приоритеты
резолвера, встроенный fallback, data dir для Windows/Linux (env-override,
запрет silent temp fallback, writable-check) и формат версии.

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md)
(раздел 12), [docs/08-roadmap-and-quality.md](../../docs/08-roadmap-and-quality.md).

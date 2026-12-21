# ADR-0028. Доменная структура репозитория: `crates/{sim,runtime,ui}`, `assets/` и `qa/`

- **Статус:** Accepted
- **Дата:** 2026-12-20
- **Карточка:** VIT-201 (эпик)
- **Связанные документы:** [`AGENTS.md`](../../AGENTS.md), [`README.md`](../../README.md),
  [`docs/02-architecture.md`](../02-architecture.md),
  [`docs/08-roadmap-and-quality.md`](../08-roadmap-and-quality.md),
  [ADR-0015](0015-genome-editor-core-crates.md),
  [ADR-0027](0027-shared-gpui-ui-kit.md).
- **Связанные карточки:** VIT-201 (эпик), VIT-202 (крейты и Cargo),
  VIT-203 (assets), VIT-204 (QA), VIT-205 (документация и границы),
  VIT-206 (верификация).

## Контекст

До VIT-201 в репозитории была плоская папка `crates/` из 27 крейтов с префиксом
`vitagene-` в имени каждого каталога, а данные и QA-инструменты разбросаны по
корню: `genomes/`, `scenarios/`, `shaders/`, `benchmarks/`, `fuzz/`, `tests/`,
`scripts/`. Из-за этого:

- дерево каталогов длинное и не отражает границы слоёв (`sim` / `runtime` / `ui`);
- рядом в корне лежат крейт бенчмарков `crates/vitagene-bench` и данные
  `benchmarks/`, а также `fuzz/` и `tests/`;
- в документации и скриптах смешаны пути к каталогам и package names крейтов;
- агентам и разработчикам негде закрепить локальные правила для домена
  (например, запрет GPUI в `sim` и `runtime`).

Предложение сгруппировать крейты по доменам и убрать префикс `vitagene-` из
имён каталогов (оставив его только в `Cargo.toml`) в целом верное. Импорты
`use vitagene_cell::...` и команды `cargo -p vitagene-cell` действительно не
меняются, если package names остаются прежними. Ниже перечислены замечания к
исходному предложению и скрипту `git mv`, а также уточнённый план.

## Замечания к предложению и скрипту

1. **`resolver` нельзя понижать.** В корневом `Cargo.toml` сейчас
   `resolver = "3"` (project edition 2024). В предложенном сниппете указан
   `resolver = "2"` — это регрессия; нужно оставить `3`.

2. **`members = ["apps/*", ...]` ломает cargo.** Кроме `apps/desktop` и
   `apps/headless` в `apps/` есть `apps/server` (ASP.NET Core, без
   `Cargo.toml`). Проверено на временном workspace: `cargo metadata` падает с
   `failed to load manifest for workspace member .../apps/server` (exit 101).
   Поэтому `apps/desktop` и `apps/headless` нужно перечислять явно; `server`
   остаётся вне Cargo workspace. Для доменов крейтов можно использовать
   glob-паттерны `crates/sim/*`, `crates/runtime/*`, `crates/ui/*`, а
   `qa/bench` указать явно.

3. **Path-зависимостей больше, чем указано в «Next steps».** Корневой
   `[workspace.dependencies]` описывает только 20 из 27 внутренних крейтов;
   кроме него есть прямые `path = ".../vitagene-*"` в манифестах
   `vitagene-genome-editor`, `vitagene-genome-lab`, `vitagene-mcp`,
   `vitagene-ui-editor`, `vitagene-ui-leaderboard`, `vitagene-ui-phenotype`,
   `apps/desktop`, `apps/headless` и `fuzz`. Обновить нужно все, включая
   корневые `[workspace.dependencies]` — иначе workspace не соберётся.
   Предложение: в рамках миграции (или сразу следующим коммитом) перевести
   все внутренние зависимости workspace-крейтов на `workspace = true`, чтобы
   путь к крейту жил в одном месте; `fuzz` — отдельный workspace и остаётся
   на прямых относительных путях.

4. **`genome-editor` и `genome-lab` — не UI-крейты.** По ADR-0015
   `vitagene-genome-editor` — headless-ядро редактора, `vitagene-genome-lab`
   тоже не использует GPUI. `vitagene-mcp` зависит от
   `vitagene-genome-lab`, а `vitagene-ui-editor` — от
   `vitagene-genome-editor`. Если положить их в `crates/ui/`, слой UI начнёт
   вводить в заблуждение и появится ребро `runtime/mcp -> ui/genome-lab`.
   Предлагается перенести их в `crates/sim/` (или отдельную группу
   `crates/tools/`, если решим ввести её отдельно). В `crates/ui/` остаются
   четыре GPUI-крейта: `kit`, `leaderboard`, `phenotype`, `editor`.

5. **Утверждение «`crates/ui` зависит только от `ui/kit`, `protocol` и DTO»
   не соответствует текущему графу.** Фактические внутренние зависимости:
   - `vitagene-ui-leaderboard` → `vitagene-analytics`, `vitagene-protocol`,
     `vitagene-render`, `vitagene-ui-phenotype`, `vitagene-ui-kit`;
   - `vitagene-ui-phenotype` → `vitagene-render`;
   - `vitagene-ui-editor` → `vitagene-genome`, `vitagene-genome-editor`,
     `vitagene-ui-kit`;
   - `vitagene-ui-kit` → только `gpui`.

   Нужно зафиксировать реальные разрешённые рёбра в ADR и локальных
   `AGENTS.md`, а не декларировать неверное правило. При этом GPUI по-прежнему
   разрешён только в `apps/desktop` и `crates/ui/*` (package names
   `vitagene-ui-*`).

6. **Скрипт не покрывает несколько корневых каталогов и создаёт конфликт.**
   - `benchmarks/` не переносится, хотя в плане написано «`vitagene-bench` +
     `benchmarks/` → `qa/bench`». Сливать их в один каталог нельзя: внутри
     `crates/vitagene-bench/README.md` и `benchmarks/README.md` уже есть
     одноимённые файлы, а baseline-отчёты — данные, не код крейта.
     Предлагается `qa/bench/` (крейт) и `qa/benchmarks/` (baseline/отчёты),
     с обновлением default `out_dir = "benchmarks/baseline"` в
     `src/suite.rs` и всех ссылок.
   - `tests/scientific-corpus/` не упомянут; после переноса в
     `qa/scientific-corpus/` нужно обновить `scripts/check-scientific-corpus.cs`,
     тесты headless, README и repo-relative пути в `corpus.json` /
     `goldens/**/run_manifest.json` / `hashes.blake3`.
   - `fuzz/` — отдельный Cargo workspace (`[workspace]`, свой `Cargo.lock`), в
     CI он проверяется через `--manifest-path fuzz/Cargo.toml --locked`.
     При переносе в `qa/fuzz/` придётся обновить относительные path-зависимости
     (`../../crates/sim/*`, `../../crates/runtime/*`), пути `fuzz.yml`
     (`corpus`, `artifacts`, manifest-path) и перепроверить/обновить lock.
   - `scripts/` в предложении не описан. Политика `dotnet-file-scripts`
     предпочитает repository-level `scripts/`, и на него завязаны workflow,
     `.vscode/tasks.json`, `AGENTS.md` и skills. Предлагается оставить
     `scripts/` в корне и обновить только пути внутри скриптов. Если всё же
     переносить в `qa/scripts/`, это нужно явно зафиксировать здесь и обновить
     все ссылки.
   - `shaders/` не описан (сейчас там только README-заглушка); предлагается
     `assets/shaders/` до появления реальных WGSL-шейдеров.
   - Утверждение «в корне останется 6 верхнеуровневых папок» неточно: кроме
     `apps`, `crates`, `assets`, `qa`, `docs`, `.opencode` остаются
     `.github`, `.vscode` и корневые файлы
     (`README.md`, `AGENTS.md`, `Cargo.toml`, `deny.toml`,
     `rust-toolchain.toml` и т. д.). Реалистичная цель — 6 проектных
     каталогов данных/кода + служебные dot-каталоги; `scripts/` — осознанное
     исключение (см. выше).

7. **Пути ломаются не только в `Cargo.toml`, но и в коде/скриптах/эталонах.**
   В репозитории ~355 вхождений `crates/vitagene-` примерно в 62 файлах
   (включая 60 markdown), ~223 вхождения `genomes/`, ~197 `scenarios/`,
   ~39 `benchmarks/`, ~35 `tests/scientific-corpus`, ~50 `scripts/`. Помимо
   документации, это:
   - `include_str!`/`include_bytes!` с `../../../genomes/...` в
     `apps/headless/src/assets.rs`, `crates/vitagene-scheduler/src/host.rs`,
     `crates/vitagene-genome/tests/*`, `crates/vitagene-genevm/tests/unit/vm.rs`,
     `crates/vitagene-mcp/tests/*`, `crates/vitagene-bench/src/config.rs`;
     после смены глубины нужны новые относительные пути;
   - содержимое сценариев: `"genome": "../genomes/reference/..."` (резолюция
     относительно файла сценария), а также `DEFAULT_GENOME_REL` /
     `GENOME_DIR_REL` / `SCENARIO_DIR_REL` в `assets.rs`;
   - `scripts/package-release.cs`: в dist-архиве раскладка `genomes/reference/`
     и `scenarios/` является контрактом (встроенные ассеты, asset resolver,
     release smoke). Менять внутренние канонические имена нельзя — только
     исходные каталоги репозитория;
   - `scripts/check-determinism.cs`, `scripts/check-scientific-corpus.cs`,
     `.vscode/launch.json`, `tests/scientific-corpus/*`;
   - `apps/headless/src/assets.rs` уже умеет искать `<root>/assets`, но нужно
     проверить запуск из корня репозитория и из `target/debug` после переноса
     `genomes`/`scenarios` в `assets/`.

   Поведение симуляции, `state_hash` и форматы персистентности при этом
   меняться не должны; в corpus-эталонах допустимы только изменения путей.

8. **Скрипт опасен как one-shot и не соответствует политике автоматизации.**
   Он не делает `--dry-run`, не идемпотентен, не обновляет манифесты/ссылки и
   выполняет `git mv` в текущем (грязном) рабочем дереве. Сейчас в рабочей
   копии много незакоммиченных изменений параллельной волны
   (desktop/VFX/MCP и др.) — запускать перенос поверх них рискованно. Нужно
   выполнять миграцию в чистом дереве или отдельном worktree, одним
   согласованным окном, чтобы промежуточное состояние (старые манифесты при
   новых каталогах) не было сломано. Для массовых механических правок по
   политике `dotnet-file-scripts` лучше использовать file-based C#
   инструмент с `--dry-run`/проверками, а не длинный PowerShell-скрипт.

## Решение

```text
Vitagene/
├── apps/
│   ├── desktop/                     # GPUI-оболочка (package vitagene-desktop)
│   ├── headless/                    # CLI (package vitagene-headless)
│   └── server/                      # ASP.NET Core, вне Cargo workspace
├── crates/
│   ├── sim/                         # headless-ядро симуляции и биология
│   │   ├── core/
│   │   ├── world/
│   │   ├── cell/
│   │   ├── chemistry/
│   │   ├── physics/
│   │   ├── metabolism/
│   │   ├── morphogenesis/
│   │   ├── signaling/
│   │   ├── genome/
│   │   ├── genevm/
│   │   ├── evolution/
│   │   ├── lineage/
│   │   ├── genome-lab/              # headless-крейт (не GPUI)
│   │   └── genome-editor/           # headless-крейт (не GPUI)
│   ├── runtime/                     # движок, протокол, рендер, инфраструктура
│   │   ├── scheduler/
│   │   ├── lan/                     # локальная сеть, ADR-0061
│   │   ├── protocol/
│   │   ├── persistence/
│   │   ├── replay/
│   │   ├── analytics/
│   │   ├── gpu/
│   │   ├── render/
│   │   └── mcp/
│   └── ui/                          # только GPUI-крейты
│       ├── kit/
│       ├── leaderboard/
│       ├── phenotype/
│       └── editor/
├── assets/
│   ├── genomes/                     # бывший genomes/
│   ├── scenarios/                   # бывший scenarios/
│   └── shaders/                     # бывший shaders/ (пока README-заглушка)
├── qa/
│   ├── bench/                       # бывший crates/vitagene-bench (крейт)
│   ├── benchmarks/                  # бывший benchmarks/ (baseline/отчёты)
│   ├── fuzz/                        # бывший fuzz/ (отдельный Cargo workspace)
│   └── scientific-corpus/           # бывший tests/scientific-corpus/
├── scripts/                         # остаётся в корне (политика dotnet-file-scripts)
├── docs/
├── .github/, .opencode/, .vscode/
└── README.md, AGENTS.md, Cargo.toml, deny.toml, rust-toolchain.toml, ...
```

Package names в `Cargo.toml` крейтов **не меняются**:
`vitagene-core`, `vitagene-cell`, `vitagene-ui-kit` и т. д. Меняются только
имена каталогов и относительные пути. Rust-импорты (`use vitagene_*`) и
команды `cargo -p vitagene-*` сохраняются.

Корневой `Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = [
    "apps/desktop",
    "apps/headless",
    "crates/sim/*",
    "crates/runtime/*",
    "crates/ui/*",
    "qa/bench",
]
```

`apps/server` не входит в workspace; `qa/fuzz` имеет собственный `[workspace]`
и собирается отдельно (`--manifest-path qa/fuzz/Cargo.toml`). `qa/bench`
остаётся в основном рабочем пространстве. Его участники наследуют внутренние
зависимости через `workspace = true`. Прямые относительные пути нужны только
отдельному рабочему пространству `qa/fuzz`.

Контракт ассетов: внутри `assets/` сохраняются канонические относительные
имена `genomes/reference/*.asm` и `scenarios/*.json`; `AssetResolver` и
упаковка релиза продолжают работать с этими именами. Внешняя раскладка
release-архива не меняется.

### Границы слоёв

- `crates/sim/*` — симуляция и биология без окон. Запрещены `gpui`,
  `gpui_platform`, `wgpu`, UI и приложения, в том числе через другие крейты.
  Морфогенез использует аналитику, которая зависит от протокола и ядра.
- `crates/runtime/*` — движок, протокол, персистентность, replay, аналитика,
  GPU/рендер и MCP; headless (кроме явно допустимого GPU/WGSL), без `gpui`.
- `crates/ui/*` — только GPUI-крейта `kit`, `leaderboard`, `phenotype`,
  `editor`; `gpui` разрешён только в `apps/desktop` и `crates/ui/*`.
  Разрешённые зависимости UI-крейтов фиксируются по фактическому графу
  (см. замечание 5).
- В `crates/sim/AGENTS.md`, `crates/runtime/AGENTS.md`,
  `crates/ui/AGENTS.md` закрепляются локальные правила со ссылкой на корневой
  `AGENTS.md` и этот ADR.
- [Проверка зависимостей](../../scripts/check-workspace-layout.cs) сверяет
  состав и имена пакетов с каталогами. Она обходит связи между местными
  пакетами, включая зависимости для тестов, сборки и выключенных возможностей.
  Проверяются матрица UI, запрет GPUI вне интерфейса и настольного приложения,
  отсутствие GPU в симуляции и отдельная сборка фаззинга. Граф внешних
  библиотек из реестра проверка не разворачивает.

## Этапы реализации и карточки

Исходная точка переноса — чистое дерево `0155450e88`. Перед переносом сохранены
контрольные отчёты трёх сценариев для побайтового сравнения.

| Карточка | Объём | Зависит от |
| --- | --- | --- |
| VIT-202 | Перемещение 27 крейтов в `crates/{sim,runtime,ui}` и `qa/bench`; обновление корневого `Cargo.toml`, `[workspace.dependencies]`, path-зависимостей крейтов, `apps/*` и `fuzz/Cargo.toml`; `cargo metadata`/`cargo check` | — |
| VIT-203 | Перенос `genomes/`, `scenarios/`, `shaders/` в `assets/`; обновление `include_str!`, резолвера, тестов, сценариев, скриптов упаковки/детерминизма/корпуса и repo-relative путей corpus-эталонов | VIT-202 |
| VIT-204 | `benchmarks/` → `qa/benchmarks/`, `fuzz/` → `qa/fuzz/`, `tests/scientific-corpus/` → `qa/scientific-corpus/`; обновление CI, скриптов, `.vscode`, `scripts/` (остаётся в корне) | VIT-202, VIT-203 |
| VIT-205 | Обновление ссылок в документации/skills/README, добавление локальных `AGENTS.md`, обновление корневого `AGENTS.md` и `docs/README.md`, boundary guard | VIT-202..VIT-204 |
| VIT-206 | Полная верификация: fmt/clippy/test workspace, fuzz stable checks, doc links, determinism, scientific corpus, release self-test, отсутствие старых путей, отчёт в карточку | VIT-202..VIT-205 |

## Проверка

```sh
cargo metadata --no-deps --format-version 1
dotnet run --file scripts/check-workspace-layout.cs -- --self-test
dotnet run --file scripts/check-workspace-layout.cs
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

cargo check --manifest-path qa/fuzz/Cargo.toml --locked
cargo test --manifest-path qa/fuzz/Cargo.toml --no-default-features --locked

dotnet run --file scripts/check-doc-links.cs -- --self-test
dotnet run --file scripts/check-doc-links.cs
dotnet run --file scripts/check-determinism.cs -- --repeats 3 --out-dir <temp>
dotnet run --file scripts/check-scientific-corpus.cs -- --self-test
dotnet run --file scripts/check-scientific-corpus.cs -- --binary target/debug/vitagene-headless
dotnet run --file scripts/package-release.cs -- --self-test
dotnet run --file scripts/package-release.cs -- --dry-run
```

Дополнительно проверяются отсутствие старых путей/каталогов, работоспособность
запуска `vitagene-headless` из корня и из `target/debug`, сохранение раскладки
`genomes/reference` + `scenarios` в release-архиве и неизменность
`state_hash`/поведения/форматов персистентности.

## Последствия и риски

- Большой механический diff (~60 markdown-файлов, Cargo-манифесты, скрипты,
  CI); главный риск — конфликты с параллельными волнами в рабочей копии.
  Поэтому миграция планируется в чистом дереве/отдельном worktree, с
  `git mv` для сохранения истории.
- Публичные имена пакетов, Rust-импорты и бинарные форматы не меняются;
  ломаются только внешние пути к каталогам (документация, скрипты, CI,
  `.vscode`), которые нужно обновить в том же окне.
- После миграции снижается риск случайных межслойных зависимостей: границы
  видны в дереве и проверяются автоматически.
- README/документация содержат устаревшие счётчики (например, «19 крейтов»,
  ADR-0001…ADR-0012) — при обновлении документации их следует актуализировать.

## Решения по спорным каталогам

Сценарии автоматизации остаются в корневом `scripts/`. Шейдеры хранятся
в `assets/shaders/`. Ядра редактора и лаборатории геномов входят в
`crates/sim/`, поскольку работают без GPUI. Код измерений в `qa/bench/`
отделён от отчётов в `qa/benchmarks/`. Пути зависимостей централизованы
в рамках VIT-202 до переноса каталогов.

# Проверки Vitagene

Код измерений находится в [bench](bench/README.md), а их результаты —
в [benchmarks](benchmarks/README.md). [Научный корпус](scientific-corpus/)
фиксирует воспроизводимые опыты. [Фаззинг](fuzz/) собирается отдельно.

Интеграционные и golden-тесты уровня репозитория (юнит-тесты живут в крейтах).
Обязательные направления:

- **Детерминизм/replay:** один seed+конфиг → одинаковый state hash; разное число
  потоков не меняет результат в reference mode; save N → continue M → restore N →
  run M → тот же hash.
- **Баланс:** сохранение массы по материальным ресурсам и энергии; нет бесплатных действий.
- **GeneVM:** property/fuzz-тесты декодера и мутатора (любые байты безопасны).
- **Персистентность:** golden-фикстуры `.vgo`/`.vgs`, повреждённые входы, crash
  injection, retention/quota/pins, миграции и отказ downgrade.
- **UI:** GPUI smoke-тесты (`test-support`) и golden `ViewFrame`.

См. [docs/08-roadmap-and-quality.md](../docs/08-roadmap-and-quality.md) (раздел 8.3) и
[docs/protocol/save-format-v1.md](../docs/protocol/save-format-v1.md) (раздел 6).

## Локальные проверки качества (VIT-92)

После перемещения пакета или смены зависимостей из корня проекта выполняется
`dotnet run --file scripts/check-workspace-layout.cs`. При нарушении
проверка покажет цепочку пакетов до запрещённой зависимости. Примеры
неверных связей проверяются с `-- --self-test`.

CI-гейт описан в [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) и
запускается на `push` и `pull_request` для **Linux и Windows** (desktop smoke —
на Windows). Тулчейн берётся из `rust-toolchain.toml` (**Rust 1.100.1**),
Cargo-кэш настраивается автоматически. Для file-based C#-скриптов нужен
**.NET 10+** (`dotnet --list-sdks`).

### Rust: формат, линты, сборка, тесты

Clippy и тесты workspace собирают desktop-крейт; на Linux нужны системные
заголовки GPUI:

```sh
sudo apt-get install -y \
  pkg-config libx11-dev libx11-xcb-dev libxcb1-dev libxcb-xkb-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libfontconfig1-dev libfreetype-dev
```

Базовые команды (выполнять из корня репозитория):

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p vitagene-desktop --locked   # desktop smoke (Windows)
```

### Кросс-платформенный детерминизм

Скрипт `scripts/check-determinism.cs` трижды запускает `genesis_phototroph`,
`dark_starvation` и короткий срез `s1_light_gradient`, требуя побайтового
совпадения `--report-json --no-timing` и одинакового `state_hash`:

```sh
cargo build --locked -p vitagene-headless
dotnet run --file scripts/check-determinism.cs -- --repeats 3 --out-dir determinism-reports
```

В CI отчёты Windows и Linux загружаются артефактами, а job
`determinism-compare` сравнивает их побайтово (`diff -ru`). Локально скрипт
поддерживает `--self-test`, `--binary <path>`, `--root <path>` и `--help`.

### Научный корпус (scientific corpus, VIT-99)

Каталог [`qa/scientific-corpus/`](scientific-corpus/) фиксирует
компактные golden-кейсы для `vitagene-headless`: `corpus.json` (схема, версии
engine/ISA/протокола/манифеста/metrics/replay/hash-checks, seeds, входные
сценарии/геномы с BLAKE3 и список кейсов), `hashes.blake3` (BLAKE3-индекс всех
golden-файлов) и `goldens/<case-id>/`.

```sh
cargo build --locked -p vitagene-headless
dotnet run --file scripts/check-scientific-corpus.cs -- --self-test
dotnet run --file scripts/check-scientific-corpus.cs
# Windows, явный бинарник:
dotnet run --file scripts/check-scientific-corpus.cs -- --binary target/debug/vitagene-headless.exe
# Явное локальное обновление golden (запрещено в CI):
dotnet run --file scripts/check-scientific-corpus.cs -- --update
```

Проверка по умолчанию запускает каждый кейс в чистом временном каталоге из
корня репозитория с repo-relative входами (`--scenario`, `--genome`,
`--seed`, `--ticks`, `--no-timing`, `--hash-every 20`), сверяет артефакты
побайтово с golden без допусков и печатает первое расхождение
(файл/поле/тик/expected/actual), а затем удаляет временные файлы. Бюджет:
9 кейсов, измерено ~4–7 с debug single-thread (включая запуск `dotnet run`)
на текущем ПК (лимит корпуса ≤60 с; долгие 36k-прогоны и бенчмарки не входят).
Скрипт также проверяет версии
индекса, BLAKE3 входов и golden-артефактов, отсутствие unindexed
сценариев/seeds/файлов и сверяет собственную реализацию BLAKE3 с
`--artifacts-out` headless.

| Кейс | Что покрывает | Входы (seed, ticks) |
| --- | --- | --- |
| `g0_genesis_division` | G0 genesis/division: 8 → 16 клеток, 8 рождений | `assets/scenarios/genesis_phototroph.json`, G0, seed 42, 120 |
| `dark_starvation_extinction` | тьма/голодание → вымирание 8 клеток, аудит закрыт | `assets/scenarios/dark_starvation.json`, G0, seed 7, 140 |
| `g1_dark_response_s1_short` | G1 dark-response на коротком S1-градиенте 32×32 | `assets/scenarios/s1_light_gradient_g1.json`, G1, seed 1000, 60 |
| `g2_detritivore_short` | G2 детритофаг на равномерном детрите | `inputs/g2_detritivore_short.json`, G2, seed 200, 120 |
| `s1_light_gradient_short` | короткий S1-градиент света G0, 32×32 | `assets/scenarios/s1_light_gradient.json`, G0, seed 1000, 60 |
| `s2_patchy_audit_edge` | S2 audit-edge: пятнистые нутриенты, cap 128 | `inputs/s2_patchy_audit_edge.json`, G0, seed 2000, 180 |
| `s3_periodic_stress_audit_edge` | S3 audit-edge: цикл света 600/480, cap 128 | `inputs/s3_periodic_stress_audit_edge.json`, G0, seed 3000, 600 |
| `prom512_audit_edge` | VIT-76/100 prom512: порог промотора 512u, тик 2143+ | `inputs/prom512_audit_edge.json`, `inputs/g0_prom512.asm`, seed 42, 2200 |
| `g0_checkpoint_restore_continuation` | checkpoint на тике 60 → restore/verify → replay до тика 120 | `assets/scenarios/genesis_phototroph.json`, G0, seed 42, 120 |

На кейс пишутся `run_manifest.json` (канонический `vitagene.run-manifest` v1 с
`--no-timing`), `metrics.json` (сырой канонический `vitagene.metrics-series` v1
из `--metrics-out`, без конвертации fixed-point), `summary.json` (сводка
финального состояния/аудита/счётчиков/метрик), `lineage_digest.json`
(genome/lineage поля и digest милестоунов по hash-check тикам),
`replay_hash_digest.json` (BLAKE3/размеры/счётчики replay JSONL и hash-checks);
для checkpoint-кейса дополнительно `checkpoint_roundtrip.json` (детерминированные
`checkpoint_id`, `manifest_state_hash`, `state_hash` до/после restore и
continuation, статус `--verify-artifacts` и replay-совместимость; сам бинарный
checkpoint-репозиторий не коммитится).

Нормализация манифеста (единственное вмешательство в данные headless):
`scenario.path` и `genomes[*].path` лексически приводятся к repo-relative
forward-slash пути (`\` → `/`, удаление `.` и свёртка `..` от корня репозитория;
абсолютные пути и выход за корень отклоняются). Остальные поля не меняются;
JSON переписывается канонически (2 пробела, LF, порядок ключей сохраняется,
завершающий перевод строки). Блок `runtime` не допускается: `--no-timing`
обязателен, а его появление — ошибка, а не молчаливое удаление. Timing-поля,
абсолютные workspace/temp-пути и tolerances в golden не попадают.

Политика обновления: `--update` — только явное локальное действие для
осознанного изменения поведения/формата; в CI (`CI`, `GITHUB_ACTIONS`,
`GITLAB_CI`, `TF_BUILD`) скрипт отказывает с кодом 2. Обновление сначала
полностью прогоняет все кейсы во временном каталоге, затем атомарно заменяет
`goldens/`, `hashes.blake3` и `corpus.json` и печатает сводку изменений.
`--update --dry-run` выполняет полный прогон и печатает ту же сводку, не
записывая файлы; частичные обновления не поддерживаются.
Авто-bless в проверке/CI отсутствует; после `--update` нужно просмотреть diff
golden-файлов и объяснить изменение в PR. Новый сценарий/геном/seed обязан быть
добавлен в `inputs[]`/`seeds[]`/`cases[]` `corpus.json` (иначе проверка падает
как на unindexed), после чего выполняется явный `--update`.

### Проверка ссылок в документации

Скрипт `scripts/check-doc-links.cs` проверяет относительные ссылки в
`docs/**/*.md`, `README*`, `AGENTS.md` и `.opencode/**/*.md`, пропуская
внешние URL, якоря, fenced code blocks и inline code:

```sh
dotnet run --file scripts/check-doc-links.cs -- --self-test
dotnet run --file scripts/check-doc-links.cs
```

При ошибке печатается `путь:строка: broken link 'цель' -> разрешённый путь`
и процесс завершается с ненулевым кодом.

### Bounded bench smoke

Короткий прогон `vitagene-bench` без 10k/100k-нагрузок; детерминированная
проекция двух запусков должна совпадать побайтово:

```sh
cargo build --locked -p vitagene-bench
./target/debug/vitagene-bench run \
  --benchmark-id P1K --seed 42 --warmup-ticks 1 --ticks 5 --workers 1 \
  --out bench-smoke-1.json --deterministic-out bench-smoke-det-1.json
./target/debug/vitagene-bench run \
  --benchmark-id P1K --seed 42 --warmup-ticks 1 --ticks 5 --workers 1 \
  --out bench-smoke-2.json --deterministic-out bench-smoke-det-2.json
cmp bench-smoke-det-1.json bench-smoke-det-2.json
```

На Windows исполняемый файл — `target\debug\vitagene-bench.exe`.

### Supply chain (cargo-deny)

Политика лицензий, advisory, bans и источников — в [`deny.toml`](../deny.toml).
Локальная проверка требует установленного `cargo-deny` (в CI его ставит
`EmbarkStudios/cargo-deny-action@v2`):

```sh
cargo deny check advisories bans licenses sources
```

Если `cargo-deny` не установлен, конфигурацию можно проверить синтаксически
и не заявлять проверку выполненной. Coverage-джоба в CI необязательная и не
блокирует merge.

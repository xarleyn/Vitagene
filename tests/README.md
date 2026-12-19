# tests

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

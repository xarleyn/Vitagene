# Changelog

Все заметки о выпусках Vitagene. Формат основан на
[Keep a Changelog](https://keepachangelog.com/ru/1.1.0/), версии следуют
[SemVer 2.0.0](https://semver.org/lang/ru/).

## Политика версионирования (semver)

- Все крейты и приложения workspace используют единую версию из
  `[workspace.package] version` в корневом `Cargo.toml`
  (`version.workspace = true`), поэтому релизный тег `v<semver>` относится ко
  всему workspace.
- **MAJOR** — несовместимые изменения публичных контрактов: формата `.vgo`/`.vgs`,
  протокола Simulation Gateway, ISA/GeneVM, форматов манифестов/артефактов или
  CLI-флагов без обратной совместимости.
- **MINOR** — обратно совместимые возможности: новые команды/флаги/сценарии,
  новые поля отчётов с сохранением прежних, расширение API.
- **PATCH** — исправления без изменения контрактов и форматов.
- Перед выпуском: обновить `[workspace.package] version`, добавить раздел
  `## [x.y.z] - YYYY-MM-DD` в этот файл, собрать релиз тегом `v<semver>` или
  вручную через workflow `Release` (артефакты и `SHA256SUMS`).
- macOS в матрицу релизов не входит: поддерживаются Windows и Linux.

## [Unreleased]

### Изменено

- Геномы и сценарии в исходном проекте теперь лежат вместе в `assets/`.
  Консоль находит их и из корня, и из `target/debug`. В готовых архивах
  сохранились привычные `genomes/` и `scenarios/`.
- Код симуляции, исполнения и интерфейса разделён по каталогам.
  Команды `cargo -p vitagene-…` сохранились. Измерения, эталонные прогоны
  и фаззинг собраны в [qa](qa/README.md).

## [0.1.0] - 2026-12-19

### Added

- Release workflow `.github/workflows/release.yml` (тег `v*` и ручной запуск) для
  `vitagene-headless`, `vitagene-mcp`, `vitagene-bench` и `vitagene-desktop`:
  Windows `.zip` и Linux `.tar.gz`, упаковка `genomes/` + `scenarios/`,
  контрольные суммы SHA-256 и `SHA256SUMS`; macOS исключён.
- Скрипт `scripts/package-release.cs` со стабильными именами архивов,
  детерминированными метками времени, правами на исполнение в tar.gz,
  проверкой согласованности метаданных пакетов и self-test.
- Единый резолвер ассетов (общий для headless и desktop): `--assets-dir` →
  `VITAGENE_ASSETS_DIR` → каталог рядом с исполняемым файлом/корнем установки →
  встроенные reference-геномы (G0/G1/G2 и остальные) и базовые сценарии;
  понятная ошибка со списком проверенных путей.
- Относительные пути геномов внутри сценария разрешаются от каталога сценария;
  сценарии можно указывать по имени из каталога `scenarios/` рядом с бинарником
  или из встроенного набора.
- Кроссплатформенный data dir: Windows `%LOCALAPPDATA%/Vitagene`, Linux
  `$XDG_DATA_HOME/vitagene` или `~/.local/share/vitagene`, переопределение
  `VITAGENE_DATA_DIR`, явный тестовый флаг `VITAGENE_ALLOW_TEMP_DATA_DIR=1`
  (без молчаливого fallback в temp), проверка записываемости каталога.
- Расширенный `--version` / `-V`: semver-версия, commit, профиль сборки и target
  triple; `build.rs` подставляет commit из `VITAGENE_BUILD_COMMIT`/`GITHUB_SHA`
  или `git rev-parse`.
- `CHANGELOG.md`, semver-политика и раздел о релизах/ассетах/data dir в
  `apps/headless/README.md`.

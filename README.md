# VITAGENE

> **LIFE IS EXECUTABLE.**

**Vitagene** (лат. *vita* — жизнь, *gene* — ген) — песочница искусственной жизни
с программируемой генетикой: многоклеточные организмы, нервные системы, хищники,
паразиты, симбиоз и коллективный интеллект не запрограммированы разработчиком,
а возникают в процессе эволюции.

Каждая клетка — маленький биологический компьютер, геном — его программа,
окружающий мир — среда исполнения, а естественный отбор — оптимизатор кода.

**Три клетки, один ген фотосинтеза, разная скорость захвата света.**
В опыте при четверти полного освещения все три клетки начинают с пустым
световым аккумулятором и запасом питания. При максимуме тёплого пигмента
клетка получает топливо на третьем метаболическом тике, без пигментов —
на четвёртом, при максимуме тёмного — на пятом. От слишком яркого света
защищают тёмный и холодный пигменты. Каждый из трёх пигментов при полной
концентрации стоит `1u` за метаболический тик даже в темноте. Насыщенность
цвета влияет только на внешний вид. См. [формулы](docs/adr/0013-functional-phenotype-and-trait-economy.md)
и [проверку на одном гене](crates/runtime/scheduler/tests/unit/vit89_tests.rs).

## Один мир на нескольких компьютерах

Откройте **Nexus** через **Ctrl+Shift+N**. На основном ПК выберите
**Стать ведущим**, на втором — **Найти ведущего**. Сверьте отпечаток
и введите код с экрана основного ПК. На карте появятся участки мира и
нагрузка каждого компьютера. ПК хранит свой участок между тиками.
Если он отключится, ведущий возьмёт участок на себя, а остальные продолжат
считать свои участки.

Чтобы дать колонии больше места, на ведущем выберите **Расширить до 3×3**
и **Создать копию 3×3**. Обжитая территория останется в центре. Вокруг неё
появятся восемь новых участков. Исходная карта сохранится отдельной ветвью.
Дальше можно добавлять кольца до 5×5 и 7×7 в пределах лимитов карты.
[Расширение мира и расчёт по локальной сети](docs/25-nexus-lan.md).

## Документация

| Документ | О чём |
| --- | --- |
| [docs/README.md](docs/README.md) | Карта документации и принятые соглашения |
| [01-vision.md](docs/01-vision.md) | Идея, название, принципы, визуальная концепция, режимы игры |
| [02-architecture.md](docs/02-architecture.md) | Архитектура, стек, GPUI-оболочка, цикл симуляции, детерминизм, структура репозитория |
| [03-world-chemistry-metabolism.md](docs/03-world-chemistry-metabolism.md) | Мир, химические поля, ресурсы, метаболизм и баланс вещества/энергии |
| [04-cell-and-genevm.md](docs/04-cell-and-genevm.md) | Клетка, геном, GeneVM, система инструкций, мутации, отладчик |
| [05-multicellularity-and-intelligence.md](docs/05-multicellularity-and-intelligence.md) | Межклеточные связи, дифференцировка, морфогенез, сигнальные сети, продвинутые механики |
| [06-interface-gpui.md](docs/06-interface-gpui.md) | UI на GPUI, UX-инварианты, рендеринг мира, Inspector MVP, дизайн-токены |
| [07-evolution-analytics.md](docs/07-evolution-analytics.md) | Линия происхождения, виды, метрики, снапшоты, реплеи, аналитика |
| [08-roadmap-and-quality.md](docs/08-roadmap-and-quality.md) | Дорожная карта, критерии готовности, тестирование, риски |
| [09-references.md](docs/09-references.md) | Проекты-вдохновители и технические ссылки |
| [10-glossary.md](docs/10-glossary.md) | Глоссарий терминов |
| [11-scientific-protocol.md](docs/11-scientific-protocol.md) | Научный протокол эмерджентности: чек-лист, рубрика, эксперименты, статистика, отчёт |
| [persistence-spec.md](docs/persistence-spec.md) | Персистентность: CAS, checkpoint-ы, retention, GC, `.vgs`, restore и ветвление |
| [12-big-research-decisions.md](docs/12-big-research-decisions.md) | Разбор `big_research.md`: что принято, что отклонено, что в бэклоге |
| [13-debugger-contract.md](docs/13-debugger-contract.md) | Genome Debugger и Genome Lab v1: трасса, breakpoints, GeneVM, редактор, Compare, Sandbox |
| [14-nexus-decisions.md](docs/14-nexus-decisions.md) | Разбор `Vitagene Nexus.md`: distribution-ready инварианты, отложенное/отклонённое, N0–N10 → этапы |
| [15-synapse-decisions.md](docs/15-synapse-decisions.md) | Разбор `Vitagene mcp.md` (Synapse): вердикт, SYN-0…SYN-7, карта возможностей v1, отложенное/отклонённое |
| [docs/isa-v1.md](docs/isa-v1.md) | Нормативный справочник ISA v1: 45 инструкций, кодирование, семантика, faults, стоимость в `u` |
| [protocol/save-format-v1.md](docs/protocol/save-format-v1.md) | Бинарные форматы v1: объект `.vgo`, контейнер `.vgs`, golden-фикстуры |
| [protocol/sim-protocol-v1.md](docs/protocol/sim-protocol-v1.md) | Wire-протокол Simulation Gateway v1: команды, запросы, события, `SimFrame` |
| [protocol/sim-protocol-v2-extensions.md](docs/protocol/sim-protocol-v2-extensions.md) | Расширения v2: внешние вмешательства, actor/provenance, approvals, идемпотентность |
| [docs/adr/](docs/adr/) | Архитектурные решения и их обоснования |

## Ключевые принципы

- **Emergence First** — сложное поведение возникает из простых правил.
- **Genome Driven** — поведение клетки определяется её геномом, а не кодом вида.
- **No Hardcoded Species** — в движке нет классов `Predator`, `Herbivore`, `Brain`, `Plant`.
- **No Free Energy** — каждое действие, включая исполнение генетической программы, имеет стоимость.
- **Local Knowledge** — клетка знает только то, что доступно её сенсорам.
- **Mutable Behavior** — мутации меняют непосредственно алгоритмы, а не только параметры.
- **Decentralized Control** — организм — это связный граф клеток, а не центральный контроллер.
- **Reproducibility** — seed + конфигурация + журнал команд дают воспроизводимый эксперимент.
- **Headless First** — ядро симуляции работает без графики, UI и операционной системы.
- **Observable Everything** — любое действие можно исследовать, отладить и воспроизвести.

## Технологический контур

| Компонент | Технология |
| --- | --- |
| Ядро симуляции, GeneVM | Rust, headless, детерминированная фиксированная арифметика |
| Хранение сущностей | плотные SoA-структуры + `bevy_ecs` (без Bevy Engine) там, где это оправдано |
| Параллелизм | Rayon, детерминированное слияние результатов |
| Визуальная основа | **GPUI 0.3** (`gpui` + `gpui_platform`) |
| Вьюпорт мира | поэтапно: нативные примитивы GPUI → offscreen `wgpu` + интеграция с GPUI |
| GPU-вычисления | `wgpu` / WGSL для химических полей и рендеринга |
| Headless CLI | Rust (`apps/headless`, пакет `vitagene-headless`), без зависимости от UI |
| Хранение | CAS-объекты `.vgo` + Zstandard, SQLite-каталог, portable `.vgs`; Apache Arrow / Parquet для аналитики |
| Бенчмарки и профилирование | Criterion, Tracy |

Подробнее — в [docs/02-architecture.md](docs/02-architecture.md), решение о GPUI —
в [ADR-0001](docs/adr/0001-gpui-as-visual-shell.md), стратегия рендеринга вьюпорта —
в [ADR-0004](docs/adr/0004-viewport-rendering-strategy.md).

## Текущий статус

**Этап 0 завершён; три волны реализации выполнены, live GPUI Lab подключён к
реальному scheduler.**

Реализовано и покрыто тестами: `core`, `world` (+ классификация материальных
каналов), `chemistry` (+ CFL-валидация), `genome` + `genevm` (45-op ISA v1,
u-стоимости), `cell` + `metabolism` (реакции 0–8, световой аккумулятор, аудит),
`physics` + `morphogenesis` (связи, компоненты, стабильные `OrganismId`),
`evolution`, `lineage` (типизированный DAG, HGT без увеличения depth),
`analytics` (целевые детекторы), `replay`, `protocol` (P0 + Simulation Gateway
v1), `persistence` (P0/P1, `.vgo`/`.vgs`), `render` + `SimBridge` в
`apps/desktop` (Full `SimFrameV1` pipeline; `SchedulerBackend` подключён к
реальному `vitagene-scheduler::host::SimHost`, `DemoFrameBackend` — только
явный fallback).
**Headless-вертикаль и live GPUI Lab работают:** `vitagene-scheduler` +
`vitagene-headless` детерминированно крутят мир с 60 Гц-циклом, G0-фототроф
делится на 100-м тике (16 клеток к тику 100), аудит массы/энергии сходится,
CLI/сценарии/bench готовы. Desktop показывает реальный G0-мир (8 → 16 → 29 →
46 клеток), Play/Pause/Step/SetSpeed, `GetWorldSummary/GetCell/GetCells/
GetGenome/DisassembleGenome/GetCapabilities` и живой `GetCell`-инспектор.
Baseline release: 1k пассивных клеток — 662 тика/с (1.5 мс/тик), 10k
пассивных — 62.3 тика/с (16.06 мс/тик, 23.9 MiB); полный эволюционный gate
на 10k ещё не пройден. Smoke live GPUI Lab: ~120 FPS, viewport CPU ~0.1 мс
в release.

- [x] Концепция, архитектура, ADR-0001…0011, разборы `big_research`, Nexus и Synapse
- [x] Foundation: `core`, `world`, `chemistry`; GeneVM и геномы
- [x] `cell`/`metabolism`, `physics`/`morphogenesis`, `lineage`/`analytics`/`replay`
- [x] Протокол/персистентность P0+P1, `.vgo`/`.vgs`, golden-фикстуры, SimGateway v1
- [x] Headless-вертикаль: scheduler, CLI, G0-деление, аудит, state hash, сценарии
- [x] Render + `SimBridge` (протокольные `SimFrameV1`) с реальным `SchedulerBackend`/`SimHost`
- [x] Live GPUI Lab: реальный мир G0, Play/Pause/Step/скорость, GetCell-инспектор
- [ ] Этап 1 — Foundation: полный 10 000-клеточный эволюционный gate и бенчмарк
- [ ] Этап 2 — GeneVM: интеграция с миром завершена (клетки управляются геномом)
- [ ] Этап 3 — GPUI Lab: trace/breakpoints host, Genome Debugger, поля, персистентность Save/Restore/Fork

Подробности: [docs/08-roadmap-and-quality.md](docs/08-roadmap-and-quality.md),
[docs/12-big-research-decisions.md](docs/12-big-research-decisions.md),
[docs/14-nexus-decisions.md](docs/14-nexus-decisions.md).

## Структура репозитория

```text
Vitagene/
├── README.md
├── AGENTS.md
├── rust-toolchain.toml          # Rust 1.100.1 (требование GPUI 0.3)
├── Cargo.toml                   # 27 крейтов и два приложения
├── apps/{desktop,headless}/     # интерфейс GPUI и консольный запуск
├── apps/server/                 # ASP.NET Core, собирается отдельно
├── crates/sim/                  # физика, биология, GeneVM и геномы
├── crates/runtime/              # планировщик, протокол, хранение и вывод
├── crates/ui/                   # компоненты интерфейса GPUI
├── assets/{genomes,scenarios,shaders}/
├── qa/{bench,benchmarks,fuzz,scientific-corpus}/
├── scripts/                     # проверки и упаковка
└── docs/                        # спецификации и решения
```

Для нового мира выбери [сценарий](assets/scenarios/README.md) и
[геном](assets/genomes/reference/README.md). Для работы с кодом смотри
[границы слоёв](docs/adr/0028-workspace-domain-layout.md) и [проверки](qa/README.md).

## Главная цель

Первым серьёзным достижением проекта должен стать организм, которого разработчик
не проектировал и чьё поведение не предусматривал, но который самостоятельно возник
в результате мутаций и естественного отбора.

> Мир, в котором жизнь — это код, мутация — его изменение,
> а эволюция — бесконечный процесс поиска новых способов существования.

# VITAGENE

> **LIFE IS EXECUTABLE.**

**Vitagene** (лат. *vita* — жизнь, *gene* — ген) — песочница искусственной жизни
с программируемой генетикой: многоклеточные организмы, нервные системы, хищники,
паразиты, симбиоз и коллективный интеллект не запрограммированы разработчиком,
а возникают в процессе эволюции.

Каждая клетка — маленький биологический компьютер, геном — его программа,
окружающий мир — среда исполнения, а естественный отбор — оптимизатор кода.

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
| [persistence-spec.md](docs/persistence-spec.md) | Персистентность: CAS, checkpoint-ы, retention, GC, `.vgs`, restore и ветвление |
| [12-big-research-decisions.md](docs/12-big-research-decisions.md) | Разбор `big_research.md`: что принято, что отклонено, что в бэклоге |
| [13-debugger-contract.md](docs/13-debugger-contract.md) | Genome Debugger и Genome Lab v1: трасса, breakpoints, GeneVM, редактор, Compare, Sandbox |
| [14-nexus-decisions.md](docs/14-nexus-decisions.md) | Разбор `Vitagene Nexus.md`: distribution-ready инварианты, отложенное/отклонённое, N0–N10 → этапы |
| [protocol/save-format-v1.md](docs/protocol/save-format-v1.md) | Бинарные форматы v1: объект `.vgo`, контейнер `.vgs`, golden-фикстуры |
| [protocol/sim-protocol-v1.md](docs/protocol/sim-protocol-v1.md) | Wire-протокол Simulation Gateway v1: команды, запросы, события, `SimFrame` |
| [docs/adr/](docs/adr/) | Architecture Decision Records (ADR-0001…ADR-0010) |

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

**Этап 0 завершён; первая волна реализации выполнена, идёт вторая.**

Уже реализовано и покрыто тестами: `vitagene-core` (Q16.16, `Pcg32`, ID),
`vitagene-world` (чанки, поля, spatial index), `vitagene-chemistry`
(диффузия/адвекция/распад с аудитом массы), `vitagene-genome` + `vitagene-genevm`
(45-инструкционная ISA v1, ассемблер, мутации, VM с топливом/бюджетом),
`vitagene-protocol` + `vitagene-persistence` (P0/P1, `.vgo`/`.vgs`, golden-
фикстуры), `vitagene-lineage` / `vitagene-analytics` / `vitagene-replay`,
`vitagene-render` и интерактивный synthetic demo-вьюпорт в `apps/desktop`
(2.5K–10K клеток, pan/zoom/picking/LOD; ~120 FPS при 10K в release).
Реализация `cell`/`metabolism`, `physics`/`morphogenesis`, gateway-протокола и
калибровки VM идёт во второй волне; `scheduler`, headless-вертикаль и
`SimBridge` — следующие. Итог разбора `big_research.md` —
в [docs/12-big-research-decisions.md](docs/12-big-research-decisions.md).

- [x] Концепция и документация
- [x] Архитектура с GPUI в роли визуальной оболочки
- [x] Спецификация персистентности, checkpoint-ов и форматов v1
- [x] Разбор `big_research.md`: ADR-0006…0009, `docs/12`
- [x] Foundation: `core`, `world`, `chemistry` (+ 87 тестов)
- [x] GeneVM: `genome`, `genevm` (45-op ISA v1, ассемблер, мутации, VM)
- [x] Протокол/персистентность P0+P1, `.vgo`/`.vgs`, golden-фикстуры
- [x] Render + интерактивный GPUI demo-вьюпорт (10K клеток в release)
- [ ] Этап 1 — Foundation: headless-вертикаль и 10 000 клеток в симуляции
- [ ] Этап 2 — GeneVM: клетки управляются только геномом (интеграция с миром)
- [ ] Этап 3 — GPUI Lab: `SimBridge`, реальный мир и инспектор на экране

## Структура репозитория

```text
Vitagene/
├── README.md
├── AGENTS.md
├── rust-toolchain.toml          # Rust 1.100.1 (требование GPUI 0.3)
├── Cargo.toml                   # workspace: crates/*, apps/desktop, apps/headless
├── docs/
│   ├── README.md
│   ├── 01-vision.md … 13-debugger-contract.md
│   ├── persistence-spec.md
│   ├── protocol/{save-format-v1,sim-protocol-v1}.md
│   └── adr/                     # ADR-0001 … ADR-0009
├── crates/                      # 19 крейтов (часть реализована, часть — заглушки)
├── apps/
│   ├── desktop/                 # GPUI 0.3 оболочка + synthetic demo viewport
│   ├── headless/                # CLI (vitagene-headless, заглушка)
│   └── server/                  # опциональный ASP.NET Core (вне MVP)
├── genomes/{primitives,reference,experiments}/
├── scenarios/
├── shaders/
├── benchmarks/
└── tests/
```

## Главная цель

Первым серьёзным достижением проекта должен стать организм, которого разработчик
не проектировал и чьё поведение не предусматривал, но который самостоятельно возник
в результате мутаций и естественного отбора.

> Мир, в котором жизнь — это код, мутация — его изменение,
> а эволюция — бесконечный процесс поиска новых способов существования.

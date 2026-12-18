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
| [06-interface-gpui.md](docs/06-interface-gpui.md) | UI на GPUI, рендеринг мира, Genome Debugger, дизайн-токены |
| [07-evolution-analytics.md](docs/07-evolution-analytics.md) | Линия происхождения, виды, метрики, снапшоты, реплеи, аналитика |
| [08-roadmap-and-quality.md](docs/08-roadmap-and-quality.md) | Дорожная карта, критерии готовности, тестирование, риски |
| [09-references.md](docs/09-references.md) | Проекты-вдохновители и технические ссылки |
| [10-glossary.md](docs/10-glossary.md) | Глоссарий терминов |
| [persistence-spec.md](docs/persistence-spec.md) | Персистентность: CAS, checkpoint-ы, retention, GC, `.vgs`, restore и ветвление |
| [protocol/save-format-v1.md](docs/protocol/save-format-v1.md) | Бинарные форматы v1: объект `.vgo`, контейнер `.vgs`, golden-фикстуры |
| [docs/adr/](docs/adr/) | Architecture Decision Records (принятые архитектурные решения) |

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

**Этап 0 — концепция, архитектура и каркас.** Документация и ADR зафиксированы,
workspace из 19 крейтов-заглушек и приложений создан, GPUI-оболочка собирается и
открывает статическое окно лаборатории. Симуляция и персистентность ещё не
реализованы — они расписаны по этапам и фазам P0–P4.

- [x] Концепция и документация
- [x] Архитектура с GPUI в роли визуальной оболочки
- [x] Спецификация персистентности, checkpoint-ов и форматов v1
- [x] Каркас workspace, GPUI 0.3 desktop-оболочка, `vitagene-core` (ID)
- [ ] Этап 1 — Foundation: headless-ядро и 10 000 клеток
- [ ] Этап 2 — GeneVM: клетки управляются только геномом
- [ ] Этап 3 — GPUI Lab: живая вертикальная связка «симуляция → экран»

## Структура репозитория

```text
Vitagene/
├── README.md
├── AGENTS.md
├── rust-toolchain.toml          # Rust 1.100.1 (требование GPUI 0.3)
├── Cargo.toml                   # workspace: crates/*, apps/desktop, apps/headless
├── docs/
│   ├── README.md
│   ├── 01-vision.md … 10-glossary.md
│   ├── persistence-spec.md
│   ├── protocol/save-format-v1.md
│   └── adr/
├── crates/                      # 19 крейтов (сейчас заглушки)
├── apps/
│   ├── desktop/                 # GPUI 0.3 визуальная оболочка
│   ├── headless/                # CLI (vitagene-headless)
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

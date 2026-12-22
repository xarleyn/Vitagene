# Документация Vitagene

Здесь собраны концепция, архитектура и рабочие спецификации проекта. Документы
написаны так, чтобы их можно было читать по отдельности, но связаны ссылками и
опираются на общий глоссарий.

Структура репозитория описана в [ADR-0028](adr/0028-workspace-domain-layout.md).
В [каталоге проверок](../qa/README.md) собраны команды для воспроизведения
экспериментов и сверки их с эталонами.

## Карта документов

| # | Документ | Назначение |
| --- | --- | --- |
| 01 | [vision.md](01-vision.md) | Идея, название, принципы, визуальная концепция, игровые режимы, итоговое видение |
| 02 | [architecture.md](02-architecture.md) | Границы системы, стек, GPUI-оболочка, цикл симуляции, детерминизм, крейты, производительность |
| 03 | [world-chemistry-metabolism.md](03-world-chemistry-metabolism.md) | Мир, поля, ресурсы, метаболизм, сохранение массы и энергии |
| 04 | [cell-and-genevm.md](04-cell-and-genevm.md) | Клетка, геном, GeneVM, ISA, мутации, отладчик, примеры генов |
| 05 | [multicellularity-and-intelligence.md](05-multicellularity-and-intelligence.md) | Связи, дифференцировка, морфогенез, сигнальные сети, продвинутые механики |
| 06 | [interface-gpui.md](06-interface-gpui.md) | UI на GPUI, UX-инварианты, слои данных, вьюпорт мира, Inspector MVP, визуальный язык |
| 07 | [evolution-analytics.md](07-evolution-analytics.md) | Линия происхождения, виды, метрики, снапшоты, реплеи, аналитика |
| 08 | [roadmap-and-quality.md](08-roadmap-and-quality.md) | Этапы разработки, критерии готовности, тестирование, риски |
| 09 | [references.md](09-references.md) | Проекты-вдохновители и технические источники |
| 10 | [glossary.md](10-glossary.md) | Термины и сокращения |
| 11 | [11-scientific-protocol.md](11-scientific-protocol.md) | Научный протокол эмерджентности: чек-лист, рубрика первого организма, эксперименты A/B/C, статистика, pre-registration, шаблон отчёта |
| 12 | [12-big-research-decisions.md](12-big-research-decisions.md) | Разбор `big_research.md`: что принято, что отклонено, что в бэклоге |
| — | [persistence-spec.md](persistence-spec.md) | Персистентность, checkpoint-ы, retention, GC, `.vgs`, restore, ветвление, фазы P0–P4 |
| 13 | [13-debugger-contract.md](13-debugger-contract.md) | Контракт Genome Debugger и Genome Lab v1: трасса, breakpoints, GeneVM, регуляция, сенсоры, действия, энергия, редактор/Compare/Sandbox |
| 14 | [14-nexus-decisions.md](14-nexus-decisions.md) | Разбор `Vitagene Nexus.md`: distribution-ready инварианты, что отложено/отклонено, карта N0–N10 → этапы |
| 15 | [15-synapse-decisions.md](15-synapse-decisions.md) | Разбор `Vitagene mcp.md` (Synapse): вердикт, SYN-0…SYN-7, карта возможностей v1, аудит чисел и анти-цели |
| 16 | [16-game-modes-and-scenarios.md](16-game-modes-and-scenarios.md) | Игровые режимы (9 из `01-vision`), Mode vs Scenario vs WorldConfig, онбординг без подыгрывания, связь с этапами 6–9 |
| 17 | [17-benchmark-harness.md](17-benchmark-harness.md) | Criterion-харнесс `vitagene-bench`, JSON-схема `vitagene.bench-report` v1, baseline и ограничения |
| 18 | [18-cell-vfx-animations.md](18-cell-vfx-animations.md) | Событийные VFX-анимации v1: атака, урон, смерть, `TRANSFER` по связи и нейронные сигналы; контракт эфемерных событий, тайминги, LOD, reduced motion, тесты и этапы |
| 19 | [19-biologist.md](19-biologist.md) | Биолог в OpenCode, управление открытым миром через MCP, подписки и парные опыты в отдельной лаборатории |
| 20 | [20-world-workshop.md](20-world-workshop.md) | Мастерская миров |
| 21 | [21-research-grid.md](21-research-grid.md) | Независимые серии миров, перенос заданий и слияние результатов |
| 22 | [22-evolution-tree.md](22-evolution-tree.md) | Продолжения из общей контрольной точки и сравнение ветвей |
| 23 | [23-network-genevm.md](23-network-genevm.md) | Один мир на нескольких компьютерах через SSH, сохранение и восстановление |
| 24 | [24-virtual-cluster.md](24-virtual-cluster.md) | Виртуальные узлы, задержки, повторы и диагностика отказов |
| 25 | [25-nexus-lan.md](25-nexus-lan.md) | Подключение компьютеров из игры, поиск по UDP, карта регионов и нагрузка |
| — | [isa-v1.md](isa-v1.md) | Нормативный справочник ISA v1: 45 инструкций, кодирование, семантика, faults, стоимость в `u`, ассемблер, наследование |
| — | [isa-v2.md](isa-v2.md) | Проект ISA v2 (ADR-0023, не реализовано): зарезервированные opcode 45..49 (`NOP/MOV/XOR/SHIFT/RAND`), version-aware план, открытые вопросы |
| — | [protocol/save-format-v1.md](protocol/save-format-v1.md) | Нормативный формат v1: `.vgo`, `.vgs`, реестр типов, golden-фикстуры |
| — | [protocol/sim-protocol-v1.md](protocol/sim-protocol-v1.md) | Wire-протокол Simulation Gateway v1: envelope, команды/запросы/события, `SimFrameV1` |
| — | [protocol/sim-protocol-v2-extensions.md](protocol/sim-protocol-v2-extensions.md) | Версионируемые расширения v2: внешние вмешательства (InjectGenome/ReplaceGenomeResetVm/EditEnvironment), actor/provenance, approvals, идемпотентность |
| — | [protocol/sim-protocol-v2-queries.md](protocol/sim-protocol-v2-queries.md) | Версионируемые query/DTO v2.1 (VIT-54): GetCellVm/GetField/GetOrganism/GetLineage/GetAnalytics/GetMilestones/GetBranches/GetTraceV2, ID-реестры, canonical wire, лимиты |
| — | [protocol/sim-protocol-v2-viewport.md](protocol/sim-protocol-v2-viewport.md) | Проект кадров вьюпорта v2 (VIT-101/ADR-0020): Keyframe/Delta/Page/Chunk/Sample, `FrameGapV2`, backpressure, additive к v1 Full |

## Исследования (`docs/research/`)

[Лазурная Бухта](adr/0036-filter-bay.md) ·
[Как Страж и Чистильщик переживают ядовитое пятно](research/filter-bay-results.md)

[Чернильная Лагуна](adr/0035-guarded-lagoon.md) ·
[Как уходят от укуса и кого задевает облако](research/guarded-lagoon-results.md)

[Дышащая Лагуна](research/breathing-lagoon-genomes.md) ·
[Экономика газов и пищи](adr/0034-breathing-lagoon.md) ·
[Что осталось от четырёх линий за 60 суток](research/breathing-lagoon-results.md)

| Документ | Назначение |
| --- | --- |
| [mcp-and-agent-host.md](research/mcp-and-agent-host.md) | Актуальная редакция MCP, `rmcp`, Agent Skills, MCP Apps; Local Headless vs Local Desktop Bridge; рекомендации для VIT-41 и ADR-0011 |
| [threat-model.md](research/threat-model.md) | Модель угроз: импорт `.vgs`/геномов, prompt injection, локальный IPC/MCP, capability/approval, DoS, секреты; таблица риск → мера → проверка |
| [parallel-determinism-design.md](research/parallel-determinism-design.md) | Dense SoA, batch GeneVM, Rayon с детерминированным слиянием, placement-independent `state_hash`, Virtual Cluster |
| [gpui-wgpu-viewport-spike.md](research/gpui-wgpu-viewport-spike.md) | GPUI 0.3 vs wgpu: offscreen → `RenderImage` readback, замеры 1080p/1440p, upstream/форк external texture |
| [visual-encoding.md](research/visual-encoding.md) | Визуальная кодировка клеток, связей, полей и событийных анимаций; не-цветовые каналы, GPUI 0.3 vs wgpu |
| [save-format-migration-vectors-v2.md](research/save-format-migration-vectors-v2.md) | Векторы миграции/совместимости сохранений v2 (`MIG-V2-00…10`), матрица reader/writer |
| [research-grid-experiment-catalog.md](research/research-grid-experiment-catalog.md) | Каталог pre-registered экспериментов Research Grid (память, хемотаксис, коллективное поведение, кооперация, стресс) |
| [agent-budget-quota-policy.md](research/agent-budget-quota-policy.md) | Модель квот/бюджетов агентов: единицы учёта, резервы, fair-share, durable sidecar-учёт |
| [protocol-compatibility-matrix.md](research/protocol-compatibility-matrix.md) | Матрица совместимости протоколов: клиенты × версии/сообщения, политика minor/major mismatch |
| [scenario-ecology-design.md](research/scenario-ecology-design.md) | Экологические сценарии этапа 6: хищничество, паразитизм, мутуализм, токсины, сезонность (без hardcode) |
| [benchmark-plan-10k-100k-1m.md](research/benchmark-plan-10k-100k-1m.md) | План бенчмарков 10k/100k/1M: матрица, метрики, методика, гейты, отчёт |
| [scalability-100k-1m-path.md](research/scalability-100k-1m-path.md) | VIT-101: прототип bounded capture на 100k (замеры/лимиты/`FrameGap`), GPU field compute no-go, пробелы 100k churn |
| [state-root-hash-v2.md](research/state-root-hash-v2.md) | Контракт StateRootHash v2 и полноты снапшот-схемы (VIT-68) |
| [economy-calibration.md](research/economy-calibration.md) | Экономическая калибровка v1: 192 release-прогона G0/G1, S1–S3, свет/нутриенты/тьма, пороги; P0-дефект аудита |
| [genome-visual-phenotype.md](research/genome-visual-phenotype.md) | Геномные визуальные признаки: кассета `PHN1` в noncoding, пигменты/толщина/форма стенки, мутации, рендер, DTO |
| [kin-recognition-and-swarm-identity.md](research/kin-recognition-and-swarm-identity.md) | Kin recognition и «свои/чужие»: текущие `SCAN KIN`/маркеры, KIN1-аллели, kin-aware SCAN/селекторы, семейные хищники и рой, green-beard/баланс |
| [kin-signaling-memory-and-cheater-defense.md](research/kin-signaling-memory-and-cheater-defense.md) | Отложенное: семейные сигналы/рецепторы, kin-память/шаблоны, феромонные поля, защита от green-beard/мимикрии, рекомендации adopt/reject/defer |
| [kin-recognition-scenarios.md](research/kin-recognition-scenarios.md) | Калибровка S9–S12: семейное хищничество, рой, green-beard mimic, порог родства; реальные прогоны и найденные блокеры |
| [selection-experiments.md](research/selection-experiments.md) | Нейтральные профили метрик карьеры/лидербордов, Парето-фронт без композитного балла, pre-registered эксперименты отбора и граница research-отбора с v2-интервенциями (VIT-144) |
| [lineage-explorer-evaluation.md](research/lineage-explorer-evaluation.md) | Критерии и методика проверки родословной клетки: миры, замеры такта/запросов/памяти/сравнения, детерминизм, сохранения и ручная приёмка (VIT-252/264) |

## Architecture Decision Records

| ADR | Решение | Статус |
| --- | --- | --- |
| [0001](adr/0001-gpui-as-visual-shell.md) | GPUI как визуальная оболочка; ядро не зависит от UI | Accepted |
| [0002](adr/0002-headless-deterministic-simulation.md) | Headless-ядро, фиксированный тик, детерминизм, отдельный sim-поток | Accepted |
| [0003](adr/0003-content-addressed-genomes-and-genevm.md) | Content-addressed хранилище геномов и безопасная GeneVM с учётом стоимости | Accepted |
| [0004](adr/0004-viewport-rendering-strategy.md) | Поэтапная стратегия рендеринга вьюпорта: GPUI-native → wgpu/внешняя текстура | Accepted |
| [0005](adr/0005-persistence-cas-and-vgs.md) | Персистентность: CAS + SQLite + portable `.vgs` v1 | Accepted |
| [0006](adr/0006-simulation-contract.md) | Контракт симуляции: tick 0/1, фазы, Q16.16, stateful RNG, ID | Accepted |
| [0007](adr/0007-isa-v1-kept-and-semantics.md) | Сохраняем ISA v1 (45 инструкций); семантика, faults, стоимость в `u` | Accepted |
| [0008](adr/0008-simulation-gateway-v1.md) | Simulation Gateway и wire-протокол v1; `SimFrame` ≠ `WorldSnapshot` | Accepted |
| [0009](adr/0009-economy-v1.md) | Экономика v1: `u = 1/256 E`, три реестра, реакции как данные | Accepted |
| [0010](adr/0010-distribution-ready-invariants.md) | Distribution-ready инварианты Nexus: plan-independent state_hash, канонические intents, тик/durable commit | Accepted |
| [0011](adr/0011-synapse-agent-access-and-skills.md) | Synapse: доступ агентов только через Simulation Gateway, provenance sidecar, проектные developer-skills | Accepted |
| [0012](adr/0012-external-interventions-and-provenance.md) | Внешние вмешательства и provenance v2: InjectGenome/ReplaceGenomeResetVm/EditEnvironment, approvals, durable idempotency, sidecar audit | Accepted |
| [0013](adr/0013-functional-phenotype-and-trait-economy.md) | Функциональная внешность и экономика признаков: стенка, пигменты, фотоповреждение, snapshot schema v3 | Accepted |
| [0014](adr/0014-contact-feeding-and-living-genesis.md) | Контактное питание и смешанное заселение (VIT-121) | Accepted |
| [0015](adr/0015-genome-editor-core-crates.md) | Headless-ядро редактора генома `vitagene-genome-editor` и UI-крейт `vitagene-ui-editor` | Accepted |
| [0016](adr/0016-detachable-genome-editor-window.md) | Отсоединяемое окно Genome Editor и единый `DesktopRuntime` / владение сессией | Accepted |
| [0017](adr/0017-conjugation-crossover-recombination.md) | Конъюгация/crossover через `EXCHANGE`/`INTEGRATE`, ремап HGT-пула, повторные события линии (VIT-112) | Accepted |
| [0018](adr/0018-vgen-v2-mutator-locus.md) | VGEN v2: наследуемый mutator locus, спектр мутаций и стоимость точности копирования (VIT-111) | Accepted |
| [0019](adr/0019-heritable-epigenome-and-oriented-division.md) | Наследуемый эпигеном, ориентированное деление и полярность (VIT-110) | Accepted |
| [0020](adr/0020-100k-viewport-capture-and-gpu-field-compute.md) | Масштабирование вьюпорта 100k–1M: bounded capture, версионированные кадры v2, GPU field compute no-go (VIT-101) | Accepted |
| [0021](adr/0021-cell-careers-and-leaderboards.md) | Карьеры клеток, scorecard-метрики и лидерборды (VIT-138/140/143) | Accepted |
| [0022](adr/0022-state-root-hash-v2-and-authoritative-schema.md) | StateRootHash v2 и полнота авторитетной схемы: логический корень, extension v12, age u64, u128/scoped instruction counters (VIT-34) | Accepted |
| [0023](adr/0023-protocol-vm-v2-candidates-disposition.md) | Диспозиция кандидатов Protocol/VM v2: schema-v2 Mutation event, Energy ledger query v2.3, memory watchpoints; ISA v2/VGEN v3/continuation отложены (VIT-29) | Accepted |
| [0024](adr/0024-mcp-autonomous-lab-control.md) | Автономный локальный MCP-контур лаборатории (control mode), auto-approve для MCP-миров, durable provenance/checkpoints | Accepted |
| [0025](adr/0025-event-driven-cell-vfx.md) | Событийные анимации клеточных взаимодействий (VFX v1): эфемерный поток событий, attack/damage/death/transfer/signal, reduced motion и лимиты | Accepted |
| [0026](adr/0026-kin-recognition-and-surface-identity-v2.md) | Kin recognition и surface identity v2: кассета `KIN1`, метрика родства, `SCAN`-слоты 8..15, selector flags, мутации/HGT, совместимость | Accepted |
| [0027](adr/0027-shared-gpui-ui-kit.md) | Общий GPUI UI kit `vitagene-ui-kit`: границы зависимостей, владение design tokens v0, примитивы и поэтапная миграция UI-крейтов (VIT-180) | Accepted |
| [0028](adr/0028-workspace-domain-layout.md) | Структура репозитория и границы зависимостей симуляции, исполнения и интерфейса (VIT-201) | Accepted |
| [0042](adr/0042-living-membrane.md) | Общая защита от укусов, сигнал об атаке и восстановление ткани после потери соседа | Accepted |
| [0050](adr/0050-compact-organism-history.md) | Компактная запись полных родословных в больших мирах и совместимость со старыми сохранениями | Accepted |
| [0051](adr/0051-wound-closure.md) | Стягивание краёв, доставка строительного материала и восстановление нескольких мест потери | Accepted |
| [0052](adr/0052-obstacle-contact.md) | Осязание стен и рифов, направление контакта и сохранение реакции | Accepted |
| [0053](adr/0053-circulation.md) | Кровообращение по живым связям, доставка энергии и вещества к месту дефицита | Accepted |
| [0054](adr/0054-virtual-cluster.md) | Детерминированная проверка виртуальных узлов одного мира | Accepted |
| [0055](adr/0055-research-grid.md) | Переносимый план независимых миров | Accepted |
| [0056](adr/0056-evolution-tree.md) | Парное сравнение продолжений одного мира | Accepted |
| [0057](adr/0057-network-genevm.md) | Параллельное исполнение GeneVM по SSH | Accepted |
| [0058](adr/0058-regional-physics.md) | Физика регионов, контакты через стыки и сведение сил | Accepted |
| [0059](adr/0059-regional-fields.md) | Расчёт полей по полосам сетки, потоки через границы | Accepted |
| [0060](adr/0060-lan-ui.md) | Подключение из игры и карта нагрузки | Accepted |
| [0061](adr/0061-lan-regions.md) | Обнаружение по UDP и назначение регионов через QUIC | Accepted |
| [0062](adr/0062-resident-regions.md) | Закрепление полос за ПК, хранение состояния и передача изменений | Accepted |
| [0063](adr/0063-expanding-world.md) | Расширение живого мира кольцами, ведущий в центре и сохранение обжитой территории | Accepted |
| [0067](adr/0067-cell-lineage-explorer.md) | Родословная клетки: карта рода, журнал, сравнение геномов и проверка промоторов (VIT-252) | Accepted |
| [0068](adr/0068-extinction-watch.md) | Последние клетки и итоговая летопись | Accepted |

## Соглашения

- **Статус документов.** Документы 01–10 — базовая спецификация; ADR фиксируют
  принятые изменения, `12`/`14`/`15` — разборы внешних черновиков, `persistence-spec`/
  `protocol/*` — нормативные форматы. Изменения архитектуры фиксируются в ADR.
- **Термины.** Английские имена сущностей (`GeneVM`, `GenomeId`, `SimBridge`)
  не переводятся; пояснения — в [глоссарии](10-glossary.md).
- **Ссылки.** Внешние ссылки и проверенные факты о технологиях — в
  [09-references.md](09-references.md); дата среза по GPUI — 2026-12-18.
- **Код в документах.** Примеры ассемблера GeneVM — иллюстративные; окончательный
  бинарный формат и ассемблер фиксируются в ADR/спеке на этапе 2.
- **Диаграммы.** Mermaid-диаграммы встроены в Markdown и не требуют внешних картинок.

## Быстрый маршрут для нового участника

1. [01-vision.md](01-vision.md) → [02-architecture.md](02-architecture.md).
2. [04-cell-and-genevm.md](04-cell-and-genevm.md) → [05-multicellularity-and-intelligence.md](05-multicellularity-and-intelligence.md).
3. [08-roadmap-and-quality.md](08-roadmap-and-quality.md) → взять задачу текущего этапа.

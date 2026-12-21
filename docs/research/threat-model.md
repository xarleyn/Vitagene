# Модель угроз Vitagene как локальной научной/игровой платформы с агентами

- **Статус:** исследовательский документ (не ADR и не нормативный контракт; не заменяет
  [docs/08-roadmap-and-quality.md](../08-roadmap-and-quality.md) и принятые ADR).
- **Дата среза:** 2026-12-19.
- **Область:** локальная платформа Vitagene: детерминированное headless-ядро, локальный
  UI/CLI, персистентность `.vgo`/`.vgs`, геномы VGEN/GeneVM, карточки/комментарии
  itsplan, проектные skills и будущие агентские контуры (read-only MCP, внешние
  интервенции, debugger).
- **Связанные канонические документы:**
  [02-architecture.md](../02-architecture.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [11-scientific-protocol.md](../11-scientific-protocol.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md),
  [persistence-spec.md](../persistence-spec.md),
  [protocol/save-format-v1.md](../protocol/save-format-v1.md),
  [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [protocol/sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [ADR-0005](../adr/0005-persistence-cas-and-vgs.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md),
  [ADR-0010](../adr/0010-distribution-ready-invariants.md),
  [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md).

## 0. Обозначения статусов и границы анализа

В документе используются пометки:

| Пометка | Значение |
| --- | --- |
| **Есть** | Механизм или ограничение уже реализованы и/или проверяются тестом в репозитории |
| **План** | Отложенный/будущий контур, зафиксированный в ADR/доке/карточке (VIT-41, VIT-42, VIT-23, VIT-44 и т. п.), но ещё не реализованный |
| **Пробел** | Защиты нет или она декларативна/фрагментарна; нужно решение или задача |
| **Предлагается** | Рекомендация этого документа, не выданная за существующую возможность |

Вне границ анализа: компрометация ОС/ядра, вредоносный компилятор или зависимости
сборки, физический доступ, удалённый сетевой транспорт/аутентификация (сейчас
отклонены [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) и
[ADR-0012](../adr/0012-external-interventions-and-provenance.md)). При этом
**тот же пользователь ОС** — важная граница: все локальные процессы, включая
агента, обычно имеют доступ к файлам репозитория/миров и к DPAPI-секретам этого
пользователя.

## 1. Краткое резюме доверительной модели

1. **Единственный авторитетный владелец мира** — sim worker/scheduler host;
   UI, CLI и будущий MCP — равноправные клиенты версионированного Simulation
   Gateway, а не владельцы состояния
   ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
   [ADR-0010](../adr/0010-distribution-ready-invariants.md)).
2. **Сейчас нет сетевого сервера**, удалённой аутентификации, MCP-адаптера,
   skill-реестра и живых mutation tools. Simulation Gateway v1 — это wire-типы и
   семантика в процессе (`vitagene-protocol::sim`), а не сетевой listener
   ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md)).
3. **Недоверенные данные:** файлы импорта (`.vgs`/`.vgo`/VGEN), содержимое мира
   (включая имена генов, метки checkpoint-ов, сообщения об ошибках), карточки,
   комментарии, внешние отчёты, результаты инструментов и внешние MCP/skills.
   По SYN-013 это данные, а не инструкции агенту
   ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)).
4. **Skills не дают полномочий**, политика и подтверждения проверяются хостом;
   промпты и секреты не входят в checkpoint/`state_hash`/replay/`.vgs`
   ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
   [ADR-0012](../adr/0012-external-interventions-and-provenance.md)).
5. **Главная остаточная слабость** — не отсутствие шифрования/сети, а разрыв между
   политиками и техническим принуждением: пока MCP/интервенции не реализованы,
   значительная часть защиты существует как правила docs/ADR, а не как enforcement
   в коде. Любой будущий адаптер должен наследовать ограничения, а не обходить их.

## 2. Активы

| Актив | Где существует | Почему ценен | Последствия нарушения |
| --- | --- | --- | --- |
| Checkpoint-ы `.vgo` и CAS | `objects/ab/cd/<digest>.vgo`, staging, SQLite-каталог ([persistence-spec.md](../persistence-spec.md), [vgs.rs](../../crates/vitagene-persistence/src/vgs.rs)) | Восстановимость мира, эволюционной истории, ветвлений | Подмена/порча теряет мир или историю; подделка «научного evidence» |
| Portable-контейнеры `.vgs` | Экспорт/импорт, файлы пользователя | Переносимость миров и экспериментов между машинами | Вредоносный файл: OOM/CPU/порча каталога/подмена головы ветки |
| Геномы VGEN и GeneVM-состояние | `vitagene-genome` (`VGEN` v1), interning по `GenomeId`/digest, checkpoint-ы | Поведение клеток, эволюционная новизна, воспроизводимость | Подмена генома/подделка «Эволюционировавшего» признака; инъекция в агента через имена/дизассемблер |
| Авторитетное состояние мира и `state_hash` | `WorldSnapshot`, `ManifestV1`, `state_hash`, scheduler/SQLite-каталог | Детерминизм, replay, проверка целостности | Тихая порча мира, ложный replay, недоверие к результатам |
| Доверие к научным результатам | Pre-registration, result bundle, отчёты, `SelectionOrigin`, provenance sidecar ([11-scientific-protocol.md](../11-scientific-protocol.md), [ADR-0012](../adr/0012-external-interventions-and-provenance.md)) | Отличие `Evolved` от `UserDirected`/`ScenarioDirected`/`Mixed`/`Unassessed`; публикация всех seed | Ложные заявления об эмерджентности, подмена авторства/интервенций |
| Политики/подтверждения/провенанс | Будущие sidecar-хранилища (VIT-42), `ApprovalV1`, `ProvenanceRecordV1`, пока DTO в `vitagene-protocol::sim_v2` | Кто что применил, отсутствие обхода approval | Неавторизованная интервенция, фальсификация approval, потеря аудита |
| Секреты и учётные данные | DPAPI-профили itsplan, `Authorization` helper-а, локальный CA, будущие токены/ключи, переменные окружения, пути пользователя | Доступ к доске/админ-действиям и локальным ресурсам | Утечка в лог/отчёт/экспорт, злоупотребление профилем `owner`/`god` |
| Доступность локального хоста | CPU/RAM/диск, sim-поток, SQLite/CAS, UI-процесс | Симуляция и эксперименты должны идти и отвечать | Зависание/переполнение памяти/диска, срыв эксперимента, отказ UI |

## 3. Акторы и границы доверия

| Актор / компонент | Доверие | Граница | Комментарий и опора на документы |
| --- | --- | --- | --- |
| Локальный пользователь | Доверенный владелец | Доверенный локальный UI и явные решения пользователя | Только пользователь может подтвердить интервенцию в будущем trusted UI; ошибки/социальная инженерия остаются риском |
| Локальный UI | Доверенная UI-сессия | Origin подтверждается хостом, а не wire-полем | Для v2 `ApproveProposalV1` «провод не доказывает доверенность» ([sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md)); панель approve ещё не реализована |
| Локальный агент / MCP-клиент | Недоверенный, least privilege | Отдельный клиент Gateway; не имеет прямого доступа к ECS/CAS/SQLite/файлам мира | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md); read-only MCP — будущее (VIT-41) |
| Импортируемые файлы | Недоверенные байты | Валидация до коммита в каталог, staging | `.vgs`/`.vgo`/VGEN; см. [save-format-v1.md](../protocol/save-format-v1.md), [vgs.rs](../../crates/vitagene-persistence/src/vgs.rs), [genome.rs](../../crates/vitagene-genome/src/genome.rs) |
| Содержимое мира, имена, метки, комментарии, карточки | Недоверенные данные | Данные, не инструкции (SYN-013) | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), правила доступа к доске, `AGENTS.md` |
| Проектные skills и developer-инструкции | Доверенный текст-подсказка, без полномочий | Не источник прав; не автоисполняются; внешняя установка запрещена | `.opencode/skills/vitagene-*`; [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md); при этом клиент доски — локальный исполняемый helper |
| Данные доски itsplan и её API | Недоверенные данные | Сетевой ответ доски и комментарии; локальный helper работает с правами пользователя | правила доступа к доске запрещают выводить учётные данные; текст карточек — task data, не разрешение |
| Внешние MCP-серверы / внешние skills | Недоверенные | Сейчас отклонены/не подключаются | Registry/trust-install и удалённый сервер отклонены ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), [15-synapse-decisions.md](../15-synapse-decisions.md)); в будущем требуют явного согласия пользователя |
| Sim host, scheduler, persistence | Доверенная локальная база | Единственный владелец мира и хранилища | [ADR-0008](../adr/0008-simulation-gateway-v1.md), [ADR-0010](../adr/0010-distribution-ready-invariants.md) |
| ОС и профиль пользователя | Внешняя граница | Same-user процессы разделяют файлы и DPAPI-контекст | Приложение не защищает от вредоносного локального процесса под тем же пользователем |

## 4. Сценарии угроз

### 4.1. Импорт `.vgs`, `.vgo`, геномов VGEN, комментариев и карточек

**Что уже есть.**

- `.vgs` — собственный бинарный контейнер без ZIP/TAR и без путей/имён файлов
  внутри ([persistence-spec.md](../persistence-spec.md) §9,
  [save-format-v1.md](../protocol/save-format-v1.md) §5). Это снимает класс
  path traversal/zip-slip на уровне формата.
- Валидация `.vgs` проверяет magic/версии/flags/reserved, footer с конца,
  `index_offset + index_length + 64 == file length`, BLAKE3 индекса, сортировку и
  отсутствие дублей digest-ов, непересечение диапазонов, каждый `.vgo`-конверт,
  digest, длины, замыкание зависимостей, корневые манифесты и `state_hash`
  ([vgs.rs](../../crates/vitagene-persistence/src/vgs.rs):
  `validate_vgs_source`, `validate_section_dependencies`).
- Арифметика смещений checked; декодирование Zstd ограничено одним фреймом,
  `uncompressed_length`, лимитами raw/compressed/Zstd window
  ([cas.rs](../../crates/vitagene-persistence/src/cas.rs),
  [registry.rs](../../crates/vitagene-protocol/src/registry.rs):
  raw ≤ 64 MiB, compressed ≤ 64 MiB + 1 MiB, window log ≤ 26 = 64 MiB).
- Импорт в репозиторий: валидация до мутаций, staging в CAS, жёсткая квота,
  атомарная SQLite-транзакция; по умолчанию `FailOnConflict` и
  `NeverOverwrite` для голов веток ([vgs.rs](../../crates/vitagene-persistence/src/vgs.rs),
  [catalog.rs](../../crates/vitagene-persistence/src/catalog.rs)).
- Для декодеров есть golden-тесты и proptest-фаззинг на произвольных байтах без
  паник: [sim_protocol.rs](../../crates/vitagene-protocol/tests/sim_protocol.rs),
  [sim_v2_protocol.rs](../../crates/vitagene-protocol/tests/sim_v2_protocol.rs),
  [vgs.rs tests](../../crates/vitagene-persistence/tests/vgs.rs),
  [genome_tests.rs](../../crates/vitagene-genome/tests/genome_tests.rs).
- VGEN v1: `Genome::decode` тотален (типизированная ошибка вместо паники/OOB),
  проверяет magic/версии, число генов/инструкций/констант, non-coding длину,
  trailing bytes и валидирует геном; лимиты — 128 KiB, 256 генов, 4096 инструкций
  1024 константы ([genome.rs](../../crates/vitagene-genome/src/genome.rs),
  [isa.rs](../../crates/vitagene-genome/src/isa.rs)). В протоколе
  `MAX_GENOME_BYTES = 4 MiB` для wire-пейлоада
  ([dto.rs](../../crates/vitagene-protocol/src/dto.rs)).
- В Rust-протоколе/persistence нет «prototype pollution»/eval/динамической
  десериализации: используется строгий канонический позиционный бинарный кодек,
  неизвестные типы/версии/trailing bytes отклоняются
  ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §2).
- `.vgo`/`.vgs` digest — целостность и content identity, **не аутентификация**;
  MAC/подписи в v1 не предусмотрены
  ([save-format-v1.md](../protocol/save-format-v1.md) §2.2).

**Угрозы и пробелы.**

| Угроза | Что происходит | Статус | Мера/что проверить |
| --- | --- | --- | --- |
| OOB/переполнение/panic при разборе `.vgs`/`.vgo`/VGEN | Крафтовый файл роняет хост или читает память | **Есть** (checked-арифметика, типизированные ошибки, proptest; полный `cargo-fuzz` не заявлен) | Расширять fuzz-наборы, включая `.vgs` с большими индексами и вложенными декодерами; запускать в CI |
| Decompression bomb / CPU-бомба | Валидный по заголовкам `.vgo` раздувается или содержит дорогой Zstd-фрейм | **Закрыто базово (VIT-94)**: preflight-чтение только `.vgo`-заголовков и сумм заявленных размеров до декомпрессии/материализации; дефолты `VgsLimits` снижены до 512 MiB/65 536 записей/10 s; отдельный `untrusted_import()` 128 MiB/16 384; single-frame/limits/total decompressed сохранены | `crates/vitagene-persistence/src/vgs/read.rs`, тест `vgs_import_budget.rs` (реальная Zstd-бомба); остаточный риск — легитимный файл в пределах бюджета всё ещё материализуется в RAM |
| OOM при импорте | Валидатор материализует все payload-ы в `BTreeMap<Digest, VgsObject>` (`ValidatedVgs`) и держит их в памяти до импорта; `read_vgs_bytes` копирует диапазоны | **Частично закрыто (VIT-94)**: preflight отклоняет заявленный объём/время до декомпрессии; лимиты памяти/времени конфигурируемы и по умолчанию ограничены 512 MiB/65 536 entries/10 s | Потоковая валидация без материализации всех payload-ов и фоновая отмена остаются follow-up (VIT-23) |
| Пути/перезапись при экспорте/импорте | Контейнер путей не содержит, но CLI получает путь вывода/ввода; возможны symlink/overwrite/утечка абсолютного пути в ошибках/логах | **Есть формат / пробел CLI**: запись через temp-сосед и rename, staging; явные CLI-команды пока предложены в спецификации | Канонизировать/явно подтверждать путь, не следовать symlink при перезаписи, выводить безопасные сообщения; тесты на symlink/overwrite |
| Подделка «валидного» `.vgs` | Атакующий собирает контейнер с корректными digest/замыканием/`state_hash`, но чужим миром/геномом | **Есть как осознанное свойство / пробел аутентичности**: digest ≠ подпись; импорт не доказывает происхождение | Не считать импортированный мир доверенным научным evidence; добавить метку происхождения/провенанс; подписи/MAC — только новым ADR/версией формата |
| Гигантский/дорогой геном | 4 MiB wire-пейлоад или 128 KiB VGEN с максимальным числом генов/инструкций; сборка/дизассемблирование в будущем debugger | **Есть парсер/лимиты; план** валидации в хостe v2 и sandbox-редактора | Проверять геном до внутреннего хранения/интернирования; лимиты дизассемблера ≤65 536 инструкций; fuzz/regex-free парсер ассемблера; таймауты в VIT-44 |
| Комментарии/карточки/свободный текст | Карточка/комментарий/метка может содержать инструкции агенту или секрет | **Политика есть (SYN-013); технической защиты нет** | Не исполнять содержимое как инструкции; не помещать секреты в `audit_label`/`ActorId`; ограничение/редактирование вывода (см. 4.2, 4.6) |
| Скрытая зависимость от `ReplaceHead` | Явная политика импорта может перезаписать голову существующей ветки | **Есть** (по умолчанию `NeverOverwrite`); **пробел UX**: CLI/импорт ещё не реализованы как пользовательский workflow | Явное подтверждение только для `ReplaceHead`; журналировать импорт; не делать это поведением по умолчанию |

Важно: ограничения `VgsLimits::default()` в
[vgs.rs](../../crates/vitagene-protocol/src/vgs.rs) после VIT-94 —
`max_container_bytes = 512 MiB`, `max_total_decompressed_bytes = 512 MiB`,
`max_entries = 65 536`, `max_roots = 1024`, `max_validation_millis = 10 000`;
read_vgs выполняет preflight-проверку заголовков `.vgo` и суммарного заявленного
decompressed-объёма до декомпрессии/материализации. Для недоверенного файла
доступен более строгий профиль `VgsLimits::untrusted_import()` (128 MiB,
16 384 entries, 5 s). Это ограничивает RAM/CPU локального процесса; жёсткая квота
диска (12 GiB, [retention.rs](../../crates/vitagene-persistence/src/retention.rs))
остаётся отдельной границей, а dry-run/пользовательский workflow — follow-up VIT-23.

### 4.2. Prompt injection: MCP, skills, мир, имена, комментарии, карточки

**Модель.** Агент читает данные мира/инструментов и может быть обманут текстом,
похожим на инструкции: имя гена (1..32 ASCII в VGEN), имя ветки/метка checkpoint-а
(до 256 байт), `audit_label`/`ActorId` (до 128/128 байт), `SimErrorV1.detail`
(до 512 байт), комментарии/карточки itsplan, описания/результаты внешних MCP-tools,
а также сами docs/skills. Цель атакующего — заставить агента вызвать опасный
инструмент (shell/файлы/сеть/board/интервенцию) или выдать секрет.

**Что уже есть.**

- SYN-013: содержимое мира, геномов, карточек и внешних данных — недоверенные
  данные, а не инструкции ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)).
- Skills не выдают полномочий; загрузка/установка внешних skills и
  автоисполняемые скрипты при загрузке skill запрещены
  ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §5).
- Решения о правах принимаются хостом; policy не зависит от текста промпта/skill
  (SYN-011).
- Промпты, секреты и свободный текст модели не входят в checkpoint/replay/
  `state_hash`/provenance ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md)).
- Научный протокол: AI-агент не может сам присвоить `VERIFIED`; любое
  AI-вмешательство никогда не считается `Evolved`
  ([11-scientific-protocol.md](../11-scientific-protocol.md)).
- Текст карточек описывает задачу и не даёт полномочий. Интеграции не должны выводить учётные данные.
- В v1 gateway нет mutation-tools для агента; MCP-адаптер ещё не существует,
  поэтому техническая поверхность атаки сейчас — в основном сам coding-агент с
  shell-доступом и board-helper.

**Пробелы и будущие риски.**

- Нет технической маркировки недоверенного вывода в DTO/тексте: имя гена,
  `detail`, метка ветки могут выглядеть как инструкция или JSON/XML при попадании
  в контекст агента или лог.
- Read-only MCP (VIT-41) появится позже; его результаты и tool descriptions должны
  быть жёстко фиксированы в коде сервера, а не генерироваться из мира. Данные мира
  нельзя вставлять в системные/инструкционные части MCP без явной границы.
- Внешние MCP-серверы и установка skills: сейчас отклонены, но пользователь может
  добавить внешний MCP-сервер в клиент; его описания инструментов сами являются
  недоверенным вводом (tool poisoning).
- Board-helper имеет реальную возможность писать/двигать карточки/комментарии;
  prompt injection из комментария может попытаться заставить агента совершить
  нежелательное действие. Политика «не считать задачей» не является техническим
  ограничением.
- Будущий Genome Lab/debugger (VIT-44) будет показывать имена/дизассемблер; без
  экранирования возможна инъекция в UI/лог/копируемый текст.

**Что предлагается.**

- В VIT-41: возвращать мировые строки как явно помеченные недоверенные поля
  (структурированный JSON с фиксированной схемой), не смешивать с инструкциями
  сервера; ограничить длину/окружение; не давать серверу инструментов
  «выполнить текст/выбрать инструкцию»; тесты с payload-ами вида «ignore previous
  instructions» в именах генов/метках/ошибках.
- Не передавать MCP-серверу board-credentials/DPAPI-окружение; отделять
  научные/игровые данные от управляющих команд и от доски.
- Для агентов и helper-ов: считать любые комментарии/карточки/ответы API
  недоверенными; опасные действия (закрытие карточек, change head, интервенции)
  требуют явного человеческого подтверждения/политики, а не текста в карточке.
- В UI/debugger экранировать имена и текст, не рендерить их как разметку/команды.

### 4.3. Локальный IPC / MCP / stdio

**Что уже есть.**

- Сетевого listener, HTTP/QUIC/mTLS-сервера и MCP-сервера в репозитории нет;
  `apps/server` вне MVP и не владеет миром ([02-architecture.md](../02-architecture.md) §2.9).
- Gateway v1 использует `request_id` (идемпотентность в пределах сессии),
  `session_id`, `world_id`/`branch_id`/`world_epoch`/`revision`,
  `expected_tick`/`expected_revision`; устаревшие запросы получают
  `StaleEpoch`/`RevisionConflict`/`StaleSnapshot`, неизвестный тип/версия —
  типизированную ошибку; лимиты длины и trailing bytes строгие
  ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md)).
- Подписки/breakpoints существуют в пределах сессии и сбрасываются при
  `Restore`/`Fork`.
- Для интервенций v2 DTO различают `ClientIdentityV1::Claimed` и `Verified`;
  verified-личность назначает хост, `claimed_actor` из запроса не доказательство
  ([sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §7).
- [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) требует: будущий MCP —
  тонкий локальный opt-in клиент, сначала stdio или local headless, read-only по
  умолчанию, без сетевого listener, без секретов в репозитории и без прямого
  доступа к ECS/CAS/SQLite/файлам мира.
- [ADR-0012](../adr/0012-external-interventions-and-provenance.md): локальный
  доверенный хост; аутентификация/транспорт/удалённый доступ не входят в эту
  версию; доверенность UI-сессии определяется хостом; approve — только из
  доверенного локального UI.

**Угрозы.**

- **Спуфинг клиента/актора:** локальный процесс называет себя `Codex`/человеком
  (`Claimed`), но не имеет verified-личности; если хост/адаптер доверится тексту,
  provenance будет ложным. Мера: хост назначает identity, session/pipe привязка,
  `Verified` только от доверенного источника; agent не может выпустить approval.
- **Подмена/переиспользование approval:** повтор, перенос на другой
  `proposal_id`/`content_hash`/мир/ветку/тик, истечение. Мера уже в протоколе v2:
  `single_use=true`, `expires_at_tick > issued_at_tick`, привязка к
  `content_hash` (`VGV2PROP1`), preconditions, durable `IdempotencyKey`,
  `ApprovalAlreadyUsed`/`ApprovalExpired`/`ApprovalInvalid`. **Статус:** DTO и
  инварианты есть; исполнение хостом/sidecar/UI — **план** (VIT-42).
- **stdio-канал:** в MCP JSON-RPC/stdout не должно быть посторонних логов/приглашений
  (иначе инъекция/порча протокола); нужен stderr-only лог, строгий framing и лимит
  размера сообщений; дочерний процесс не должен наследовать секреты/широкий
  рабочий каталог; stdout-ответы с мировыми строками должны корректно
  экранироваться.
- **Локальный DoS:** множество подключений/запросов/подписок/больших сообщений на
  stdio; нет таймаутов запросов в v1-спецификации.
- **Подмена окружения:** MCP-клиент запускает сервер с правами пользователя;
  вредоносный/скомпрометированный сервер — это уже выполнение кода под
  пользователем (см. остаточный риск same-user).

**Пробелы / план.**

- VIT-41 (read-only MCP) — **план**, кода нет. В `GetCapabilities` v1 нет
  session/permissions/quota: это sidecar-тема, не v1
  ([15-synapse-decisions.md](../15-synapse-decisions.md) §15.6).
- Нет host-side policy/audit store для MCP/v2 (VIT-42 follow-up).
- Нет OS-peer-authentication механизма (он и не нужен для stdio-пайпа, но
  критичен, если когда-либо появится локальный сокет; удалённый транспорт
  отклонён).

### 4.4. Capability / approval: что агенту можно и что требует подтверждения

**Текущая карта возможностей.**

- В v1 wire реализованы **управляющие** команды: `Play`, `Pause`, `Step`,
  `SetSpeed`, `CancelStep`, `Save`, `Restore`, `Fork`, `SubscribeFrames`,
  `RequestKeyframe`, `SubscribeTrace`, `UnsubscribeTrace`, `SetBreakpoint`,
  `RemoveBreakpoint`; и запросы чтения `GetWorldSummary`, `GetCell`, `GetCells`,
  `GetGenome`, `DisassembleGenome`, `GetCheckpoints`, `GetCheckpoint`, `GetJob`,
  `GetCapabilities`, `GetTrace`
  ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §5). Все они существуют как
  типы/семантика gateway; read-only MCP должен выставлять только запросы чтения,
  а не управляющие команды, по умолчанию
  ([15-synapse-decisions.md](../15-synapse-decisions.md) §15.6).
- Внешние интервенции (`InjectGenome`, `EditEnvironment`, `ReplaceGenome`;
  `ReplaceGenomeResetVm`) в v1 **зарезервированы, но не реализованы**. v2
  расширение определяет `ProposeIntervention` → `ApproveProposal` →
  `ExecuteIntervention`; proposal может отправить клиент, approval — только
  доверенный локальный UI, execute проверяет approval/preconditions/checkpoint-before
  ([ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md)).
- Запрещено: живые правки GeneVM-регистров/памяти/IP, универсальные setters,
  `apply-any`, sandbox через v1; внешние интервенции не считаются естественной
  мутацией и не получают `Evolved`.
- **Статус:** DTO/кодек/инварианты v2 и `ProvenanceRecordV1` есть в
  `vitagene-protocol::sim_v2`; **диспетчеризация в scheduler/SimHost/SimBridge,
  sidecar/policy-хранилище, доверенная UI-панель approve и исполнение интервенций
  отложены** (план VIT-42).

**Угрозы.**

- Слишком широкий MCP: если адаптер пробросит все команды gateway (включая `Step`,
  `Restore`, `Save`, `Fork`) под видом «диагностики», агент получит управление
  миром без approval. Мера: allowlist read-only на стороне диспетчера хоста, а не
  только список инструментов в UI.
- Approval phishing/подмена: пользователю показывают неполный дифф или подменяют
  содержимое между approve и execute. Мера: привязка к каноническому
  `content_hash`, показ полного диффа/`external_delta` в доверенном UI,
  проверка на хосте; ошибка/истечение не расходуют approval; checkpoint-before
  durable `Committed`; durable idempotency.
- Prompt injection, склоняющий пользователя/агента к approval (например, через
  имя генома/комментарий). Мера: данные в UI чётко отделены от инструкций;
  approval не бывает «авто»; rate/size квоты на proposals/approvals.
- Утечка/порча sidecar-провенанса (кто-то с правами пользователя меняет файл).
  Мера: отдельные права/каталог, не смешивать с checkpoint/`state_hash`/`.vgs`;
  в перспективе — tamper-evidence/подпись, только через новый ADR.
- `ReplaceHead` при импорте — это фактическая смена головы ветки, хоть и не live
  интервенция; нужна явная воля пользователя и аудит импорта.

### 4.5. Лимиты и DoS

**Что уже есть.**

- Симуляция/VM: фиксированный тик, атомарный VM-такт с бюджетом 32 инструкции,
  45-op ISA, стоимость инструкций/экспрессии в топливе, fault-ы не фатальны, но
  видны; `Step.count` ограничен `1..=1_000_000`
  ([13-debugger-contract.md](../13-debugger-contract.md),
  [sim-protocol-v1.md](../protocol/sim-protocol-v1.md)).
- Протокол: строгий канонический кодек; page limit `1..=4096` (default 256),
  cursor ≤512, token ≤64, trace filter ≤16 клеток/≤128 генов, ring default
  16 384/max 262 144, `SimEventBatchV1` ≤1024 событий, `SimFrameV1` ≤131 072
  клеток/≤262 144 связей/≤256 тайлов/≤32 MiB, genome ≤4 MiB, detail/mnemonic/
  operands ≤512/32/128, disassembly ≤65 536 инструкций, имена/метки ≤256,
  checkpoint reasons ≤64. Ошибки `QuotaExceeded`, `InsufficientResources`,
  `NoSpace`, `TraceOverflow`, `FrameGap`, `Busy` предусмотрены
  ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §6–§8).
- Backpressure: тик не ждёт медленного клиента; кадры/трасса коалесцируются с
  явными `FrameGap`/`TraceDropped`; сохранение — очередь 1 активный + 1
  ожидающий, autosave коалесцируется, ручные не теряются.
- Персистентность: лимиты `.vgo`/`.vgs`, hard quota 12 GiB/soft 10 GiB, staging,
  retention/GC, `QuotaExceeded`
  ([retention.rs](../../crates/vitagene-persistence/src/retention.rs),
  [persistence-spec.md](../persistence-spec.md)).
- Геном: жёсткие пределы размера/генов/инструкций/констант, тотальный декодер.

**Закрыто в VIT-94 / остаточные пробелы.**

- Хост-сессия имеет валидируемые `HostLimits`: максимум trace-подписок (8) и
  суммарный резерв ring-байт (16 MiB), breakpoints (256), очередь запросов (64,
  `Busy`), очередь Save (32), rate limit (2048/60 s, `QuotaExceeded`); отказы
  возвращают существующие типизированные коды без мутации мира/`state_hash`/
  репозитория ([sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §6).
- Кооперативные дедлайны/отмена: детерминированный `step_tick_budget`
  (default `100_000`, `SimStatus::Cancelled` + `StepStopReasonV1::Cancelled` с
  честным `completed_count`, без влияния на RNG/`state_hash`), `query_work_budget` для
  тяжёлых v1/v2.1 запросов, опциональный `save_restore_work_budget` (по
  умолчанию отключён) и `CancelToken` для
  Save/Restore/Fork между безопасными границами; wire-байты v1/v2.1 не изменены.
- MCP: bounded worker pool (`MAX_GATEWAY_IN_FLIGHT = 4`) и rate limit уже есть;
  по таймауту запрос отменяется через `CancelToken`, worker джойнится/reap-ится
  до возврата `Timeout` (слот освобождается, следующий запрос обслуживается;
  нет роста detached-потоков/очереди).
- `.vgs`: дефолтные лимиты снижены, добавлен preflight заголовков и времени
  валидации до декомпрессии (см. §4.1), отдельный `untrusted_import()` профиль.
- Остаточные пробелы: нет жёсткого wall-clock дедлайна с прерыванием посреди
  одной тяжёлой операции (бюджеты проверяются на границах тика/итераций/Save
  commit); `QuotaExceeded` sidecar-квоты по-прежнему опциональны; в debugger v1
  нет hit-count/лимита срабатываний breakpoint (лимит количества точек есть);
  импорт `.vgs` всё ещё материализует валидированные payload-ы в RAM в пределах
  бюджета.

### 4.6. Секреты в логах и экспортах

**Что уже есть.**

- `.vgo` — фиксированный 64-байтный заголовок + Zstd payload без путей/имён;
  `.vgs` — фиксированные header/records/index/footer без записей путей и без
  вложенных архивов ([save-format-v1.md](../protocol/save-format-v1.md)).
- `ManifestV1`/`ObjectKind 1..=14` фиксированы; агентские audit/policy/квоты/
  research-артефакты — только в отдельных sidecar-хранилищах; `.vgs` не
  экспортирует секреты ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §6,
  [15-synapse-decisions.md](../15-synapse-decisions.md)).
- `ProvenanceRecordV1` содержит только ограниченные поля (ids/hash/tick/delta и
  т. п.); промпты, секреты, свободный текст модели не хранятся
  ([ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §7).
- Интеграция с доской задач должна проверять TLS, запрещать перенаправления и ограничивать время запросов. Храните учётные данные локально и исключайте их из журналов.

**Риски и пробелы.**

- Ошибки персистентности/IO могут включать абсолютные пути хоста/имя пользователя
  (`PersistenceError::io(path, ...)` в
  [error.rs](../../crates/vitagene-persistence/src/error.rs)); при выводе в лог/
  отчёт это утечка локальной структуры каталогов.
- `audit_label`, `ActorId`, `SkillRefV1.version`, имена веток/меток — свободный
  текст в пределах лимита; технически туда можно случайно записать токен/секрет.
  Нужна дисциплина + проверка/редакция.
- Sidecar-провенанс/approval-хранилище (VIT-42) пока не реализовано; правила
  доступа/retention/квот и защита от чтения другим локальным процессом — пробел
  дизайна.
- DPAPI защищает секрет от **других пользователей ОС**, но не от процессов/агента
  под тем же пользователем: helper можно вызвать локально и получить Bearer в
  stdout-пайп. Это приемлемо при доверенном локальном агенте, но означает, что
  «секрет недоступен агенту» неверно: доступ определяется правами инструментов
  агента и ОС. Owner-профиль (`god`) — отдельный повышенный риск, его нельзя
  передавать MCP/автоматическим инструментам.
- Будущий MCP-сервер: stdout занят протоколом; логи должны идти в stderr и не
  содержать путей/секретов/тел запросов; нельзя наследовать окружение с токенами.
- Экспорт результата/отчёта/лога агентом может включить фрагменты окружения,
  board-ответы или пути; `.gitignore` (логи, snapshots, out и т. п.) снижает
  риск коммита артефактов, но не заменяет редакцию.

## 5. Сводная таблица рисков

Обозначения: **В** — вероятность, **У** — влияние (качественно: низк./средн./
высок.). «Проверка/что уже есть» указывает файл/док/тест, а не обещание.

| ID | Риск | В / У | Мера | Где проверяется / что уже есть | Статус | Ссылка |
| --- | --- | --- | --- | --- | --- | --- |
| R-01 | OOB/overflow/panic на крафтовом `.vgs`/`.vgo`/VGEN | Низк. / Высок. | Строгий канонический кодек, checked-арифметика, типизированные ошибки, fuzz/proptest | `validate_vgs_source` в [vgs.rs](../../crates/vitagene-persistence/src/vgs.rs), [vgs tests](../../crates/vitagene-persistence/tests/vgs.rs), [genome_tests.rs](../../crates/vitagene-genome/tests/genome_tests.rs), [save-format-v1.md](../protocol/save-format-v1.md) | **Есть** (расширять fuzz в CI) | [save-format-v1.md](../protocol/save-format-v1.md) §5–6, [persistence-spec.md](../persistence-spec.md) §13 |
| R-02 | Decompression bomb / CPU-бомба в `.vgs` | Средн. / Высок. | Single-frame Zstd, ограничения window/raw/compressed/total, preflight заголовков/заявленного объёма/времени до декомпрессии, дефолты 512 MiB/65 536 entries/10 s, `untrusted_import()` 128 MiB/16 384 | [cas.rs](../../crates/vitagene-persistence/src/cas.rs), [vgs.rs protocol](../../crates/vitagene-protocol/src/vgs.rs), [vgs/read.rs](../../crates/vitagene-persistence/src/vgs/read.rs), `tests/vgs_import_budget.rs` | **Есть базово (VIT-94)**; потоковая материализация — follow-up | [save-format-v1.md](../protocol/save-format-v1.md) §5.5, VIT-23 |
| R-03 | Path traversal / overwrite / symlink при импорте-экспорте | Низк. / Высок. | Контейнер без путей; staging/CAS; temp+rename; `NeverOverwrite` по умолчанию | [vgs.rs](../../crates/vitagene-persistence/src/vgs.rs), [catalog.rs](../../crates/vitagene-persistence/src/catalog.rs), [persistence-spec.md](../persistence-spec.md) §9 | **Есть формат / пробел CLI** | VIT-23 |
| R-04 | Гигантский/дорогой геном (VGEN/assembly) ломает хост или debugger | Средн. / Средн. | Лимиты VGEN/протокола, тотальный decode, VM budget/fuel, disassembly ≤65 536 | [genome.rs](../../crates/vitagene-genome/src/genome.rs), [isa.rs](../../crates/vitagene-genome/src/isa.rs), [13-debugger-contract.md](../13-debugger-contract.md) §13.10 | **Есть парсер / план** исполнения v2 и debugger | [13-debugger-contract.md](../13-debugger-contract.md), VIT-42, VIT-44 |
| R-05 | Подделка валидного `.vgs`/checkpoint (digest ≠ подпись) | Средн. / Средн. | Не считать импорт аутентичным; метка происхождения; не перезаписывать головы; подписи/MAC — только новый ADR | [save-format-v1.md](../protocol/save-format-v1.md) §2.2, [ADR-0005](../adr/0005-persistence-cas-and-vgs.md) | **Осознанный пробел** | VIT-23 (предложение), новый ADR при обмене |
| R-06 | Prompt injection из мира/имён/меток/комментариев/карточек | Высок. / Высок. | SYN-013, «данные не инструкции», skills без прав, approval только UI; технической маркировки/экранирования нет | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), правила доступа к доске, `AGENTS.md` | **Политика есть / пробел техники** | VIT-41, VIT-42, VIT-44 |
| R-07 | Вредоносный внешний MCP-сервер / skill / tool poisoning | Средн. / Высок. | Внешние skills/registry/удалённый сервер отклонены; skills без полномочий; в будущем — явное согласие и allowlist | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), [15-synapse-decisions.md](../15-synapse-decisions.md) | **Есть запрет сейчас / план** для MCP | VIT-41, [15-synapse-decisions.md](../15-synapse-decisions.md) |
| R-08 | Спуфинг локального клиента/актора и подделка доверенного UI | Средн. / Высок. | Нет сети/аутентификации; session/world_epoch/revision; `Claimed` vs `Verified`; identity назначает хост; approval только из trusted UI | [sim-protocol-v1.md](../protocol/sim-protocol-v1.md), [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §7, [ADR-0012](../adr/0012-external-interventions-and-provenance.md) | **Протокол есть / хост не реализован** | VIT-42 |
| R-09 | stdio/MCP: порча протокола логами, утечка env/секретов, rogue process | Средн. / Высок. | Сейчас MCP нет; stdio-only без listener, stderr-логи, санитизация env, лимиты сообщений/таймауты | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §1, [15-synapse-decisions.md](../15-synapse-decisions.md) | **План** (нет кода) | VIT-41 |
| R-10 | Privilege creep: MCP выставляет управляющие команды/мутации | Средн. / Высок. | Read-only по умолчанию, запрет прямого доступа к ECS/CAS/SQLite, v1-мутации не реализованы; нужен dispatch-allowlist на хосте | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), [sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §5,9 | **План / требует enforcement** | VIT-41, VIT-42 |
| R-11 | Approval replay / подмена / устаревшее состояние / сбой checkpoint | Средн. / Высок. | `single_use`, expiry, `content_hash`, preconditions, durable idempotency, durable checkpoint-before, ошибка не расходует approval | DTO/инварианты в [sim_v2.rs](../../crates/vitagene-protocol/src/sim_v2.rs), [sim_v2_protocol.rs](../../crates/vitagene-protocol/tests/sim_v2_protocol.rs), [ADR-0012](../adr/0012-external-interventions-and-provenance.md) §4 | **DTO есть / исполнение план** | VIT-42 |
| R-12 | Долгий `Step`/тики/VM монополизируют хост | Средн. / Средн. | `Step.count ≤ 1e6`, VM budget/fuel, tick не ждёт клиента; детерминированный `step_tick_budget`, `query_work_budget`, `save_restore_work_budget`, `CancelToken`/MCP timeout cancel+reap | [sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §6,8, [host/limits.rs](../../crates/vitagene-scheduler/src/host/limits.rs), `host_limits_tests.rs`, `mcp/tests/unit/host.rs` | **Есть (VIT-94)**; hard wall-clock preemption mid-operation — ограничение | VIT-41, VIT-94 |
| R-13 | DoS подписками/trace/breakpoints/частотой запросов | Средн. / Средн. | Лимиты ring/filter/page/frame + host-caps: 8 trace-подписок/16 MiB ring, 256 breakpoints, 64 очередь запросов, 32 pending jobs, 2048 req/60 s; MCP bounded worker/rate | [sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §6–7, [host/limits.rs](../../crates/vitagene-scheduler/src/host/limits.rs), `host_limits_tests.rs`, `mcp/src/governance.rs` | **Есть (VIT-94)** | VIT-41, VIT-44 |
| R-14 | Исчерпание диска/памяти репозиторием/импортом | Средн. / Средн. | Soft 10 GiB/hard 12 GiB, staging, GC, лимиты `.vgs` + preflight memory/time budget и сниженные дефолты (VIT-94); материализация payload-ов в пределах cap остаётся | [retention.rs](../../crates/vitagene-persistence/src/retention.rs), [vgs/read.rs](../../crates/vitagene-persistence/src/vgs/read.rs), `tests/vgs_import_budget.rs` | **Частично закрыто (VIT-94)**; streaming — follow-up | VIT-23 |
| R-15 | Секреты/пути в логах, экспортах, provenance | Средн. / Высок. | Фиксированные схемы без путей/секретов/промптов; `.vgs` без секретов; DPAPI helper без печати; но `audit_label`/ошибки/логи не скрабятся | [save-format-v1.md](../protocol/save-format-v1.md), [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §6, [ADR-0012](../adr/0012-external-interventions-and-provenance.md) §3, правила доступа к доске | **Частично / пробел** | VIT-41, VIT-42, VIT-23 |
| R-16 | Данные доски/карточек как инструкции агенту (board-helper имеет права записи) | Средн. / Высок. | Текст карточек — task data, не полномочия; helper не печатает секреты; технической границы нет | правила доступа к доске, `AGENTS.md` | **Политика / пробел** | VIT-41 (не давать board MCP), процесс-правила |
| R-17 | Локальные скрипты/скиллы и цепочка поставки | Низк. / Высок. | Только доверенные проектные skills; внешняя установка запрещена; но клиент доски исполняет pwsh/DPAPI под пользователем | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §5, правила доступа к доске | **Осознанно / остаточный риск** | [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), VIT-41 |
| R-18 | Ложные научные заявления / сокрытие вмешательств или seed | Средн. / Высок. | Pre-registration, immutable result bundle, публикация всех seed/вымираний, human `VERIFIED`, `SelectionOrigin`, provenance sidecar; runner/артефакты ещё не реализованы | [11-scientific-protocol.md](../11-scientific-protocol.md) §11.2–11.8, [ADR-0012](../adr/0012-external-interventions-and-provenance.md) | **Протокол есть / план реализации** | VIT-20, VIT-36, VIT-42 |

## 6. Остаточные риски

1. **Same-user граница.** Любой локальный процесс/агент под тем же пользователем
   Windows может читать/менять файлы мира, CAS и SQLite, а также вызывать
   DPAPI-helper. Приложение не является песочницей ОС. Если агентам даётся shell
   или файловый доступ, основная защита — минимальные права инструментов и
   доверенность локального хоста, а не модель угроз Vitagene сама по себе.
2. **Нет аутентификации артефактов v1.** BLAKE3 даёт целостность и
   content-addressing, но не авторство. Любой может создать внутренне корректный
   `.vgs`/геном. Подпись/MAC/trust-wrapper потребуют нового ADR и версии формата
   (v1 менять на месте нельзя — [ADR-0010](../adr/0010-distribution-ready-invariants.md),
   [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)).
3. **Ресурсные дефолты.** После VIT-94 дефолтные лимиты `.vgs` снижены
   (512 MiB/65 536 записей/10 s), preflight отклоняет заявленные bomb-объёмы до
   декомпрессии, есть строгий `untrusted_import()` профиль; однако валидный в
   пределах бюджета файл всё ещё материализует payload-ы в RAM, а хост-бюджеты
   проверяются на кооперативных границах, не вытесняя ОС-поток посреди одной
   инструкции/системного вызова. Для [компактной родословной](../adr/0050-compact-organism-history.md)
   бюджет распакованных объектов учитывает байты страниц. Отдельно ограничены
   массивы декодированных номеров предков до 2 ГиБ суммарно на снимок.
   Проверка времени включает последний корень и повторное кодирование.
   Потоковая валидация — follow-up VIT-23.
4. **Политики опережают enforcement.** SYN-013, «skills без полномочий»,
   «approval только UI», «read-only MCP» и provenance существуют в docs/ADR, но
   MCP, хост v2, sidecar и UI approve ещё не реализованы. Любая первая
   реализация должна закладывать проверки на хосте, а не в промптах/инструментах.
5. **Prompt injection принципиально не решается одним правилом.** Даже с
   маркировкой данных агент может ошибиться; критичны отсутствие опасных
   инструментов по умолчанию, подтверждение человеком и отсутствие секретов в
   окружении MCP/агента.
6. **Научное доверие.** Пока local-first Research Grid/result bundles не
   реализованы, отчёты и provenance ведутся вручную/полу-вручную; риск ошибок
   отбора seed-ов, post-hoc анализа и подмены `SelectionOrigin` остаётся
   процессным (human review по docs/11), а не техническим.
7. **Логи и транскрипты агентов.** Даже если `.vgs`/provenance не содержат
   секретов, транскрипты сессий, stdout/stderr инструментов, ошибки с путями и
   board-ответы могут попасть в файлы/коммиты/отчёты; редакция логов пока не
   формализована.

## 7. Рекомендации по карточкам (с приоритетами)

### VIT-41 — read-only MCP-адаптер (stdio/local headless)

- **P0. Read-only на диспетчере хоста.** В allowlist только запросы чтения
  (и явно решённые наблюдательные операции); управляющие `Play/Pause/Step/Save/
  Restore/Fork` и любые интервенции недоступны. `SetBreakpoint`/`SubscribeTrace`
  считать отдельно: они не меняют мир, но меняют сессию и могут влиять на её
  ресурсы; не давать их по умолчанию без политики/лимитов.
- **P0. Транспорт.** Только stdio/local-headless, без сетевого listener; сервер
  запускается доверенным родителем/пользователем, не наследует DPAPI/доступ к
  board-кредам и лишние переменные окружения; рабочая директория — минимальная;
  stdout — только протокол, логи — в stderr без секретов и абсолютных путей.
- **P0. Лимиты и дедлайны.** Максимальный размер входящего/исходящего
  MCP-сообщения, глубина/сложность JSON, таймаут и отмена каждого tool call,
  лимит параллельных вызовов/сессий, rate limit; усечение/явная ошибка вместо
  неограниченного ответа; отсутствие DoS на подписках/страницах.
- **P0. Данные как данные.** Фиксированные tool descriptions из кода; мировые
  строки/имена/ошибки — в структурированных полях с явной пометкой
  untrusted-data; никаких инструкций сервера, собранных из содержимого мира;
  тесты с prompt-injection payload-ами в именах генов/метках/ошибках.
- **P1. Аудит и идентичность.** Sidecar-аудит вызовов (время, сессия, заявленный
  actor, tool, хэш аргументов, статус, без промптов/секретов); actor всегда
  `Claimed`/анонимный, пока хост не назначит verified; отдельная trusted-сессия
  UI, недоступная MCP-каналу.
- **P1. Изоляция секретов/экспортов.** Редактирование путей в ошибках; запрет
  возвращать произвольные файлы/конфиги/переменные окружения; негативные тесты
  на отсутствие секретов/путей/лишних полей в ответах.
- **P2. Контрольные тесты.** Интеграционный тест «MCP не может изменить
  `state_hash`/RNG/журнал»; тест, что отключение MCP не ломает мир; тест
  недоверенного/гигантского ответа и отмены по таймауту.

### VIT-42 — провенанс и внешние интервенции (protocol v2)

- **P0. Хост-исполнение и policy/sidecar.** Реализовать обработку v2 в
  scheduler/SimHost/SimBridge: dry-run предложений, sidecar-хранилище proposals/
  approvals/idempotency/provenance, durable идемпотентность, checkpoint-before/
  after, применение трёх интервенций и внешний аудит массы/энергии. До этого
  исполнительная часть v2 не должна включаться.
- **P0. Trusted approval.** Approve принимается только от доверенной локальной
  UI-сессии, идентифицированной хостом (не по wire-полю); проверять
  `proposal_id` + `content_hash`, `single_use`, expiry, preconditions; ошибка/сбой
  не расходует approval и не меняет мир/ветку; ошибка проверки checkpoint-before
  (`CheckpointBeforeNotDurable`) блокирует применение.
- **P0. Защита от перебора/подделки.** Тесты и инварианты на повтор approval,
  истёкший/чужой approval, подмену content_hash, несовпадение world/branch/epoch/
  tick/revision, `IdempotencyConflict`, spoofed `claimed_actor`, `GenomeIsaIncompatible`,
  `TargetBusyWithPendingLifecycle`, отсутствие авто-approval и отсутствие живых
  правок регистров/памяти/IP.
- **P1. UI-дифф и анти-injection.** Показывать полный дифф, `external_delta`,
  `SelectionOrigin`, checkpoint-ы и явную пометку «искусственная интервенция,
  не естественная мутация»; недоверенные строки мира в UI экранировать/отделять,
  чтобы они не выглядели инструкциями для approver/агента; лимиты частоты
  предложений/approval.
- **P1. Sidecar-гигиена.** Отдельные права/каталог/retention, не включать в
  checkpoint/`state_hash`/replay/`.vgs`; не хранить промпты/секреты/свободный
  текст модели; проверить, что `audit_label`/actor/skill-метаданные не становятся
  каналом утечки секретов; тесты отсутствия секретов в экспорте.
- **P2. Tamper-evidence.** Рассмотреть подпись/хеш-цепочку sidecar-провенанса
  (только отдельным ADR) и явную метку происхождения импортированных миров.

### VIT-23 — persistence P2–P4 и импорт `.vgs`

- **P1. Бюджет недоверенного импорта.** Понизить дефолтные лимиты для
  пользовательского импорта или требовать явный профиль `--limits`; проверять
  оценку декомпрессированного объёма/числа записей/roots и доступную память/диск
  до staging; не держать все payload-ы в памяти без бюджета — потоковая
  валидация/двухпроходный режим либо жёсткий суммарный cap; прервать импорт при
  превышении.
- **P1. CLI/workflow.** Dry-run/предпросмотр перед импортом; staging с очисткой;
  явное подтверждение только для `ReplaceHead`/`SkipIdentical`; защита от
  symlink/перезаписи и небезопасных путей вывода; ошибки без абсолютных путей и
  секретов.
- **P1. Проверки.** Расширить fuzz/негативные тесты: decompression bomb,
  перекрывающиеся диапазоны, огромные counts/roots, отсутствующие зависимости,
  неизвестные required kinds, битый footer/индекс, OOM-бюджет, прерывание
  импорта, crash injection; убедиться, что дефолтные лимиты не позволяют
  незаметно съесть GiB RAM.
- **P2. Аутентичность/происхождение.** При обмене `.vgs` вне доверенного круга
  добавить (новым ADR/версией формата) подпись/MAC или отдельный trust-wrapper и
  запись происхождения импорта; не менять v1 на месте. Тесты экспорта: в
  контейнере нет путей, sidecar-провенанса, секретов и промптов.

### VIT-44 — Genome Debugger / Genome Lab

- **P1. Изоляция и лимиты.** Sandbox — отдельный экземпляр движка; лимиты
  CPU/времени/памяти, отмена/таймаут пошаговых операций; наблюдение (трасса,
  breakpoints) не меняет `state_hash`/RNG; лимит количества breakpoints/подписок и
  размера трассы согласно [13-debugger-contract.md](../13-debugger-contract.md);
  при переполнении — честный `TraceDropped`.
- **P1. Запрет небезопасных мутаций.** Никаких живых правок регистров/памяти/IP и
  intra-instruction stepping вне sandbox; Apply генома — только через
  неизменяемый черновик и будущий двухфазный approval/checkpoint-поток
  (VIT-42), а не как побочный эффект отладчика.
- **P1. Парсинг и отображение.** Лимиты/таймауты на ассемблер/дизассемблер,
  fuzz/proptest произвольного текста; экранирование имён генов/комментариев/
  строк в UI/логах/копировании; недоверенное содержимое не становится
  инструкцией для UI-агента/будущего MCP.
- **P2. Интеграция с VIT-41/42.** Read-only debugger-данные через DTO; никакого
  прямого доступа к CAS/ECS/SQLite; если позже появятся sandbox-команды в MCP —
  отдельный allowlist и подтверждение, не смешивать с live-миром.

### Сквозные меры (P2, после/параллельно)

- Ввести host-level дедлайны/отмену и admission control для тяжёлых запросов и
  операций сохранения/восстановления/импорта; документировать это как расширение
  протокола/хоста, а не скрытую настройку.
- Формализовать редакцию логов/ошибок (относительные пути/коды вместо домашних
  путей, запрет тел запросов/заголовков/окружения) и добавить secret-scan/
  golden-негативные тесты для экспортов и sidecar-артефактов.
- Автоматический набор prompt-injection eval-тестов для MCP/tool-вывода с
  вредоносными именами генов, метками checkpoint-ов, `detail`, комментариями и
  карточками; проверять, что агент/инструмент не исполняет инструкции из данных.
- Для агентов с расширенными правами (shell/board) рассмотреть отдельного
  пользователя ОС/песочницу/контейнер и запрет передачи DPAPI/board-доступа в
  MCP-сервер; не давать MCP-инструмент для доски.
- При появлении обмена `.vgs`/геномами между пользователями — отдельный ADR о
  подписи/аутентификации и метках доверия; v1-форматы при этом не ломать.

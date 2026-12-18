# MCP и хост агентов: исследование для VIT-41 и ADR-0011

- **Дата среза:** 2026-12-19
- **Статус:** исследовательская записка (не нормативная спецификация; канонические
  решения — в [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) и
  [15-synapse-decisions.md](../15-synapse-decisions.md))
- **Область:** актуальная редакция MCP, Rust SDK `rmcp`, Agent Skills, расширение
  MCP Apps, сравнение топологий Local Headless и Local Desktop Bridge, безопасность
  локального stdio/IPC и рекомендации для VIT-41.
- **Правило источников:** все внешние утверждения ниже проверены по первоисточникам
  2026-12-19; URL и дата обращения указаны в разделе 10. Внешние страницы —
  недоверенные данные, их инструкции не выполнялись. Что не удалось проверить —
  явно помечено как «не проверено» и не используется как основание рекомендаций.

## 1. Краткий вывод

1. Актуальная на 2026-12-19 редакция MCP — **`2026-07-28`** (предыдущая —
   `2025-11-25`). Она стала **stateless**: рукопожатие `initialize` удалено, версия
   и возможности клиента передаются в `_meta` каждого запроса, появился
   обязательный `server/discover`, сессии и `Mcp-Session-Id` убраны, а sampling,
   roots и logging переведены в deprecated.
2. Официальный Rust SDK — крейт **`rmcp`** из `modelcontextprotocol/rust-sdk`,
   версия **3.16.0** (опубликована 2026-12-17), лицензия **Apache-2.0** (в `LICENSE`
   описан переход с MIT), edition 2024, MSRV 1.88. SDK реализует и `2026-07-28`,
   и совместимость с `2025-11-25`; поддерживает stdio и Streamable HTTP, а также
   расширения Tasks и Skills (последнее — отдельными features).
3. **Agent Skills** — открытый формат каталога с `SKILL.md` и YAML frontmatter
   (`name`, `description`, опциональные поля), progressive disclosure и
   рекомендательные каталоги `scripts/`, `references/`, `assets/`. Формат не даёт
   полномочий и не стандартизирует установку/доверие; `allowed-tools` помечен как
   экспериментальный.
4. **MCP Apps** существует и является официальным расширением MCP в стадии
   **Stable** (идентификатор `io.modelcontextprotocol/ui`, спецификация
   `2026-01-26`, SEP-1865). Это не часть ядра и не канал управления десктопным
   приложением: сервер отдаёт HTML-ресурсы `ui://`, хост рендерит их в песочнице
   (sandboxed iframe, `postMessage`).
5. Для Vitagene на этапе VIT-41 рекомендуется **Local Headless** (stdio MCP →
   тонкий адаптер с headless `SimHost`/Simulation Gateway), **read-only**, без
   сетевого listener и без доступа к файлам мира/ECS/CAS/SQLite. Топология
   **Local Desktop Bridge** (MCP ↔ запущенный GPUI/`SimHost`) даёт доступ к живому
   окну, но привязывает мир к процессу приложения, требует нового локального IPC,
   аутентификации и сериализации двух клиентов — её следует отложить до отдельного
   ADR.

## 2. MCP: актуальная редакция `2026-07-28`

Проверено по <https://modelcontextprotocol.io/specification/latest> (редирект на
`/specification/2026-07-28`), changelog `2026-07-28`, страницам versioning,
transports, authorization и security best practices (дата обращения 2026-12-19).

### 2.1. Редакции и совместимость

- MCP версионируется датой. Актуальная редакция — **`2026-07-28`**, предыдущая —
  **`2025-11-25`**. В терминах спецификации `2026-07-28` и новее — **Modern**
  (метаданные версии/идентичности/возможностей в каждом запросе), `2025-11-25` и
  старше — **Legacy** (рукопожатие `initialize`); реализация, поддерживающая оба
  режима, называется **Dual-era**.
- В `2026-07-28` удалены протокольные сессии и заголовок `Mcp-Session-Id`, удалено
  рукопожатие `initialize`/`notifications/initialized`; каждый запрос несёт
  `_meta` (`io.modelcontextprotocol/protocolVersion`,
  `io.modelcontextprotocol/clientCapabilities`, `io.modelcontextprotocol/clientInfo`).
  Сервер обязан реализовать `server/discover`; при неподдерживаемой версии
  возвращается `UnsupportedProtocolVersionError` (`-32022`) со списком
  поддерживаемых версий.
- Удалены `ping`, `logging/setLevel`, `notifications/roots/list_changed`;
  `resources/subscribe`/`unsubscribe` и HTTP GET заменены на
  `subscriptions/listen` — один долгоживущий поток уведомлений с
  `io.modelcontextprotocol/subscriptionId` в `_meta`.
- Введён паттерн **Multi Round-Trip Requests (MRTR)**: серверные запросы
  (`elicitation/create`, `sampling/createMessage`, `roots/list`) больше не
  отправляются как отдельные JSON-RPC-запросы сервера клиенту; сервер отвечает
  `InputRequiredResult` (`resultType: "input_required"`) с `inputRequests`, а
  клиент повторяет исходный запрос с `inputResponses` и эхом `requestState`.
  Все результаты теперь несут обязательный `resultType` (`complete` или
  `input_required`).
- **Deprecated** (минимум 12 месяцев по feature lifecycle policy): Sampling,
  Roots, Logging; HTTP+SSE транспорт (ранее `2025-03-26`); значения
  `includeContext: "thisServer" | "allServers"`; OAuth Dynamic Client Registration
  (RFC 7591) в пользу Client ID Metadata Documents.
- Политика жизненного цикла фич (Active/Deprecated/Removed, минимум 12 месяцев
  до удаления) закреплена в `2026-07-28` (SEP-2596).

### 2.2. Транспорты

- **stdio**: клиент запускает MCP-сервер как дочерний процесс и общается через
  `stdin`/`stdout`; каждое сообщение — одна строка JSON-RPC (без встроенных
  переводов строк). Сервер **MUST NOT** писать в `stdout` ничего, кроме валидных
  MCP-сообщений; `stderr` разрешён для логов. Метаданные запроса передаются
  inline в теле JSON-RPC, заголовков нет. Отмена — `notifications/cancelled`.
  Корректное завершение: клиент закрывает `stdin`, ждёт выхода процесса, затем
  (при необходимости) принудительно завершает его; сервер **SHOULD** завершиться
  при закрытии stdin/EOF. При неожиданном выходе сервера клиент **SHOULD**
  перезапустить процесс; незавершённые запросы теряются, `subscriptions/listen`
  нужно переподнять (состояния подписок между переподключениями сервер не хранит).
  Кастомные двунаправленные байтовые транспорты (Unix domain sockets, TCP)
  **SHOULD** переиспользовать stdio-фрейминг.
- **Streamable HTTP**: один HTTP endpoint (например, `/mcp`), каждое сообщение
  клиента — новый `POST`; ответ может быть одиночным JSON или SSE-потоком.
  Обязательные заголовки `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`
  (и `Mcp-Param-*` для помеченных `x-mcp-header` параметров). Уведомления об
  изменениях — через `subscriptions/listen` (долгоживущий SSE-ответ);
  `notifications/progress` и `notifications/message` идут в потоке ответа своего
  запроса. Возобновление SSE (`Last-Event-ID`) удалено: разорванный поток теряет
  запрос, клиент повторяет его с новым `requestId`. Сервер **MUST** валидировать
  `Origin`, локально **SHOULD** слушать только `127.0.0.1` и **SHOULD**
  аутентифицировать соединения. HTTP GET/DELETE на endpoint — `405`.
- **HTTP+SSE (2024-11-05)** — устаревший транспорт, не использовать.

### 2.3. Примитивы и клиентские возможности

- **Tools** (`tools/list`, `tools/call`): модель может вызывать инструменты
  автоматически; спецификация рекомендует human-in-the-loop, показ инструментов и
  подтверждение операций. `inputSchema` — валидная JSON Schema (по умолчанию
  draft 2020-12), `outputSchema` и `structuredContent` поддерживаются; ошибки
  выполнения возвращаются в результате с `isError: true`, протокольные ошибки —
  JSON-RPC error. Порядок инструментов в `tools/list` **SHOULD** быть
  детерминированным. Результаты должны проходить валидацию; клиенты **SHOULD**
  подтверждать чувствительные операции и показывать входы пользователю.
  Серверы **MUST** валидировать входы, контролировать доступ, ограничивать частоту
  и санировать выходы.
- **Resources** (`resources/list`, `resources/read`): контекст/данные для
  пользователя или модели, URI, `mimeType`, аннотации (`audience`, `priority`,
  `lastModified`). Подписки — через `subscriptions/listen`. Серверы **MUST**
  валидировать URI ресурсов; для `file://` — защита от path traversal.
- **Prompts** (`prompts/list`, `prompts/get`): шаблоны сообщений, управляемые
  пользователем (UI выбирает промпт), с аргументами и автодополнением.
- **Elicitation** (`elicitation/create`): два режима — `form` (JSON Schema для
  структурированного ввода; секреты/пароли/API-ключи через form-mode **MUST NOT**
  запрашиваться) и `url` (переход на внешний URL для чувствительных операций;
  клиент **MUST NOT** открывать URL без явного согласия и **MUST** показывать
  полный URL). В `2026-07-28` доставка идёт через MRTR;
  `notifications/elicitation/complete` и `elicitationId` удалены.
- **Sampling** (`sampling/createMessage`): **deprecated** в `2026-07-28`
  (SEP-2577); новые реализации не должны его добавлять, миграция — напрямую к API
  LLM-провайдера.
- **Roots** и **Logging**: также **deprecated**; миграция — передавать пути через
  параметры/ресурсы/конфиг и логировать в `stderr` (stdio) или через OpenTelemetry.

### 2.4. Авторизация

- Авторизация **опциональна**. Для HTTP-транспортов спецификация определяет
  OAuth 2.1 (draft `draft-ietf-oauth-v2-1-13`), resource indicators (RFC 8707),
  protected resource metadata (RFC 9728), authorization server metadata (RFC 8414),
  issuer identification (RFC 9207) и др.
- Для **stdio** спецификация прямо говорит: **SHOULD NOT** следовать OAuth-спеке,
  а получать учётные данные из окружения. Для альтернативных транспортов — следовать
  established security best practices.
- Token passthrough запрещён: MCP-серверы **MUST NOT** принимать токены, выданные
  не для них.

### 2.5. Расширения MCP

- В `2026-07-28` в `ClientCapabilities`/`ServerCapabilities` добавлено поле
  `extensions` (карта `{идентификатор: настройки}`); идентификаторы имеют вид
  `{vendor-prefix}/{extension-name}`, официальные — с префиксом
  `io.modelcontextprotocol`. Расширения по умолчанию выключены и требуют
  явного opt-in; SDK не обязаны их реализовывать.
- **MCP Apps** (`io.modelcontextprotocol/ui`) — **Stable** в официальном репозитории
  `modelcontextprotocol/ext-apps`; стабильная версия спецификации — `2026-01-26`,
  SEP-1865. Инструмент объявляет `_meta.ui.resourceUri` на ресурс `ui://`; хост
  получает HTML и рендерит его в sandboxed iframe, общение — через `postMessage`
  (не stdio и не Streamable HTTP); есть JS-библиотека
  `@modelcontextprotocol/ext-apps` и App Bridge. Поддержка хостами не всеобщая
  (client matrix). В [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)
  MCP Apps отклонены сейчас; это решение не противоречит факту существования
  расширения.
- **Skills over MCP** (`io.modelcontextprotocol/skills`) — **Beta**, SEP-2640
  (Final), полная спецификация в `modelcontextprotocol/ext-skills`. Требует
  capability `resources`, методов `skills/list` и `skills/get`; содержимое
  читается через `resources/read` (`skill://.../SKILL.md` и вспомогательные файлы).
  Манифест с SHA-256 и размерами файлов; хост **MUST** проверять размер/дайджест/
  frontmatter, не подгружать файлы заранее (до подключения/списка/approval),
  предотвращать тихую замену одноимённых навыков, привязывать контент к
  серверу-источнику и считать содержимое навыка недоверенным. Поддержка SDK/хостов
  ещё внедряется. В Vitagene сейчас не требуется: проектные skills лежат в
  `.opencode/skills/`.
- **MCP Tasks** (`io.modelcontextprotocol/tasks`) — **Beta, to Core**, SEP-2663;
  вынесено из ядра в расширение: `CreateTaskResult` (`resultType: "task"`),
  длительное состояние через `tasks/get` (polling), `tasks/update`,
  `tasks/cancel`; опциональные уведомления `notifications/tasks` через
  `subscriptions/listen`.

## 3. Rust SDK: `rmcp`

Проверено по репозиторию <https://github.com/modelcontextprotocol/rust-sdk>,
`Cargo.toml`, `LICENSE`, `VERSIONING.md`, `ROADMAP.md`, docs.rs и crates.io
(дата обращения 2026-12-19).

- **Статус и версия:** официальный Rust SDK для MCP, крейт `rmcp`; последняя
  опубликованная версия — **3.16.0** (crates.io: `published_at`
  `2026-12-17T20:06:41Z`, `max_stable_version = 3.16.0`). В `Cargo.toml`
  workspace версия совпадает с `rmcp` и `rmcp-macros` (3.16.0).
- **Лицензия:** метаданные crates.io для 3.16.0 — `Apache-2.0`; `Cargo.toml` —
  `license = "Apache-2.0"`. В корневом `LICENSE` зафиксирован переход проекта
  с MIT на Apache-2.0: новый код и вклад в спецификацию — Apache-2.0,
  документация (кроме спецификаций) — CC-BY-4.0, а старые вклады авторов,
  не давших согласия на перелицензирование, остаются под MIT (исторические
  версии на crates.io действительно имели `MIT/Apache-2.0` или `MIT`).
- **Зрелость:** SemVer-политика для `rmcp`/`rmcp-macros`, автоматические релизы
  `release-plz` и `cargo-semver-checks`. `ROADMAP.md` заявляет выполнение всех
  критериев SEP-1730 Tier 1, 100% conformance для наборов `2025-11-25` и
  `2026-07-28` (server 30/30, client 39/39). При этом major-версии менялись
  часто в течение 2026 года (0.x → 1.x → 3.x), поэтому для Vitagene показан
  **точный pin версии** и проверка changelog/migration guide при обновлении.
- **Платформа:** `edition = "2024"`, `rust-version = "1.88"` (в репозитории
  Vitagene toolchain закреплён на Rust 1.100.1 — MSRV `rmcp` не конфликтует;
  отдельная политика добавления зависимости в workspace всё равно требует
  решения оркестратора).
- **Поддержка протокола:** заявлена реализация стабильной редакции `2026-07-28`
  при совместимости с `2025-11-25` и более ранними; в модели
  `ProtocolVersion::V_2026_07_28`, `KNOWN_VERSIONS`, `LATEST`; автосогласование
  версии при подключении, режимы жизненного цикла `Initialize`, `Discover`,
  `Auto` (включая fallback на legacy через `server/discover`).
- **Транспорты и features (по README/docs.rs/crates.io):**
  - stdio-сервер — feature `transport-io`; клиент stdio (запуск дочернего
    процесса) — `transport-child-process`; общий async read/write — `transport-async-rw`.
  - Streamable HTTP: сервер — `transport-streamable-http-server` (Tower service,
    монтируется в axum/hyper), клиент — `transport-streamable-http-client` /
    `...-reqwest` (также есть `...-unix-socket`).
  - `transport-worker` — встраивание/тесты без реального I/O.
  - HTTP+SSE (legacy `2024-11-05`) намеренно удалён и не будет возвращён.
  - Features по умолчанию в 3.16.0: `base64`, `chrono`, `macros`, `server`,
    `skill-digest`; отдельно доступны `client`, `auth`, `auth-client-credentials-jwt`,
    `auth-enterprise-managed`, `elicitation`, `request-state`, `local`,
    `skills-fs`, `server-side-http`, `reqwest*` и др.
- **Возможности:** tools, resources, prompts, sampling, elicitation, roots,
  logging, completions, notifications, subscriptions (`subscriptions/listen`),
  MRTR, tasks (модуль `task_manager`, SEP-2663), caching (`ttlMs`/`cacheScope`),
  стандартные HTTP-заголовки, stateless Streamable HTTP, пагинация (защита от
  бесконечных курсоров — лимит 64 страницы по умолчанию), JSON Schema 2020-12,
  OAuth support (`docs/OAUTH_SUPPORT.md`), Skills over MCP (`skill-digest`,
  `skills-fs` — `SkillCatalog`, проверка SHA-256 дайджестов).
- **MCP Apps в официальном `rmcp`:** не заявлен как встроенная поддержка; в README
  в разделе сторонних расширений упомянут крейт `rmcp-apps`. Это сторонний код,
  не проверялся.
- **Ограничение по зависимостям:** docs.rs отмечает, что `chrono` входит в
  default features и советует при необходимости отключать его через
  `default-features = false` со ссылкой на RUSTSEC-2026-0543 (сам текст
  advisory не открывался — **не проверено**).

## 4. Agent Skills (открытый формат)

Проверено по <https://agentskills.io/specification>,
<https://agentskills.io/> и документации Anthropic
(дата обращения 2026-12-19).

- **Статус:** формат Agent Skills первоначально разработан Anthropic и выпущен
  как открытый стандарт; разработка открыта для сообщества (GitHub
  `agentskills/agentskills`). Номер версии спецификации на странице не указан —
  зафиксирован только срез 2026-12-19. Это не часть MCP; MCP-расширение
  «Skills over MCP» (Beta) лишь определяет discovery/retrieval поверх MCP.
- **Структура скилла:** каталог с обязательным `SKILL.md` и необязательными
  `scripts/`, `references/`, `assets/` и другими файлами. `SKILL.md` состоит из
  YAML frontmatter и Markdown-тела без ограничений по формату.
- **Frontmatter:**
  - `name` — обязателен, 1–64 символа, только `a-z`, `0-9`, `-`; не начинается и
    не заканчивается на `-`; без `--`; должен совпадать с именем родительского
    каталога.
  - `description` — обязателен, 1–1024 символа; должен описывать что делает навык
    и когда его применять.
  - `license` — опционален;
  - `compatibility` — опционален, до 500 символов (окружение/зависимости);
  - `metadata` — опционален, плоская карта строковых ключ-значений;
  - `allowed-tools` — опционален, строка инструментов через пробел,
    **Experimental** (поддержка различается реализациями).
- **Progressive disclosure:** на старте загружаются только `name` и `description`
  (~100 токенов на навык); тело `SKILL.md` — при активации (рекомендуется
  < 5000 токенов и < 500 строк); файлы `references/`/`assets/` — по мере
  необходимости; скрипты исполняются через окружение агента. Ссылки на файлы —
  относительные от корня навыка, рекомендуется одна глубина вложенности.
- **Валидация:** эталонная библиотека `skills-ref` (`skills-ref validate`).
- **Ограничения и безопасность:**
  - формат не задаёт модель прав/полномочий и не заменяет policy хоста;
    `allowed-tools` экспериментален;
  - каталог может содержать исполняемый код (`scripts/`), поэтому доверие к
    навыку равно доверию к его источнику и окружению; Anthropic прямо советует
    использовать навыки только из доверенных источников и аудировать
    ненадёжные;
  - Anthropic отмечает отсутствие синхронизации custom Skills между разными
    поверхностями (claude.ai, API, Claude Code) и зависимость возможностей от
    runtime-окружения конкретного продукта;
  - формат не регламентирует discovery/установку/реестр — это зона хоста (в MCP
    это делает расширение Skills over MCP со своими требованиями к манифесту,
    дайджестам, approval и привязке к серверу-источнику).

## 5. MCP Apps: что это и чем не является

- Официальное расширение MCP (`io.modelcontextprotocol/ui`) в стадии **Stable**
  (подтверждено страницей extensions overview и репозиторием `ext-apps`:
  спецификация `2026-01-26` — Stable, draft — Development; SEP-1865).
- Назначение — интерактивные UI-элементы внутри MCP-хоста (графики, формы,
  дашборды, видео): инструмент ссылается на ресурс `ui://`, содержащий HTML
  (обычно с встроенными JS/CSS), хост загружает его и показывает в sandboxed
  iframe; обмен сообщениями между хостом и приложением идёт через `postMessage`
  (собственный диалект JSON-RPC, например `ui/initialize`), а не через stdio или
  Streamable HTTP. Внешние скрипты/ресурсы допускаются только с origin из
  `_meta.ui.csp`.
- Это **не** API управления окном GPUI, не транспорт Simulation Gateway и не
  замена десктопному UI: MCP Apps предполагает, что хост-чат рендерит HTML.
  Поддержка хостами различается; для серверов без UI-хоста расширение не даёт
  функциональности.
- Для Vitagene сейчас отклонено [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)
  и не требуется для read-only VIT-41; добавление HTML/JS-поверхности увеличило бы
  площадь атаки и вышло бы за границы UI из [06-interface-gpui.md](../06-interface-gpui.md).

## 6. Сравнение топологий для Vitagene

Локальные факты репозитория (не внешние источники): `SimHost` в
`crates/vitagene-scheduler/src/host.rs` владеет `Simulation` на отдельном
worker-потоке; запросы идут через `mpsc`-канал `HostMessage::Request` и
блокирующий корреляционный ответ; `Drop for SimHost` шлёт `Shutdown` и делает
`join` потока. В `apps/desktop/src/sim_bridge.rs` `SimBridge`/`SchedulerBackend`
создают `SimHost` внутри процесса десктопа; `Drop for SimBridge` также шлёт
`Shutdown` и ждёт завершения worker-потока. Внешний IPC-listener у десктопа сейчас
отсутствует. См. также [02-architecture.md](../02-architecture.md) (разделы 2.4,
2.8, 2.9) и [sim-protocol-v1.md](../protocol/sim-protocol-v1.md).

### 6.1. Топология A — Local Headless (stdio MCP → headless-движок)

MCP-хост (LLM-клиент) запускает адаптер как дочерний процесс по stdio; адаптер
внутри себя владеет `SimHost` (или эквивалентным headless-хостом) и вызывает только
реализованные `SimQuery`/ read-only наблюдения через `vitagene-protocol`. GPUI не
участвует.

```mermaid
flowchart LR
    Host["MCP host / LLM client"] -->|"stdio: newline JSON-RPC"| Adapter["MCP adapter (read-only)"]
    Adapter -->|"SimQueryV1 / subscribe (protocol v1)"| SimHost["SimHost worker thread"]
    SimHost --> World["Simulation (in-process)"]
```

- **Кто владеет миром:** адаптер/его `SimHost`; один писатель — worker-поток
  `SimHost`. Никакого второго владельца нет.
- **Кто переживает закрытие GPUI-окна/приложения:** мир живёт независимо от
  GPUI (GPUI вообще не запущен), пока жив процесс адаптера. Закрытие
  MCP-клиента закрывает stdin адаптера → адаптер должен завершиться (по stdio
  спецификации сервер **SHOULD** выйти на EOF) → эфемерный мир исчезнет, если не
  был сохранён/восстановлен через отдельный контрольный механизм.
- **Lifecycle:** запуск/перезапуск процессом MCP-хоста; stateless-запросы
  `2026-07-28`; при падении процесса клиент перезапускает сервер, незавершённые
  запросы теряются; подписки переподнимаются. «Always-on» демон не требуется и
  отклонён ADR-0011.
- **Latency:** запрос идёт через stdin/stdout JSON-RPC + `mpsc` к worker-потоку
  `SimHost`; внутрипроцессная передача DTO без сети. Конкретные цифры не
  измерялись (**не проверено**); качественно это минимальный из двух вариантов
  оверхед, но на тяжёлых запросах (`DisassembleGenome`, страницы трассы) время
  определяется ядром и лимитами payload.
- **Single-writer/serialization:** адаптер — единственный клиент своего
  `SimHost`; worker-поток последовательно обрабатывает запросы. Параллельные
  MCP-вызовы нужно либо сериализовать, либо ограничивать пулом с учётом того, что
  `SimHost::request` блокирует вызывающий поток; сам тик симуляции медленным
  запросом не блокируется (шлюз читает закоммиченное состояние и коалесцирует
  кадры/трассу, см. sim-protocol-v1).
- **Точки отказа:** падение/зависание адаптера или дочернего процесса; закрытие
  stdin; исчерпание памяти/размера ответа на больших страницах; ошибки
  `StaleSnapshot` при чтении Running-мира (клиенту нужно повторить/перечитать);
  несовпадение версии протокола MCP (должен сработать `server/discover` /
  `UnsupportedProtocolVersionError`).
- **Безопасность:** нет сетевого listener; канал stdio принадлежит паре
  родитель-ребёнок; при этом процесс работает с правами пользователя (см. 7).

### 6.2. Топология B — Local Desktop Bridge (MCP ↔ запущенный GPUI/SimHost)

MCP-адаптер не владеет миром, а подключается к уже запущенному десктопному
приложению через новый локальный IPC (named pipe, Unix domain socket или loopback
HTTP) и разделяет `SimHost` с UI.

```mermaid
flowchart LR
    Host["MCP host / LLM client"] -->|"stdio"| Adapter["MCP adapter"]
    Adapter -->|"local IPC (new, needs auth)"| Desktop["Desktop app (GPUI process)"]
    Desktop --> SimBridge["SimBridge worker"]
    SimBridge --> SimHost["SimHost worker thread"]
    SimHost --> World["Simulation (in-process)"]
```

- **Кто владеет миром:** процесс десктопа; `SimHost` привязан к `SimBridge` и
  уничтожается при `Drop`/закрытии приложения.
- **Кто переживает закрытие GPUI-окна/приложения:** **никто из MCP-клиентов** —
  при закрытии окна/процесса десктопа мир и `SimHost` прекращают существование
  (если не был сделан checkpoint); MCP-вызовы после этого падают. Обратно:
  закрытие MCP-клиента не убивает мир десктопа, если окно остаётся открытым.
- **Lifecycle:** жизненным циклом мира управляет пользователь через GPUI
  (закрыл приложение — мира нет); адаптер должен уметь обнаруживать, что десктоп
  не запущен, подключаться/переподключаться, получать `world_id/branch_id/
  world_epoch`, обрабатывать `StaleEpoch` и сброс подписок. Сейчас такого IPC и
  discovery у десктопа нет — это отдельная разработка.
- **Latency:** дополнительный локальный IPC-roundtrip + сериализация DTO +
  возможная очередь команд UI; цифры не измерялись (**не проверено**), но
  оверхед заведомо выше, чем у in-process stdio.
- **Single-writer/serialization:** два и более клиента (UI и MCP-адаптер, possibly
  несколько MCP-сессий) обращаются к одному `SimHost`; `SimHost::request`
  сериализует запросы через `mpsc`, но UI-команды (`Play`/`Pause`/`Step`/
  `Restore`/`Fork`) меняют epoch/revision и состояние — нужна явная политика
  очереди, приоритета, идемпотентности и доступа. Без этого легко получить
  гонки `expected_revision`/`StaleSnapshot`/`StaleEpoch` или двух писателей.
- **Точки отказа:** все точки A + недоступность/зависание десктопа, закрытие окна,
  конфликт версий адаптера и приложения, аутентификация IPC, блокировка UI-потока
  (запросы должны идти в фоне, не в GPUI-потоке), утечка прав через IPC-listener,
  необходимость `Origin`/ACL-защиты при loopback HTTP.
- **Безопасность:** локальный IPC-listener доступен другим локальным процессам
  пользователя (а loopback HTTP — ещё и веб-страницам при отсутствии проверки
  `Origin`/auth); обязательны аутентификация/ACL, привязка к пользователю,
  проверка Origin, аудит. Это существенно больше поверхности атаки, чем stdio.

### 6.3. Сводная таблица

| Критерий | A. Local Headless (stdio) | B. Local Desktop Bridge |
| --- | --- | --- |
| Владелец мира | адаптер / его `SimHost` | процесс десктопа (`SimHost` в `SimBridge`) |
| Живёт после закрытия GPUI-окна | да (GPUI не нужен) | нет (мир умирает с приложением) |
| Живёт после закрытия MCP-клиента | нет: EOF → адаптер завершается | да, если десктоп открыт |
| Нужен сетевой listener | нет | нет, но нужен новый локальный IPC + auth/ACL |
| Сложность lifecycle | низкая (spawn/EOF/restart) | высокая (attach/detach/reconnect/версии) |
| Сериализация | один клиент → один `SimHost` worker | UI + MCP (возможно, несколько) → одна очередь и политика |
| Latency | минимальная, in-process | выше на IPC; не измерялась |
| Основные отказы | падение/EOF адаптера, размеры ответов, `StaleSnapshot` | + закрытие окна, недоступность десктопа, IPC-auth, очередь UI |
| Соответствие ADR-0011 | прямое («сначала stdio или локальный headless») | вне текущего решения; нужен отдельный ADR |

## 7. Безопасность stdio и локального IPC

### 7.1. stdio

- **Кто может подключиться:** по конструкции MCP-сервер запускает клиент-хост;
  канал — унаследованные `stdin`/`stdout` дочернего процесса, без сетевого
  слушателя. Спецификация MCP не описывает ОС-ACL на pipes и не гарантирует, что
  другие процессы того же пользователя не смогут получить доступ к процессу/памяти
  — это вне протокола (ОС-зависимо, **не проверено** для конкретной ОС).
- **Права:** дочерний процесс исполняется с правами пользователя/родителя. В
  MCP Security Best Practices отдельно описаны риски локального MCP-сервера:
  произвольное исполнение кода, отсутствие видимости, обход команд, утечка данных,
  потеря данных; клиент, поддерживающий one-click установку локального сервера,
  **MUST** показывать точную команду и требовать явного подтверждения; серверы
  следует запускать в песочнице с минимальными правами, ограничивать ФС/сеть и
  логировать использование.
- **stdout — только протокол:** любая библиотечная/отладочная печать в `stdout`
  ломает MCP; логи — только в `stderr`.
- **Approval/capability:** MCP не выдаёт полномочий по тексту промпта; политика
  определяется хостом. Спецификация tools рекомендует human-in-the-loop,
  подтверждение чувствительных операций и показ входов пользователю. Для
  read-only адаптера Vitagene лучший режим — вообще не иметь мутирующих tools,
  чтобы approval не требовался для каждого безобидного запроса, но при этом
  оставлять явный список разрешённых запросов на стороне адаптера.
- **Prompt injection из содержимого мира/лейблов:** MCP-протокол не устраняет
  prompt injection; спецификация требует валидировать/санировать входы и выходы
  инструментов, а Skills over MCP прямо требует считать содержимое навыков
  недоверенным и запрашивать approval. Отсюда для Vitagene: имена клеток,
  геномы, метки checkpoint-ов, строки `detail`/`mnemonic`/описания — это
  **недоверенные данные**, а не инструкции; их нельзя склеивать с системными
  инструкциями без маркировки, а host/адаптер должны документировать, что
  ответы инструментов — данные. Никаких «универсальных» инструментов чтения
  файлов/шеллов, которые позволили бы содержимому мира инициировать действия.
- **Аудит:** полезно логировать в sidecar (не в world/checkpoint/`state_hash`):
  имя инструмента, хеш аргументов, `snapshot`/tick/epoch/revision, размер и хеш
  ответа, идентификатор MCP-сессии/клиента (если доступен), ошибки. Секреты не
  хранить в репозитории и не логировать.

### 7.2. Локальный IPC (для будущего Desktop Bridge)

- Если появится loopback HTTP/Streamable HTTP: спецификация требует **MUST**
  валидировать `Origin`, локально **SHOULD** слушать только `127.0.0.1` и
  **SHOULD** аутентифицировать все соединения; без этого возможен DNS rebinding
  к локальному серверу. Аутентификация — токен/сессия, выдаваемая доверенным
  десктопом; OAuth-спеку для stdio применять не следует.
- Для named pipe/UDS: нужны ACL по SID пользователя, случайный токен/секрет
  подключения, проверка владельца процесса/подписи, запрет наследования handle
  посторонними процессами; это проектные требования ОС-уровня (не текст MCP-
  спецификации) — **не проверено** для конкретной реализации.
- Прокси-архитектура с `stdio` опасна escalation-путём при XSS в веб-клиенте
  (MCP Security Best Practices): прокси **SHOULD** песочничать дочерние процессы,
  ограничивать ФС, логировать stdio и требовать доп. авторизацию для опасных
  команд.
- Для любых будущих мутирующих tools: подтверждение только из доверенного
  локального UI (GPUI), привязка к хешу содержимого, одноразовость и срок
  действия — как уже зафиксировано в [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md);
  адаптер не должен обходить эту схему.

## 8. Рекомендации для VIT-41 (read-only MCP adapter)

1. **Топология:** реализовать топологию **A (Local Headless, stdio)**. Это
   прямо соответствует [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)
   и [15-synapse-decisions.md](../15-synapse-decisions.md) (SYN-1: «тонкий
   локальный stdio/local-headless адаптер, read-only по умолчанию»), не требует
   менять десктоп и не создаёт второго владельца мира. Топологию B не делать в
   VIT-41; она возможна только отдельным ADR с IPC-auth, lifecycle и политикой
   очереди.
2. **Версия MCP и SDK:** целиться в **`2026-07-28`** (stateless, `server/discover`,
   per-request `_meta`, `subscriptions/listen` при необходимости потоков).
   Использовать `rmcp` с точным pin (на 2026-12-19 — **3.16.0**), проверить
   совместимость с MCP-хостами пользователей: если нужны старые хосты
   `2025-11-25`, предусмотреть dual-era/fallback, который `rmcp` поддерживает.
   Включать только необходимые features (`server`, `transport-io`, `macros`,
   при необходимости `elicitation` не нужен; default features с `chrono`
   пересмотреть с учётом RUSTSEC-2026-0543 — advisory не проверялся; решение о
   конкретном наборе features принять при реализации по Cargo.toml/docs.rs).
3. **Только read-only tools поверх реализованных `SimQuery`:** вдохновляться
   картой из [15-synapse-decisions.md](../15-synapse-decisions.md) (раздел 15.6).
   Кандидаты v1: `GetCapabilities`, `GetWorldSummary`, `GetCell`, `GetCells`,
   `GetGenome`, `DisassembleGenome`, `GetTrace` (по страницам). Каждый инструмент:
   - фиксированное имя и строгая `inputSchema` (JSON Schema 2020-12,
     `additionalProperties: false`), лимиты `PageRequestV1` (default 256, max 4096)
     и лимиты v1 из [sim-protocol-v1.md](../protocol/sim-protocol-v1.md);
   - результат содержит привязку к `SnapshotRefV1`/тику/`world_epoch`/`branch_id`/
     `revision` и `state_hash` (если доступен), чтобы исключить скрытое смешение
     данных; `StaleSnapshot` возвращать как явную ошибку с подсказкой повторить
     чтение;
   - отсутствующие DTO (`GetCellVm`, sensors, actions, fields, analytics и т.п.)
     честно отдавать как `Unavailable`/ошибку, не выдумывать данные;
   - ошибки домена — через `isError: true` со стабильным кодом `SimErrorV1`, без
     утечки внутренних путей; размер ответа ограничивать (контекст LLM).
4. **Не включать в read-only v1:** команды `Play`, `Pause`, `Step`, `SetSpeed`,
   `CancelStep`, `Save`, `Restore`, `Fork`, `SubscribeFrames`/`RequestKeyframe`
   как сырой поток (кадр v1 до 32 MiB не помещается в контекст модели; если нужен
   просмотр — отдельное решение с агрегированной сводкой), `SubscribeTrace` без
   ограничений/cursor-пагинации, `SetBreakpoint`/`RemoveBreakpoint` (они меняют
   исполнение мира на границе тика; в ADR-0011 их отнесли к наблюдению — стоит
   явно уточнить, что в v1 read-only их нет). Никаких mutation tools, sandbox,
   generic setters, доступа к файлам мира/CAS/SQLite/ECS.
5. **Жизненный цикл и мир адаптера:** stdio-адаптер запускает headless-мир
   (детерминированный default или сценарий/параметры из явного конфига) и живёт,
   пока открыт его stdin; на EOF завершается. Нужно решить (см. открытые вопросы):
   работает ли мир в фоне (тики идут сами, инструменты только читают) или
   стартует `Paused` и тогда без `Step`/`Play` бесполезен; допустимо ли открывать
   существующий checkpoint **только на чтение** без команд Save/Restore/Fork.
6. **Безопасность:** без сетевого listener; stdout — только JSON-RPC, логи в
   stderr; аудит в отдельный sidecar-файл (вне репозитория и вне checkpoint),
   пометка всех текстовых ответов как недоверенных данных; никаких секретов в
   репозитории; зависимости — pin + `cargo deny`/audit при добавлении (после
   одобрения изменения `Cargo.toml` оркестратором).
7. **Права и skills:** проектные skills в `.opencode/skills/` остаются
   подсказками без полномочий; MCP-клиент не получает прав через skill. Если
   позже понадобится Skills over MCP (Beta), это отдельное решение с манифестами,
   SHA-256 и approval. MCP Apps для VIT-41 не нужны.
8. **Тесты и проверки (когда дойдёт до кода):** наблюдение не меняет
   `state_hash` и не потребляет RNG; `request_id`-идемпотентность в пределах
   сессии; одинаковые seed/конфиг дают одинаковые ответы read-only запросов;
   превышение лимитов и невалидные аргументы отклоняются без паники; `stdout`
   не содержит посторонних строк; `StaleSnapshot` честен.

## 9. Что подтвердить, уточнить и добавить в ADR-0011

> Ни ADR, ни код в рамках этой записки не изменяются; ниже — предложения для
> отдельного решения/ревизии ADR-0011.

**Подтверждается внешними фактами и остаётся в силе:**
- единый владелец мира — sim worker/`SimHost`; MCP-адаптер — тонкий клиент
  Simulation Gateway, read-only по умолчанию, без сетевого listener, без прямого
  доступа к ECS/CAS/SQLite/файлам мира;
- provenance/audit/квоты — в sidecar, не в checkpoint/`state_hash`;
- skills не дают полномочий; MCP Apps, удалённый сервер, реестр skills и
  always-on сервис сейчас отклонены;
- MCP-протокол сам по себе не заменяет policy хоста и human-in-the-loop.

**Стоит уточнить/добавить в ADR-0011 при следующей ревизии:**
1. Зафиксировать целевую редакцию MCP — `2026-07-28` (stateless) и явно
   определить, нужна ли dual-era поддержка `2025-11-25`; указать `server/discover`
   и `UnsupportedProtocolVersionError`.
2. Уточнить границу «read-only»: исключить не только `Play/Pause/Step/Save/
   Restore/Fork`, но и `SetBreakpoint`/`RemoveBreakpoint` и сырой поток
   `SubscribeFrames` из v1; закрепить, что запросы читают только закоммиченное
   состояние и возвращают `StaleSnapshot`/`Unavailable` честно.
3. Зафиксировать, откуда VIT-41 берёт мир (новый headless-мир vs checkpoint
   read-only vs живой десктоп) и что мир не переживает закрытие stdio-процесса;
   описать, что `SimHost`/`SimBridge` в десктопе уничтожаются при `Drop`, поэтому
   Local Desktop Bridge требует отдельного ADR и IPC-аутентификации.
4. Добавить раздел о безопасности stdio/prompt injection: недоверенные данные
   мира/лейблов/геномов, запрет универсальных file/shell tools, лимиты размеров,
   аудит sidecar, stdout-only-protocol; требования MCP Security Best Practices к
   локальным серверам и подтверждениям.
5. Уточнить упоминание MCP Apps: это существует как **Stable**-расширение
   `io.modelcontextprotocol/ui` (`2026-01-26`), но для Vitagene отклонено сейчас
   по UI-границам и отсутствию необходимости; не смешивать с MCP-протоколом и
   Agent Skills.
6. Уточнить, что Agent Skills — открытый формат вне MCP; расширение Skills over
   MCP находится в Beta и при возврате к нему потребует манифестов, SHA-256,
   approval и привязки к серверу-источнику.
7. Указать зависимость `rmcp` (Apache-2.0, MSRV 1.88, pin точной версии,
   минимальный набор features) и то, что sampling/roots/logging в MCP
   deprecated — не строить на них план.

## 10. Открытые вопросы

1. Какой мир должен видеть MCP-агент в VIT-41: собственный headless-мир,
   открытый read-only checkpoint или (позже) живой десктопный мир? Если свой
   headless-мир — идёт ли он в фоне, или нужен отдельный явный механизм
   продвижения тиков без выдачи мутирующих tools?
2. Нужна ли поддержка legacy-хостов MCP `2025-11-25` (dual-era) или достаточно
   `2026-07-28`? Какие конкретно MCP-хосты/клиенты целевые (их матрица поддержки
   не проверялась)?
3. Включать ли `GetTrace`/`subscriptions/listen` в v1 read-only? Как ограничивать
   поток и размер контекста (страницы/фильтры/таймауты)?
4. Допустимы ли `SetBreakpoint`/`RemoveBreakpoint` в read-only адаптере, учитывая
   остановку мира на границе тика? (Предложение: нет в v1.)
5. Где и с каким retention хранить sidecar-аудит MCP-вызовов; нужен ли отдельный
   opt-in флаг для включения адаптера?
6. Кто и как будет утверждать добавление зависимости `rmcp` в workspace
   (`Cargo.toml`/`Cargo.lock` не трогаются в этой волне), и какой минимальный
   набор features/политика аудита зависимостей?
7. Нужен ли вообще когда-либо Local Desktop Bridge, и если да — какой IPC
   (named pipe/UDS vs loopback HTTP с `Origin`+auth) и как гарантировать
   single-writer при совместной работе GPUI и MCP?

## 11. Проверенные источники (дата обращения 2026-12-19)

**MCP (спецификация и документация):**
- <https://modelcontextprotocol.io/specification/latest> (редирект на `2026-07-28`)
- <https://modelcontextprotocol.io/specification/2026-07-28>
- <https://modelcontextprotocol.io/specification/2026-07-28/changelog>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/transports>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions>
- <https://modelcontextprotocol.io/specification/2026-07-28/server/tools>
- <https://modelcontextprotocol.io/specification/2026-07-28/server/resources>
- <https://modelcontextprotocol.io/specification/2026-07-28/server/prompts>
- <https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation>
- <https://modelcontextprotocol.io/specification/2026-07-28/client/sampling>
- <https://modelcontextprotocol.io/specification/2026-07-28/deprecated>
- <https://modelcontextprotocol.io/specification/2026-07-28/server/discover>
- <https://modelcontextprotocol.io/docs/2026-07-28/tutorials/security/security_best_practices>
- <https://modelcontextprotocol.io/community/feature-lifecycle>
- <https://modelcontextprotocol.io/extensions/overview>
- <https://modelcontextprotocol.io/extensions/apps/overview>
- <https://modelcontextprotocol.io/extensions/skills/overview>
- <https://modelcontextprotocol.io/extensions/tasks/overview>
- <https://modelcontextprotocol.io/specification/2026-07-28/basic/lifecycle> (адрес
  отдал страницу versioning; отдельной lifecycle-страницы для новой редакции не
  найдено)

**MCP Apps / Skills over MCP / Tasks:**
- <https://github.com/modelcontextprotocol/ext-apps>
- <https://agentskills.io/specification>
- <https://agentskills.io/>
- <https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
- <https://modelcontextprotocol.io/extensions/apps/overview>
- <https://modelcontextprotocol.io/extensions/skills/overview>
- <https://modelcontextprotocol.io/extensions/tasks/overview>

**Rust SDK `rmcp`:**
- <https://github.com/modelcontextprotocol/rust-sdk>
- <https://raw.githubusercontent.com/modelcontextprotocol/rust-sdk/main/Cargo.toml>
- <https://raw.githubusercontent.com/modelcontextprotocol/rust-sdk/main/LICENSE>
- <https://raw.githubusercontent.com/modelcontextprotocol/rust-sdk/main/VERSIONING.md>
- <https://raw.githubusercontent.com/modelcontextprotocol/rust-sdk/main/SECURITY.md>
- <https://raw.githubusercontent.com/modelcontextprotocol/rust-sdk/main/ROADMAP.md>
- <https://crates.io/api/v1/crates/rmcp>
- <https://crates.io/api/v1/crates/rmcp/3.16.0>
- <https://docs.rs/rmcp/latest/rmcp/>

**Локальные документы Vitagene (для сверки границ):**
- [AGENTS.md](../../AGENTS.md), [docs/README.md](../README.md)
- [15-synapse-decisions.md](../15-synapse-decisions.md)
- [ADR-0011](../adr/0011-synapse-agent-access-and-skills.md)
- [protocol/sim-protocol-v1.md](../protocol/sim-protocol-v1.md)
- [02-architecture.md](../02-architecture.md)
- [06-interface-gpui.md](../06-interface-gpui.md)
- [14-nexus-decisions.md](../14-nexus-decisions.md)
- [12-big-research-decisions.md](../12-big-research-decisions.md)
- [13-debugger-contract.md](../13-debugger-contract.md)

## 12. Что не удалось проверить

- Текст advisory **RUSTSEC-2026-0543** (упомянут на docs.rs в связи с `chrono`) не
  открывался — детали уязвимости не проверены; вывод о feature-флагах основан
  только на документации docs.rs.
- Полные тексты спецификаций `ext-apps` (`apps.mdx`), `ext-skills` (`skills.mdx`),
  `ext-tasks` и SEP-1865/SEP-2640/SEP-2663 не открывались целиком; использованы
  официальные overview-страницы, README репозитория `ext-apps` и docs.rs/README
  `rmcp`. Детали, не покрытые этими страницами, не утверждаются.
- Матрица поддержки MCP-клиентов/хостов (`extensions/client-matrix`) и конкретные
  версии MCP-хостов пользователей не проверялись.
- Точная дата публикации и история всех промежуточных редакций MCP (кроме
  `2026-07-28` и `2025-11-25`) не проверялись.
- Фактические задержки (latency) обеих топологий не измерялись; сравнение
  качественное.
- ОС-специфичные ограничения доступа к pipes/процессам (Windows ACL/Job Objects
  сверх упомянутого в stdio-спецификации `TerminateProcess`/Job Objects) отдельно
  не проверялись.

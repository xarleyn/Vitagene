# Модель бюджетов и квот для агентских Synapse/RESEARCH jobs

- **Статус:** исследование и предложение (код, схема sidecar и ADR ещё не
  созданы). Числа и имена ниже — **предложение** (`PolicyDefaultsV1`,
  sidecar-записи), если явно не указано, что это существующий факт кода.
- **Дата:** 2026-12-19
- **Карточка:** VIT-61
- **Назначение:** вход для VIT-41 (read-only MCP), VIT-42 (интервенции v2 и
  sidecar/provenance), VIT-65, Research Grid (VIT-36) и будущих
  Synapse/RESEARCH jobs.
- **Границы:** документ не меняет wire v1/v2, `ManifestV1`, `state_hash`,
  `ObjectKind 1..=14`, `.vgo`/`.vgs` v1, checkpoint/replay-журнал и не вводит
  новых крейтов/приложений. Бюджеты, политика, аудит и исследовательские
  артефакты — только в **sidecar-хранилищах** ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md),
  [ADR-0012](../adr/0012-external-interventions-and-provenance.md),
  [15-synapse-decisions.md](../15-synapse-decisions.md)). Промпты и секреты не
  учитываются и не хранятся.

## 1. Инварианты и опора на существующее

### 1.1. Что уже зафиксировано

- **Единый владелец мира и хоста.** Sim worker/`SimHost` — единственный
  авторитетный владелец состояния; MCP-адаптер и будущие Research jobs —
  клиенты/подчинённые хоста, а не владельцы мира
  ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md), раздел 1;
  `SimHost` в [host.rs](../../crates/vitagene-scheduler/src/host.rs)).
  Политика и квоты проверяются на хосте, а не в промпте, skill, клиенте или
  аргументах tool call.
- **Наблюдение не меняет мир.** Запросы/чтение не потребляют RNG, не входят в
  `state_hash` и не мутируют состояние. Бюджетные решения — инфраструктура
  хоста; они не попадают в симуляцию, checkpoint и replay.
- **Провенанс — sidecar.** `ProvenanceRecordV1` и `ClientIdentityV1`
  (`Claimed`/`Verified`) уже определены в
  [sim_v2.rs](../../crates/vitagene-protocol/src/sim_v2.rs) и
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §7.
  `ActorId`, `session_id`, `ProposalId`, `ApprovalReferenceV1`,
  `IdempotencyKey`, `content_hash` — внешние метаданные; они не входят в
  payload replay-журнала, checkpoint, `ManifestV1`, `state_hash` или
  `ObjectKind`.
- **Доступ к реальному хранилищу — только через хост.** Ни агент, ни MCP-адаптер
  не пишут в CAS/SQLite/файлы мира напрямую; `.vgs` не экспортирует секреты;
  удаление исследовательских артефактов не должно вредить checkpoint-ам
  ([ADR-0011](../adr/0011-synapse-agent-access-and-skills.md) §6).
- **Научный протокол уже знает стоп-условие «бюджет/квота».** В
  [11-scientific-protocol.md](../11-scientific-protocol.md) (§11.4–11.6)
  исчерпание бюджета/квоты — явное стоп-условие; прогоны и причины остановки
  должны быть честно отражены в отчёте/таблице seed'ов, а не скрыты.

### 1.2. Существующая модель retention/quota persistence (её не дублируем)

В `vitagene-persistence` уже есть квота **репозитория checkpoint-ов**, и она
остаётся авторитетной для CAS/SQLite/world-каталога:

| Существующий факт | Где | Значение |
| --- | --- | --- |
| `RepoLimits { soft_quota_bytes, hard_quota_bytes }` | [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | soft **10 GiB** (`DEFAULT_SOFT_QUOTA_BYTES`), hard **12 GiB** (`DEFAULT_HARD_QUOTA_BYTES`) |
| `StorageUsage` | [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | `logical_bytes`, `unique_raw_bytes`, `shared_bytes`, `physical_object_bytes`, `catalog_bytes`, `staging_bytes`, `overhead_bytes`, `physical_bytes`, `pressure` |
| `QuotaPressure` | [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | `Ok` / `SoftExceeded` / `HardExceeded` |
| `RetentionPolicy` | [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | последние 10 автосейвов на ветку, часовые 24 ч, дневные 7 д, недельные 4 недели, ≤20 незакреплённых milestone-ов, `protect_tagged = true` |
| Защита пинов | [persistence-spec.md](../persistence-spec.md) §7, [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | защищённые checkpoint-ы никогда не удаляются молча; превышение отражается как `protected_excess`/`QuotaPressure` |
| Жёсткая квота после записи | [retention.rs](../../crates/vitagene-persistence/src/retention.rs) | `enforce_hard_quota_after_write`: резерв `4 KiB + 256 B × объектов` каталога; ошибка `PersistenceError::QuotaExceeded { kind, required_bytes, limit_bytes }` |
| GC | [gc.rs](../../crates/vitagene-persistence/src/gc.rs) | grace period 24 ч (`DEFAULT_GC_GRACE_PERIOD_SECS`), staging max age 24 ч, активные leases пиннят объекты; удаляются только непомеченные объекты после grace |
| Ошибки wire | [sim-protocol-v1.md](../protocol/sim-protocol-v1.md) §5, [registry.rs](../../crates/vitagene-protocol/src/sim/registry.rs) | `SimErrorCode`: `QuotaExceeded = 13`, `InsufficientResources = 14`, `NoSpace = 15`, `Busy = 6`, `RequestIdConflict = 9`, `InvalidState = 1` |
| `SimV2ErrorV1` | [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md) §6 | `Core(SimErrorCode)` либо `Extension(SimV2ExtensionCode)`; расширение уже занимает коды `1..=10`, новые коды не добавляем без отдельного ADR |
| `JobStateV1`/`JobStatusV1` | [reply.rs](../../crates/vitagene-protocol/src/sim/reply.rs) | это статус **save-job** (`Queued`/`Writing`/`Committed`/`Failed`), а не job бюджета/исследования; его не переопределяем |

**Вывод.** Модель из этого документа — **надстройка учёта** над существующей
persistence-квотой: она не заменяет `RepoLimits`, `RetentionPolicy` и GC и не
вводит второй счётчик байтов CAS. Она учитывает:
1. потребление ресурсов хоста и sidecar агентскими/исследовательскими jobs;
2. резервирование места/времени/memory до тяжёлых операций;
3. исследовательский/агентский durable-бюджет в sidecar, отдельный от
   checkpoint-квоты, с ссылками и проверкой против фактического `physical_bytes`
   репозитория.

### 1.3. Базовые принципы предложения

1. **Хост — единственный судья учёта.** Клиент не присылает доверенные
   «списанные байты/секунды»; его отчёты — только подсказка (watermark),
   которую хост верифицирует/округляет вверх.
2. **Сначала резерв, потом трата.** Для ресурсов, которые нельзя превысить
   (диск/артефакты, memory, слот sandbox, checkpoint-before/after),
   admission резервирует бюджет; потребление списывается по мере подтверждения
   и финализируется фактическим значением.
3. **Никогда не удалять защищённое молча.** Пины, checkpoint-before/after
   интервенции, артефакты зарегистрированных отчётов защищены; при нехватке
   места хост сообщает pressure/`QuotaExceeded`/`NoSpace`, а не чистит их
   самовольно.
4. **Ошибка бюджета не оставляет частичных изменений мира.** Отказ admission —
   это `Rejected` без изменения мира, без расхода approval и без записи в
   replay-журнал; ошибка во время job завершает его явным
   `stop_reason`/статусом.
5. **Детерминизм не зависит от wall-clock.** Бюджет тиков — детерминированное
   стоп-условие на границе закоммиченного тика; wall/CPU-дедлайн — аварийный
   предохранитель хоста, и его срабатывание честно помечается как отклонение,
   а не как «достигнут горизонт».
6. **Никаких магических чисел в ядре.** Все значения по умолчанию — версия
   политики `PolicyDefaultsV1` в sidecar-конфиге/политике, а не константы
   симуляции; смена политики создаёт новую версию и запись аудита.

## 2. Единицы учёта

Все единицы — вектор ресурсов в записях sidecar; для каждой задаются
`consumed`, `reserved`, окно/период и тип лимита. Имена единиц ниже —
**предлагаемые** (`UnitV1`), если явно не указано иное.

| Единица (предложение) | Что измеряется | Как измеряется/списывается | Детерминизм и оговорки |
| --- | --- | --- | --- |
| `ticks` | Закоммиченные тики симуляции, выполненные job/запросом (`Step`/Research run) | Инкремент по номеру закоммиченного тика; final settle — по фактическому `tick` | Детерминированная величина; не путать с внутренним бюджетом 32 инструкций GeneVM (это экономика симуляции, не квота хоста) |
| `cpu_seconds` | CPU user+system процесса(ов) sandbox/валидации/анализа/dry-run | Monotonic-счётчик процесса/Job Object/cgroup; периодический watermark + финал | Недетерминирован; только safety/resource-лимит, не влияет на `state_hash` |
| `wall_seconds` | Монотонное настенное время job/запроса/слоя | Дедлайн на хосте; при превышении — отмена на безопасной границе | Недетерминирован; стоп до горизонта фиксируется как причина остановки/отклонение |
| `memory_bytes` | Пиковое потребление памяти (working set/RSS или `peak` Job Object/cgroup) | Hard — средствами ОС (Job Object/cgroup) + проверка перед стартом; резерв на sandbox | Резервируется worst-case на sandbox; превышение — kill sandbox, job не считается успешным |
| `artifact_bytes` | Физически уникальные durable-байты артефактов job: `.vgo`/checkpoint-объекты, `.vgs`-экспорт, result bundle, отчёты | Оценка при admission → резерв; после durable commit — фактический прирост `physical_bytes`/размер файла; `unique`, не logical с дедупликацией | Для CAS-объектов учитывать фактический физический прирост с накладными расходами каталога; общие объекты не списывать повторно как «новые» |
| `worker_slots` / `parallel_sandboxes` | Число одновременно активных sandbox/job-исполнителей | Слот-резерв с lease/TTL; освобождается при завершении/crash-recovery | Отдельно от CPU: даже при свободном CPU слот может быть занят; см. §5 |
| `request_count` | Запросы Gateway/MCP tool calls/JSON-RPC-сообщения/команды v2 | Token bucket (sustained + burst) на актора/сессию/пользователя; списание на входе в хост | Для идемпотентного повтора с тем же ключом — кэшированный ответ без повторного списания durable-бюджета (rate-limit запроса при этом может учитываться) |
| `message_bytes` | Размер входящих/исходящих сообщений, включая JSON-RPC/кадры/страницы | Проверка лимита до декодирования/после кодирования; усечение ответа только с явной ошибкой/маркером | Существующие лимиты v1 (32 MiB кадр, 4096 страница и т. д.) остаются; MCP-лимиты строже, см. §8 |
| `trace_bytes` / `trace_records` | Внешний захват трассы/подписок, логи job, sidecar-логи | Бюджет на захват/хранение; кольцо v1 уже ограничено `TraceFilterV1` (≤16 клеток/128 генов) и ring default 16 384/max 262 144 записей, переполнение — `TraceDropped` | Не путать ring-лимит v1 с бюджетом durable-логов; переполнение всегда честное (`TraceDropped`/`FrameGap`) |
| `log_bytes` | Текст логов, stderr MCP-адаптера, аудит-записи вызовов | Ротация/усечение с явным маркером; секреты и промпты запрещены | Ошибки не должны содержать абсолютных путей хоста/секретов (см. [threat-model.md](threat-model.md) §4.6) |
| `durable_bytes` | Байты sidecar-хранилища: политика, ledger, job-записи, аудит, research-артефакты/metadata | Отдельный конфигурируемый бюджет sidecar; staging/временные файлы — с TTL очистки | Не входит в `ManifestV1`/`state_hash`; общий физический диск проверяется вместе с `RepoLimits` |

### 2.1. Составные и производные величины

- **Checkpoint-артефакт** учитывается как `artifact_bytes` + влияние на
  существующую квоту репозитория: перед тяжёлым `Save`/`Checkpoint`/
  `InjectGenome`/`ReplaceGenomeResetVm`/`EditEnvironment` хост резервирует
  оценку новых уникальных байтов и накладных расходов каталога; после durable
  `Committed` списывает фактический прирост. Если физическое место не
  помещается в `RepoLimits::hard_quota_bytes` даже после допустимого retention
  (без удаления пинов), операция отклоняется `QuotaExceeded`/`NoSpace`.
- **`.vgs`-экспорт** учитывается по фактическому размеру контейнера и не
  освобождает бюджет репозитория; его bytes списываются job/актору и sidecar
  durable-бюджету, пока экспорт не удалён по своей retention-политике.
- **Запросы чтения** (GetCell/GetCells/GetTrace/DisassembleGenome и MCP
  read-only) учитывают `request_count`, `message_bytes` и, для потенциально
  дорогих (дизассемблер до 65 536 инструкций, большие страницы, `GetTrace`
  страницами), кратковременный резерв `cpu_seconds`/`wall_seconds`; durable
  артефакты они не создают.
- **Dry-run/proposal** создаёт sidecar-запись (`ProposalReceipt`/proposal) —
  это `durable_bytes` sidecar и `cpu_seconds`/`request_count`; тики
  симуляции и approval не расходуются.

## 3. Субъекты, уровни и иерархия

### 3.1. Уровни

Предлагаемая иерархия субъектов (сверху вниз, ребёнок наследует ограничения
родителя):

```
Project/Repository (корень WorldRepository + sidecar)
  └─ User (локальный пользователь ОС/профиль)
       └─ Actor (ActorId + ActorKindV1; ClientIdentityV1 Verified/Claimed)
            └─ Job (ResearchJobId; для v2-интервенции — ProposalId/Execute-поток)
                 └─ Sandbox (sandbox_id: изолированный экземпляр движка/процесс)
```

| Уровень | Ключ/субъект (предложение) | Что ограничивает | Комментарий |
| --- | --- | --- | --- |
| Проект/репозиторий | `repo_id`/корень каталога мира + sidecar | Общий диск/квота репозитория (`RepoLimits`), суммарный durable-бюджет sidecar, глобальные слоты, системный резерв | Единственный уровень, знающий `DEFAULT_SOFT_QUOTA_BYTES`/`DEFAULT_HARD_QUOTA_BYTES` и физическое место |
| Пользователь | `user_id` (локальный принципал) | Агрегат по всем акторам/сессиям пользователя: параллельные sandbox, CPU/wall/день, запросы/мин, durable-бюджет | Защищает от «размножения» акторов; может иметь отдельный admin/system reserve |
| Агент/актор | `ActorId` + `ActorKindV1` (`Human`/`AiAgent`/`Cli`/`Scenario`/`System`) | Собственная доля fair-share, параллельные sandbox, rate-limit, дневные/пожизненные квоты, вес fair-share | `Verified` — полноценный счёт и вес; `Claimed` — общий пул непроверенных под сессией/пользователем (§3.3) |
| Job/Proposal | `job_id` (research/исполнение) или `proposal_id`/durable `idempotency_key` (v2-поток) | Бюджеты конкретного запуска: `ticks`, CPU/wall, memory, artifact, log/trace, таймауты, приоритет/возможность preemption | `ProposalId` — handle, а не «кошелёк»: он группирует расходы proposal/dry-run/execute и связывает провенанс |
| Sandbox | `sandbox_id` (процесс/изолированный экземпляр) | Реальные OS-лимиты memory/CPU/process/timeout, слот, рабочая директория | Не имеет права писать в общий мир/каталог/CAS; бюджет ledger ему недоступен на запись |

### 3.2. Наследование и вычисление эффективного лимита

Для каждого субъекта `s`, ресурса `r` и окна `w`:

- у уровня есть собственный предел `limit(s, r, w)` (hard/soft) и доля/вес;
- эффективный жёсткий предел:
  `effective_hard(s, r, w) = min(limit(s, r, w), effective_hard(parent(s), r, w))`;
- эффективный soft:
  `effective_soft(s, r, w) = min(limit(s, r, w), effective_soft(parent(s), r, w))`;
- children не могут повышать лимит родителя; родитель может выдать ребёнку
  под-бюджет/квоту через явную политику (например, `actor` выделяет job
  `ticks <= 10_000_000`), но сумма активных резервов детей всё равно проверяется
  на каждом предке;
- резерв/списание проходит **атомарно по всей цепочке** `repo → user → actor →
  job → sandbox` (или его части) в одной транзакции sidecar; при нехватке у
  любого предка операция отклоняется целиком.

Пример: если у `user` жёсткий лимит 4 параллельных sandbox, а у `actor` — 2, то
третий sandbox этого актора отклоняется на уровне актора; если у `user` уже
работают 3 других актора по 1 sandbox и один занимает 2, новый запрос
отклоняется на уровне пользователя с `QuotaExceeded`/reasons.

### 3.3. ActorId, Claimed/Verified и системные субъекты

- **Verified-актор** (`ClientIdentityV1::Verified { actor, verifier }`)
  получает отдельный счёт и вес fair-share. Хост назначает identity; поле
  `claimed_actor` из wire-запроса не даёт права на чужой бюджет.
- **Claimed-актор** (неподтверждённый локальный клиент) учитывается в общем
  пуле `unverified(<session/user>)` с ограниченными лимитами и весом; он не
  может обойти лимиты пользователя/репозитория и не получает персональный
  приоритет. `ProvenanceRecordV1` по-прежнему хранит `ClientIdentityV1`, чтобы
  аудит видел, что личность была только заявлена.
- **System-субъект** (`ActorKindV1::System`: autosave, GC, retention,
  checkpoint-before/after, trusted UI approval) имеет защищённый резерв
  (слот/CPU/диск/sidecar), чтобы пользовательские Research jobs не могли
  заморозить durability или approval. Системный резерв входит в проверку
  hard-лимита как отдельная компонента, а не как «долг» пользователя.
- **ProposalId** связывает sidecar-предложение, approval и execute: запросы
  `ProposeIntervention`/dry-run списывают `request_count`/`cpu_seconds`/
  `durable_bytes`; execute перед checkpoint-before резервирует
  `artifact_bytes` (checkpoint-before + checkpoint-after + возможные объекты
  генома) и при необходимости CPU/wall. Отказ по бюджету на execute не
  расходует approval (инвариант ADR-0012) и не пишет провенанс-запись о
  применении.

## 4. Лимиты, резерв, потребление и поведение при превышении

### 4.1. Типы лимитов

| Тип (предложение) | Семантика | Пример |
| --- | --- | --- |
| `Hard` | Превышение запрещено: admission отклоняется или job останавливается на безопасной границе; для memory — OS-kill | `hard_quota`, `max_parallel_sandboxes`, `hard_wall_seconds`, `hard_artifact_bytes` |
| `Soft` | Предупреждение/деградация: 80% — warning, 95% — critical; 100% soft — включение деградации, но не отказ, если не задет hard | `soft_quota_bytes`, `soft_ticks`, `soft_log_bytes`, `soft_wall_seconds` |
| `Rate` | Token bucket на окно (sustained + burst) для запросов/сообщений/предложений | `120 req/min, burst 30` на актора; конкретные значения — в §8 |
| `Reservation` | Резерв на время выполнения с TTL/lease; не потребляется, пока не settled/released/expired | резерв 2 GiB memory и 200 MiB артефактов на job |
| `Window` | Окно учёта: на запрос, job, минуту, час, сутки, пожизненно | `ticks/day` на актора; `request_count/min` на сессию |
| `Weight` | Не лимит, а вес fair-share и приоритет/preemptible | вес актора 1, research batch — preemptible |

### 4.2. Reservation vs consumption

Предлагаемая модель учёта для каждого счёта `(scope, unit)`:

```
consumed        — фактически подтверждённое потребление (монотонно, кроме Adjust)
reserved        — активные резервы (active)
system_reserve  — защищённый резерв системы/интерактивных нужд
soft_limit      — порог деградации/предупреждения
hard_limit      — жёсткий предел
```

Инварианты при любом admission/обновлении:

```
consumed + reserved + system_reserve <= hard_limit   (для каждого предка и ресурса)
consumed                              <= soft_limit   (для soft-алертов/деградации)
reserved >= 0, consumed >= 0; consumed не уменьшается, кроме явного Adjust
```

Жизненный цикл резерва (`BudgetReservationV1`, рабочее имя):

1. **Reserve** — до выполнения операции: хост проверяет все предки и
   атомарно увеличивает `reserved` по вектору единиц; пишет ledger-запись
   `Reserve` с `idempotency_key` и TTL/lease. Для memory/слота sandbox резерв
   обязателен до старта процесса; для артефактов — до записи временных
   файлов/durable commit; для checkpoint-before/after — до перехода к
   checkpoint-стадии.
2. **Consume/Settle** — по мере подтверждения: тики — по watermark
   закоммиченного тика; CPU/wall — периодическими квантами/водяными знаками;
   артефакты — фактическим приростом после durable `Committed`; запросы — на
   входе/выходе. Уменьшение `reserved` и увеличение `consumed` выполняются в
   одной транзакции; суммарное `consumed + reserved` не должно превышать
   зарезервированный максимум, если не получен новый резерв.
3. **Release** — при завершении/отмене/ошибке до расхода: остаток резерва
   возвращается (уменьшается `reserved`), `consumed` не откатывается.
4. **Expire** — при истечении TTL/lease (crash/зависание): активный резерв
   помечается `expired`, `reserved` освобождается; job, если он ещё жив,
   получает `PolicyDenied`/останавливается; при восстановлении возможен
   `Adjust` по последнему durable watermark (только хост).
5. **Adjust** — ручная/хостовая корректировка (например, обнаруженный
   недосчёт после crash): новая append-only запись с причиной, актором и
   ссылкой на инцидент; не переписывает историю.

Оценка для резервов:
- `ticks` — резерв не нужен на каждый тик (это allowance job); проверяется
  `consumed + reserved_of_other_jobs <= hard` при старте, а каждый закоммиченный
  тик списывается по watermark; допустим «перерасход на несколько тиков» только
  в пределах hard, иначе стоп на границе тика.
- `cpu_seconds`/`wall_seconds` — резерв на минимальный квант/слот; продление
  резерва периодическим heartbeat; hard-дедлайн всегда действует даже без
  продления.
- `memory_bytes` — резерв на пик sandbox; фактическое пиковое значение
  уточняется после kill/завершения (для бюджета важнее не превысить hard
  физически, чем точная бухгалтерия).
- `artifact_bytes` — если точный размер до записи неизвестен, резервируется
  консервативная оценка (для checkpoint — из `StorageUsage`/эвристики размера
  состояния, для `.vgs` — из `GetCheckpoints`/манифеста); после commit
  разница возвращается/досписается. Нельзя писать объект, не имея резерва под
  hard-квоту репозитория/актора.

### 4.3. Мягкие лимиты и graceful degradation

**Предложение** лестницы деградации (порядок фиксирован, чтобы поведение было
предсказуемым):

1. **80% soft/window** — warning в sidecar-аудит и (если есть канал) в
   MCP/host-ответе; ничего не блокируется.
2. **95% soft/window** — снижение необязательной телеметрии: уменьшение
   `max_rate_hz` подписок/коалесценция кадров, отключение подробных логов,
   урезание второстепенных метаданных; новые тяжёлые Research jobs получают
   пониженный приоритет/ставятся в очередь.
3. **100% soft** — деградация без отказа обязательных операций: запрет
   необязательных расширенных отчётов/экспортов, снижение частоты checkpoint-ов
   до минимально безопасной, отказ в приёме новых batch jobs, но продолжение
   уже идущих в пределах hard; интерактивные/системные операции продолжают
   работать из резерва.
4. **Hard** — немедленный отказ admission (`QuotaExceeded`) либо остановка
   job на безопасной границе (checkpoint, если разрешён бюджетом; иначе
   немедленная остановка), освобождение слота/резерва, запись
   `stop_reason`. Для memory/hard-таймаута — OS/супервизор прекращает процесс
   и хост фиксирует причину.

Важно: **деградация не меняет детерминизм мира**. Она может менять только
инфраструктурные параметры (частоту кадров, объём логов, расписание), а
симуляционные тики/`state_hash` остаются теми же для одинакового журнала
входов. Если job остановлен по wall/CPU-лимиту до горизонта, это фиксируется
как отклонение/исключение в научном отчёте, а не как успешное завершение.

### 4.4. Превышение: коды ошибок, статусы, approval

**Переиспользуем существующую таксономию** (`SimErrorV1`/`SimV2ErrorV1`,
`SimStatus`). Новые wire-коды сейчас не вводим; если понадобится в будущем —
только новым версионированным расширением и ADR.

| Событие | Ответ хоста / статус | Код/состояние (предложение) |
| --- | --- | --- |
| Admission job/запроса превышает hard-лимит политики | `Rejected`, мир не меняется, approval не расходуется | `SimErrorCode::QuotaExceeded` (`recoverable=false`/`retryable=false`, если это hard-политика) |
| Нет свободного слота/памяти/воркера на хосте при формально допустимой политике | `Rejected`/ожидание в очереди; для `Step`/v2 — отказ | `SimErrorCode::InsufficientResources` (временная нехватка мощности; `retryable=true` в v2) |
| Физический диск/квота репозитория после допустимого GC не вмещает артефакт | `Rejected`/`Failed` до durable commit; staging очищается | `SimErrorCode::NoSpace` (или `QuotaExceeded`, если сработал именно policy-hard; persistence-ошибка мапится в `PersistenceFailure`/`NoSpace` по смыслу) |
| Превышен rate-limit запросов/сообщений | `Rejected` (либо пауза/очередь для очередей), аудит с ограничением частоты записей | `QuotaExceeded`; повтор после окна возможен; `recoverable=true` |
| Повтор durable-операции с тем же `idempotency_key` и тем же содержимым | Кэшированный прежний результат, **без повторного списания** | как у первого ответа; ledger не дублируется |
| Тот же `idempotency_key` с другим содержимым | `Rejected` | v2: `SimV2ExtensionCode::IdempotencyConflict`; v1 session-scoped: `RequestIdConflict` |
| `step`/job превысил детерминированный `ticks`-бюджет | Остановка на границе закоммиченного тика; partial result/checkpoint сохраняется | `SimStatus::Cancelled` (или sidecar job state `Stopped`, причина `TickBudgetExhausted`); не `Failed`, если остановка штатная |
| `wall_seconds`/`cpu_seconds` hard-дедлайн | Остановка/отмена по безопасной границе; при необходимости kill процесса после grace | `SimStatus::Cancelled`, причина `DeadlineExceeded`/`CpuBudgetExhausted`; partial result помечается |
| `memory_bytes` hard превышен | OS/супервизор убивает sandbox; хост освобождает слот/резерв | job `Failed`/`Stopped`, причина `MemoryLimitExceeded`; ошибка хосту/MCP — `InsufficientResources`/`QuotaExceeded` по источнику |
| Работа вытеснена fair-share/preemption | Только `preemptible` job; checkpoint при наличии бюджета; новый `Queued`/`Stopped` | `SimStatus::Cancelled` (запрос/шаг), причина `Preempted`; возобновление с checkpoint |
| `Memory`/`NoSpace` во время `/checkpoint-before` v2 | Отказ до применения; approval не расходуется; мир/ветка неизменны | `QuotaExceeded`/`NoSpace` (а не `CheckpointBeforeNotDurable`, который остаётся для сбоя durability) |
| Ошибка/отмена во время выполнения job | Остановка, финализация ledger, запись stop_reason; защищённые артефакты не удаляются | sidecar `Failed`/`Stopped`/`Cancelled`; `SimErrorV1` в ответе/событии |

**Модель состояния Research job (предложение, sidecar, не wire):**

```
Queued → Reserved → Running → Finalizing → Completed
                                      ├→ Stopped  (stop_reason: Budget/Deadline/Extinction/Horizon/Preempted/HostShutdown)
                                      ├→ Cancelled (по запросу пользователя/хоста)
                                      └→ Failed   (ошибка/audit/determinism/memory kill)
```

- `Completed` — достигнут pre-registered горизонт (или extinction) с успешным
  аудитом и settlement.
- `Stopped` — частичный результат/чекпоинт с явным `stop_reason`; может быть
  возобновляем при наличии checkpoint и нового решения admission; для
  научного отчёта это видимая причина остановки (см.
  [11-scientific-protocol.md](../11-scientific-protocol.md)).
- `Failed` — ошибка исполнения/аудита/детерминизма; не маскируется под
  `Stopped`.
- `Cancelled` — явная отмена; освобождает незадействованный резерв.
- Существующий `JobStateV1` (`Queued`/`Writing`/`Committed`/`Failed`) для
  save-job **не расширяется**; это отдельная sidecar-модель.

### 4.5. Таймауты, отмена, preemption

- **Кооперативная отмена**: как `CancelStep` в v1 — на безопасной границе
  закоммиченного тика/между шагами; мир не остаётся в полутранзакции. После
  grace-периода супервизор может жёстко завершить процесс sandbox
  (`TerminateProcess`/SIGKILL), если job не реагирует; это фиксируется в
  stop_reason.
- **Preemption** применяется только к job с `preemptible=true` (по умолчанию
  Research batch). Не вытесняются: системные/интерактивные операции, критическая
  секция v2 execute между durable `checkpoint_before`, применением и
  `checkpoint_after`, а также подтверждённое approval применение. Перед
  вытеснением, если бюджет разрешает и checkpoint полезен, job сохраняет
  checkpoint (с резервом `artifact_bytes`, уже включённым в job при старте),
  затем освобождает CPU/слот; результат — `Stopped`/`Preempted` с возможностью
  возобновления.
- **Таймауты запросов**: каждый MCP tool call и тяжёлый Gateway-запрос имеет
  soft/hard дедлайн (значения в §8); истёкший запрос отменяется, клиент
  получает типизированную ошибку, а не бесконечное ожидание. Долгие
  вычисления оформляются как job с `job_id`/очередью, а не как синхронный
  вызов, удерживающий MCP-сессию.
- **Идемпотентность при повторе**: таймаут/повтор запроса с тем же durable
  ключом не должен запускать вторую тяжёлую работу и второе списание; хост
  возвращает кэшированный результат/статус (см. §6).

## 5. Fair-share, параллельные sandbox и изоляция

### 5.1. Классы обслуживания и резервы

Предлагаемые классы (сверху вниз по приоритету):

| Класс (предложение) | Примеры | Политика |
| --- | --- | --- |
| System / durability | GC, autosave, retention, checkpoint-before/after, approval commit, sidecar recovery | Защищённый резерв CPU/слотов/диска; не вытесняется пользовательскими job; может временно занимать слот, освобождая его после шага |
| Interactive | UI-действия, read-only Gateway/MCP запросы, `GetCell`/`GetTrace` | Приоритет по задержке; rate-limit по актору/сессии; не ждёт Research batch |
| Intervention (v2) | `ApproveProposal`/`ExecuteIntervention` после approval | Атомарный бюджетный резерв до checkpoint-before; не preemptible в критической секции; ошибка бюджета не расходует approval |
| Research batch | Research Grid/Synapse jobs, seed sweep, анализ | Делит fair-share по весам; `preemptible=true` по умолчанию; получает остаток после резервов |

### 5.2. Алгоритм fair-share (предложение)

**Рекомендация:** иерархический weighted fair-share на базе DRR (Deficit Round
Robin) / WFQ для метрируемых ресурсов (CPU-слоты/кванты, слоты job,
`request_count`) + жёсткие векторные квоты для memory/disk/ticks (они не
«делятся» timeslicing-ом, а резервируются/проверяются на admission).

Параметры и правила алгоритма (рабочие имена `FairSharePolicyV1`):

1. **Уровни весов:** `repo → user → actor → job`. Вес по умолчанию `1.0`;
   системный/интерактивный резерв вычитается до распределения Research batch;
   `unverified`-пул имеет коллективный вес (предложение `1.0`), не получает
   персональных долей.
2. **Активный набор:** только субъекты с `reserved/running` job или ожидающим
   admission; простаивающие доли перераспределяются активным (work-conserving)
   с ограничением burst-кредита.
3. **Квант (quantum):** предложение `250 ms` CPU/wall или `1` батч тиков
   (сколько тиков успевает за квант, но не больше `ticks`-бюджета job); DRR
   начисляет deficit пропорционально весу.
4. **Burst credit:** не более `2 × quantum`; накопление сверх лимита
   сбрасывается, чтобы простаивавший актор не мог монополизировать ресурс
   после простоя.
5. **Aging/anti-starvation:** если job ждёт дольше `2 × quantum` при наличии
   конкуренции, его эффективный вес временно повышается (например, ×2 до
   одного кванта) или ему резервируется слот; параметры в политике.
6. **Preemption:** допускается только для `preemptible` Research batch, когда
   запущенный job получил больше своей fair-share-доли (или его доля
   уменьшилась из-за нового активного участника) и есть ожидающий job с
   недополученной долей; минимальный непрерывный slice до preemption —
   `15 s` (предложение), затем cooperative stop на границе тика; grace
   остановки — `30 s`, жёсткое завершение — `10 s` после grace (предложение).
7. **Приоритет без весов:** System/Interactive защищены отдельными резервами,
   а не «бесконечным весом», чтобы не ломать fairness среди Research.
8. **Параллелизм:** slot controller резервирует `worker_slots`/sandbox по
   иерархии `repo → user → actor → job`; при нехватке слотов job остаётся
   `Queued` (FIFO по effective virtual start time + вес), admission не
   списывает CPU/ticks до фактического старта; таймаут ожидания в очереди
   (`queue_wait_timeout`, предложение) завершает ожидание `Stopped/QueuedExpired`
   или отдаёт `InsufficientResources`/`Busy` без ложного расхода бюджета.
9. **Наблюдаемость:** хост публикует в sidecar эффективные лимиты, текущие
   consumed/reserved, причины отказа/деградации; агент видит только
   own-scope статус (см. §7).

Fair-share не меняет детерминизм: меняется только порядок/время исполнения
независимых job на хосте; каждый job при одинаковом seed/конфиге/журнале
входов даёт тот же `state_hash`, если дошёл до одного и того же тика. При
остановке по wall/CPU/preemption результат честно помечается как частичный.

### 5.3. Параллельные sandbox и изоляция

Предложение для будущего sandbox runner (не существующий код):

- **Один sandbox = один изолированный экземпляр движка/процесс** (как и
  требует [ADR-0012](../adr/0012-external-interventions-and-provenance.md):
  sandbox — отдельный изолированный движок, не live-мир). У него свой
  `sandbox_id`, рабочая директория, временный/копийный репозиторий или
  read-only база checkpoint + собственная запись результатов; нет доступа к
  ECS/SQLite/CAS живого мира и к ledger sidecar на запись.
- **OS-изоляция:** Windows Job Object (лимит памяти, CPU, число процессов,
  kill-tree) / Linux cgroup v2 (memory.max, cpu.max, pids.max) + отдельный
  пользователь/ACL каталог; при отсутствии поддержки — документированная
  деградация до программных счётчиков и запрет untrusted-job по умолчанию.
  Сеть отключена; переменные окружения/секреты не наследуются
  ([threat-model.md](threat-model.md) §4.3/4.6).
- **Бюджет и sandbox:** sandbox не может увеличить свой лимит, вызвать
  `Adjust` или подделать ledger; heartbeat/watermark отправляет только
  супервизор хоста; kill sandbox освобождает слот и незадействованный резерв.
- **Чистка:** временные файлы/staging sandbox имеют TTL (предложение — 24 ч,
  как `DEFAULT_STAGING_MAX_AGE_SECS` в [gc.rs](../../crates/vitagene-persistence/src/gc.rs));
  после завершения/падения супервизор удаляет временный каталог, а
  зарегистрированные артефакты либо становятся durable (и списываются), либо
  удаляются как staging.
- **Изоляция секретов/промптов:** промпты, ответы модели и env-секреты не
  пишутся в sidecar-учёт; `audit_label`/имена — свободный текст в пределах
  лимита и требуют редакции/дисциплины (риск отмечен в
  [threat-model.md](threat-model.md) §4.6).

## 6. Durable-учёт: хранение, идемпотентность, crash recovery, аудит

### 6.1. Где и что хранится

**Предложение:** отдельное sidecar-хранилище (отдельная SQLite БД/каталог
вне CAS и world-catalog репозитория, например в пользовательском data-каталоге
с ограниченными ACL) — не `ManifestV1`, не `state_hash`, не `ObjectKind
1..=14`, не `.vgo`/`.vgs`. Допустимо сосуществование в одном sidecar-файле с
proposal/approval/idempotency/provenance v2 (VIT-42) при общей транзакции, но
с отдельными схемами/версиями; окончательное решение — отдельный ADR/задача
P2+ (см. [persistence-spec.md](../persistence-spec.md) и follow-up
[ADR-0012](../adr/0012-external-interventions-and-provenance.md)).

Рабочие имена записей (предложение, схемы нет):

| Запись (предложение) | Ключевые поля (предложение) | Назначение |
| --- | --- | --- |
| `BudgetPolicyV1` | `policy_version`, `schema_version`, `defaults`, `scopes`, `limits` (soft/hard/rate/window), `weights`, `preemptible`, `reservation_ttl_secs` | Версионированная политика; immutable-снимок политики на момент решения |
| `BudgetAccountV1` | `account_id`, `scope_kind` (`repo`/`user`/`actor`/`job`/`sandbox`), `parent_id`, `unit`, `consumed`, `reserved`, `version` | Агрегат счёта для быстрых проверок; первичен ledger |
| `BudgetReservationV1` | `reservation_id` (16 Б), `idempotency_key`, `job_id`/`proposal_id`/`sandbox_id`, `units` (вектор), `state` (`Active`/`Settled`/`Released`/`Expired`), `expires_at`/`lease_owner`, `created_at` | Активный резерв; TTL защищает от утечки после crash |
| `BudgetLedgerEntryV1` | `seq` (монотонный), `account_id`, `kind` (`Reserve`/`Settle`/`Release`/`Expire`/`Adjust`/`Deny`), `deltas`, `idempotency_key` (unique), `actor_id`, `client_identity`, `session_id`, `request_id`/`proposal_id`/`job_id`, `policy_version`, `reason`, `wall_time`, опционально `prev_hash`/`entry_hash` | Append-only журнал списаний/аудита; уникальность по ключу |
| `ResearchJobRecordV1` | `job_id`, `idempotency_key`, `actor_id`, `client_identity`, `proposal_id?`, `state`, `stop_reason`, `last_tick`, `last_watermark`, `reservation_ids`, `artifact_manifest_digest`, `checkpoint_ids`, `report_ref` | Sidecar-состояние job, связь с артефактами и провенансом; не в checkpoint |
| `UsageWatermarkV1` | `job_id`, `seq`, `tick`, `cpu_seconds`, `wall_seconds`, `max_memory_bytes`, `bytes_written`, `recorded_at` | Идемпотентная точка периодического учёта; обновляется хостом |

Общие правила:
- sidecar-записи не содержат промптов, секретов, сырых ответов модели и
  абсолютных путей мира; строки ограничены (по аналогии с лимитами
  `ActorId`/`audit_label` из v2).
- Все изменения — короткие транзакции с WAL/fsync; запись `Reserve`/`Settle`
  должна быть durable до ответа клиенту/до начала расхода, если операция
  меняет диск/memory/approval.
- Периодическая компактификация (snapshot `BudgetAccountV1` + агрегаты) не
  удаляет аудит раньше retention-политики; агрегаты можно хранить отдельно
  для отчётности.

### 6.2. Идемпотентность

- Длительные операции используют **durable `IdempotencyKey`** (1..=128 байт,
  как в v2), а не session-scoped `request_id` v1. Для Research jobs ключ
  задаёт клиент/хост при создании job; хост сохраняет пару
  `(idempotency_key, payload_hash) → результат`.
- Одинаковый ключ + одинаковое содержимое → кэшированный ответ/статус, без
  повторного списания; одинаковый ключ + другое содержимое →
  `IdempotencyConflict` (v2) / `RequestIdConflict` (v1-сессия).
- Внутренние операции ledger идемпотентны по `(reservation_id, kind,
  watermark_seq)` и уникальному `idempotency_key`; повтор heartbeat/settle не
  создаёт второй записи.
- Уникальные индексы БД + проверка в той же транзакции; при гонке двух
  хостов/потоков побеждает один, второй получает конфликт/кэш. В локальной
  первой версии writer один (sidecar-сервис/хост), но схема готова к
  единственному владельцу-транзакции.

### 6.3. Crash recovery

Предлагаемый порядок восстановления при старте хоста/sidecar:

1. Проверить целостность БД/схемы и наличие `BudgetPolicyV1`; при
   несовместимой версии — не запускать новые job (fail-closed) и сообщить
   `RecoveryRequired`/`PersistenceFailure` (без порчи мира).
2. Для активных `BudgetReservationV1`: если lease истёк или владелец не
   зарегистрирован — перевести `Active → Expired`, освободить `reserved`;
   если job восстановим из checkpoint — создать/продлить резерв под новый
   запуск, иначе пометить job `Stopped/HostShutdown` с последним durable
   watermark.
3. Settle по последнему durable `UsageWatermarkV1` (монотонно, не выше
   фактического/резерва); недоучтённый хвост между watermark и crash
   ограничен интервалом flush (предложение — 1 000 тиков или 5 с) и
   документируется как допуск; для диска/артефактов фактический размер
   пересчитывается сканированием sidecar-каталогов и каталога репозитория —
   расхождение закрывается `Adjust` с причиной.
4. Очистить осиротевшие staging/временные файлы sandbox старше TTL (аналог
   `cleanup_staging_locked` в [gc.rs](../../crates/vitagene-persistence/src/gc.rs))
   и осиротевшие sandbox-процессы (по PID/Job Object/lease); не удалять
   зарегистрированные/запиненные артефакты.
5. Сверить ledger с `StorageUsage` репозитория (по `WorldRepository`) и
   продолжить выдачу слотов/резервов после успешной сверки. Повторный crash
   во время recovery безопасен: операции идемпотентны.

**Кто списывает/возвращает:** только хост (его accounting-сервис/`SimHost` +
sandbox supervisor). Клиент/агент/worker присылает лишь watermark-подсказки,
которые хост валидирует и ограничивает резервом; возврат незадействованного
резерва делает хост при `Release`/`Expire`/отмене; `Adjust` — только
хост/системный субъект с причиной и записью аудита. Прямого API «спиши мне
меньше» у агента нет.

### 6.4. Аудит и retention

- Каждое решение (admit/degrade/reject/cancel/settle/expire/adjust) пишется в
  `BudgetLedgerEntryV1` с `actor_id`/`ClientIdentityV1`, `session_id`,
  `request_id`/`job_id`/`proposal_id`, `policy_version`, причиной и кодом
  ошибки; для v2-интервенций запись связывается с `ProvenanceRecordV1` по
  `proposal_id`, `idempotency_key` и `content_hash`. Отклонённые/сухие
  (dry-run) предложения не порождают `ProvenanceRecordV1` (он только для
  применённых интервенций), но имеют ledger-запись расхода запроса/CPU.
- Частота отказов ограничивается в аудите (sampling/агрегация), чтобы
  DoS-поток отказов не съел durable-бюджет; полная запись — для принятых
  решений и значимых отказов.
- **Retention (предложение):** ledger/аудит — 90 дней горячих записей с
  последующей агрегацией/архивацией; deny/rate-limit — 30 дней; записи,
  связанные с pinned/зарегистрированным research-артефактом или
  intervention provenance, живут не меньше этих объектов. Sidecar
  `durable_bytes` имеет собственные soft/hard-квоты; при превышении —
  компактификация/агрегация/отказ новым job, но не тихое удаление
  защищённых записей; `protected_excess`/pressure отражается в статусе.
- **Retention research-артефактов** отдельная от checkpoint: например,
  незакреплённые result bundles/job-записи — 30 дней или последние N на
  актора (предложение), пины и ссылки из отчётов защищены; удаление
  research-артефактов не трогает checkpoint-объекты CAS (удаление CAS —
  только `RetentionPolicy`/GC репозитория).

## 7. Интеграция с MCP, хостом, v2 и Research Grid

### 7.1. MCP tools и policy-check

- **Сейчас MCP нет** (VIT-41 — план), а `GetCapabilities` v1 не содержит
  session/permissions/quota — это sidecar-тема
  ([15-synapse-decisions.md](../15-synapse-decisions.md) §15.6,
  [threat-model.md](threat-model.md) §4.3–4.5). Ничего в wire v1 не меняем.
- Будущий локальный stdio MCP-адаптер (VIT-41) — **тонкий клиент**: каждый
  tool call проходит внутри хоста/адаптера через `policy_check(principal,
  action, resource, units)` (предлагаемое имя внутренней функции/точки):
  1. привязать сессию к субъекту (`User`/`ActorId`; `Verified` — от хоста,
     `Claimed` — в unverified-пул);
  2. проверить capability/allowlist read-only (никаких mutation tools/
     sandbox/shell/file-инструментов в v1);
  3. проверить rate/size/concurrency и при необходимости зарезервировать
     кратковременный CPU/wall-бюджет для дорогого запроса;
  4. только затем вызвать `SimQuery`/реализованную команду.
- Ошибки политики возвращаются как MCP `isError: true` со стабильным
  `SimErrorV1.code` (`QuotaExceeded`/`InsufficientResources`/`NoSpace`/`Busy`)
  и безопасным `detail` (≤512 Б, без путей/секретов); успешный ответ может
  включать sidecar-метаданные о consumed/reserved **только для собственного
  субъекта** (future extension, не v1).
- **Предлагаемые будущие read-only инструменты (не реализованы):**
  `GetBudgetStatus`/`CheckPolicy` (проверить, влезает ли планируемый job/
  запрос, вернуть effective limits/remaining и причину отказа без запуска).
  Они относятся к sidecar и не заменяют `GetCapabilities` v1; аргументы
  клиента (`actor`, `limit`, `usage`) не принимаются как доверенные.
- Сообщения: максимальный размер входящего JSON-RPC/tool-аргумента (предложение
  §8), лимит размера ответа/страницы, таймаут вызова; сырой `SimFrameV1`
  (до 32 MiB) и поток `SubscribeFrames` в read-only MCP v1 не включаются
  ([mcp-and-agent-host.md](mcp-and-agent-host.md) §8), поэтому кадровый трафик
  не становится обходным путём для DoS.

### 7.2. Точки принуждения на хосте

| Точка (существующая/предлагаемая) | Что проверяет/списывает | При отказе/превышении |
| --- | --- | --- |
| MCP stdio адаптер (план VIT-41) | Размер/число сообщений, сессии, in-flight, rate-limit, вызов `policy_check` | `isError` с `QuotaExceeded`/`InsufficientResources`; stderr-лог без секретов |
| Диспетчер `SimHost`/Gateway (`vitagene-scheduler`, `vitagene-protocol`) | Лимиты запросов/подписок, `Step.count ≤ 1_000_000`, таймауты/дедлайны, бюджет CPU/wall тяжёлых операций | `SimErrorV1`/`SimV2ErrorV1`; `SimStatus::Rejected/Cancelled`; мир не мутирует |
| Research runner/очередь (предложение, VIT-36) | Admission/reservation job, fair-share, слоты, watermark/settle, stop_reason | job `Queued`/`Rejected`/`Stopped`; ledger-запись и аудит |
| `WorldRepository` persistence (`vitagene-persistence`) | `RepoLimits` (`physical_bytes` + каталог/staging), `RetentionPolicy`, GC, staging TTL | `PersistenceError::QuotaExceeded` → `QuotaExceeded`/`NoSpace`; пины не удаляются |
| Sandbox supervisor/ОС | Memory/CPU/process/wall sandbox, kill-tree, изоляция каталогов/сети | kill/stop sandbox, освобождение слота/резерва, `MemoryLimitExceeded` |
| Sidecar accounting store (предложение) | Атомарные Reserve/Settle/Release/Expire/Adjust, аудит, idempotency | конфликт ключа/ошибка транзакции → отказ без частичного списания; fail-closed |
| Trusted UI approval (v2) | Проверка бюджета до показа approve/при execute, защита от «approval поверх квоты» | `QuotaExceeded`/`NoSpace` до расхода approval; approval остаётся неиспользованным |

### 7.3. Порядок проверок и checkpoint-before/after

Предлагаемый порядок для запроса/операции (не меняет wire-порядок v1 §8, а
оборачивает его на хосте):

1. Кодек/версия/тип и размер сообщения (fail fast без списания).
2. Идентификация сессии/субъекта (`User`/`ActorId`, `ClientIdentityV1`);
   проверка capability/allowlist.
3. Дубликат durable `IdempotencyKey`/`request_id` — если результат уже есть,
   вернуть кэш без повторного списания.
4. `policy_check` + атомарный резерв (включая предварительный резерв
   `artifact_bytes` для checkpoint-before/after и необходимый CPU/wall).
   Отказ здесь не меняет мир и не расходует approval.
5. Протокольные предусловия/доменная валидация/dry-run; при ошибке —
   `Release` резерва и существующий код ошибки (`StaleEpoch`,
   `RevisionConflict`, `StaleSnapshot`, `InvalidPayload`, `InvalidGenome`,
   и т. д.).
6. Для v2 `ExecuteIntervention`: durable idempotency, approval
   (binding/expiry/single-use/trusted origin), затем `checkpoint_before`
   должен стать durable `Committed` (`CheckpointReason::UserIntervention`);
   если места/бюджета не хватило — `QuotaExceeded`/`NoSpace`,
   approval не расходуется; `CheckpointBeforeNotDurable` остаётся для
   durability-сбоя.
7. Применение на границе тика (`Paused` — немедленно с ростом revision),
   `checkpoint_after` (`CheckpointReason::UserIntervention`), settle
   фактических байтов/времени, запись `ProvenanceRecordV1` и ledger-записи,
   фиксация кэша idempotency.
8. Ответ `Applied/Completed` с идентификаторами checkpoint/провенанса; при
   любой ошибке до применения мир/ветка неизменны, неиспользованный резерв
   освобождён.

Checkpoint-before/after получают **приоритетный резерв**: без него v2 apply
не начинается, чтобы квота не превратила подтверждённую интервенцию в
полуприменённое состояние. Бюджет и provenance не попадают в сам checkpoint,
манифест и `state_hash`; checkpoint-ids связываются с job-записью и
`InterventionAppliedV1`.

### 7.4. Research Grid / Synapse jobs

Предложение для будущего local-first Research Grid раннера (VIT-36, см.
также [14-nexus-decisions.md](../14-nexus-decisions.md) §14.5 и
[08-roadmap-and-quality.md](../08-roadmap-and-quality.md) этап 8):

- **Постановка job:** client/host создаёт `ResearchJobRecordV1` с
  `idempotency_key`, pre-registered конфигурацией/seed-группой, `config_hash`,
  версиями ISA/engine/ruleset, нужными `ticks` и вектором бюджета; admission
  проверяет квоты и ставит job в очередь. Большие sweep (например, «10⁸
  тиков на 100 seed») декомпозируются на jobs с явным бюджетом/разрешением
  пользователя; это не «магический» бесконечный лимит.
- **Исполнение:** job получает резерв слота/memory/артефактов, выполняет тики
  батчами в sandbox, периодически отправляет watermark (тики/CPU/wall/memory/
  байты), делает checkpoint по расписанию (резерв байтов уже учтён), при
  soft-деградации снижает частоту трассы/логов, при hard — останавливается
  на границе тика с `Stopped/TickBudgetExhausted` (или `DeadlineExceeded` для
  wall/CPU) и сохраняет частичный результат.
- **Финализация:** result bundle включает seed, `config_hash`, версии
  ISA/engine, число тиков, метрики, milestone, статус вымирания,
  вмешательства с `actor_sidecar_ref`/provenance, итоговый `state_hash`,
  причины остановки/отклонений и ссылки на checkpoint/replay/манифест
  артефактов (формат — по [11-scientific-protocol.md](../11-scientific-protocol.md)).
  Фактические `artifact_bytes` списываются, остаток резерва освобождается,
  завершённые/остановленные job и их причины доступны в sidecar-аудите.
- **Стоп-условия:** `тик-бюджет` — детерминирован; `wall`/`CPU`/`preemption`
  — недетерминированы и потому фиксируются как причина остановки/отклонение
  в таблице seed'ов (как требует docs/11), а не скрываются. Полный отчёт
  содержит все seed'ы, включая вымирания и остановленные по бюджету.

## 8. Параметры по умолчанию (предложение `PolicyDefaultsV1`)

Ниже — **предложение** для первой версии политики; все числа конфигурируемы
и должны жить в версионированной политике sidecar, а не в коде ядра.
Существующие значения `RepoLimits`/`RetentionPolicy`/GC из §1.2 остаются
фактом и не переопределяются этим разделом.

### 8.1. Пороговые и инфраструктурные параметры

| Параметр (предложение) | Значение по умолчанию | Примечание |
| --- | --- | --- |
| Warning / critical soft | `80%` / `95%` | От порогов soft-лимита; шлётся в аудит/статус |
| Reservation TTL / heartbeat | `60 s` / `10 s` | Резерв без heartbeat истекает; job обязан продлевать |
| Usage watermark flush | `1 000` тиков или `5 s` (что раньше) | Плюс обязательно на checkpoint/finalize; ограничивает недоучёт при crash |
| Fair-share quantum | `250 ms` CPU/wall или батч тиков ≤1 кванта | DRR; веса по умолчанию `1.0` |
| Burst credit | `≤ 2 × quantum` | Не копить простой |
| Preemption min slice / grace / hard kill | `15 s` / `30 s` / `10 s` | Только `preemptible` Research batch |
| Queue wait timeout | `300 s` (или отказ `Busy`/`InsufficientResources`) | Не списывает CPU/ticks, пока job не стартовал |
| Request soft/hard timeout | `10 s` / `30 s` | Для синхронного MCP/Gateway-запроса; дольше — async job |
| Max MCP request / response | `1 MiB` / `soft 1 MiB, hard 8 MiB` (усечение только с ошибкой/маркером) | Строже v1-кадра 32 MiB; v1-лимиты страниц (default 256/max 4096) сохраняются |
| Max in-flight per MCP session / sessions per user | `4` / `4` | stdio-адаптер; очередь/ошибка `Busy`/`QuotaExceeded` |
| Audit hot retention / deny retention | `90 дней` / `30 дней` | Затем агрегация; связанные с pin — дольше |
| Unpinned research artifact retention | `30 дней` или последние `20` job-бандлов на актора | Пины/отчёты защищены; checkpoint-байты — по умолчанию persistence |
| Sidecar staging TTL | `24 ч` | Согласовано с `DEFAULT_STAGING_MAX_AGE_SECS` в GC |

### 8.2. Лимиты по уровням

| Ресурс | User | Actor (`Verified`) | Job | Sandbox | Примечание |
| --- | --- | --- | --- | --- | --- |
| `parallel_sandboxes` / `worker_slots` | `4` | `2` | `1` (на job) | `1` | Глобально `min(4, max(1, CPU-1))` воркеров по умолчанию; системный резерв ≥1 слота при возможности |
| `memory_bytes` | суммарно `8 GiB` | суммарно `4 GiB` | `2 GiB` hard / `512 MiB` soft | `2 GiB` hard | OS-лимит sandbox; при нехватке физической памяти — `InsufficientResources` |
| `ticks` | `200 000 000` / сутки | `50 000 000` / сутки | `1 000 000` soft / `10 000 000` hard | — | Детерминированный стоп на границе тика; крупные sweep — явный бюджет/одобрение |
| `cpu_seconds` | `4 ч` / сутки | `2 ч` / сутки | `20 min` soft / `60 min` hard | `60 min` | Safety-дедлайн; не влияет на `state_hash` |
| `wall_seconds` | `8 ч` / сутки | `4 ч` / сутки | `30 min` soft / `2 h` hard | `2 h` hard | Дедлайн хоста; ранняя остановка — отклонение в отчёте |
| `artifact_bytes` (новые durable-байты) | — | `2 GiB` soft / `4 GiB` hard (research) | `256 MiB` soft / `512 MiB` hard | — | Плюс существующая квота репозитория `RepoLimits`: soft 10 GiB / hard 12 GiB (факт) |
| `request_count` | `600` / мин, burst `60` | `120` / мин, burst `30` | `10 000` запросов / job | — | Token bucket; отдельно proposal/dry-run: `60` / час на актора (предложение) |
| `message_bytes` | — | `8 MiB` / мин входящих | — | — | Дополнительно лимит на одно сообщение из §8.1 |
| `trace_bytes` / `log_bytes` | — | — | `trace`: soft `64 MiB` / hard `256 MiB`; `log`: soft `16 MiB` / hard `64 MiB` | — | Ring v1 остаётся 16 384 default / 262 144 max записей; `TraceDropped` честный |
| `durable_bytes` (sidecar) | — | — | — | — | Per-repo sidecar (policy+ledger+audit+metadata): soft `128 MiB` / hard `256 MiB` (предложение), плюс research-артефакты по строке `artifact_bytes` |

Примечание: значения лимитов **не являются** обещанием производительности
или реализованной защиты; это исходная точка для калибровки после появления
раннера/бенчмарков (см. [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
[threat-model.md](threat-model.md) §4.5). При нехватке физической памяти/CPU
на хосте проверка `InsufficientResources` имеет приоритет над «формально
свободной» политикой.

## 9. Открытые вопросы и зависимости

### 9.1. Зависимости от карточек и документов

| Зависимость | Что нужно от неё |
| --- | --- |
| VIT-41 (read-only MCP) | Точка вызова `policy_check` в stdio-адаптере, лимиты сообщений/таймауты/ошибки `isError` с кодами `SimErrorV1`, отказ от raw-потоков в v1; согласование с [mcp-and-agent-host.md](mcp-and-agent-host.md) |
| VIT-42 (внешние интервенции/provenance v2) | Sidecar-хранилище proposal/approval/idempotency/provenance; общая транзакция/схема с бюджетными записями; порядок checkpoint-before/after и резервов; защита approval от расхода при бюджетном отказе |
| VIT-65 | Границы/владение реализацией бюджетного учёта и sidecar-схемой (уточнить в карточке) — этот документ даёт входные требования |
| VIT-36 / Research Grid (этап 8) | Очередь seed-sweep, result bundle, stop_reason, использование budget reservation и sandbox runner |
| VIT-23 (persistence P2–P4) | Sidecar/персистентность, retention/GC артефактов, интеграция с `RepoLimits`/`StorageUsage`; без изменения `ManifestV1`/`.vgo`/`.vgs` v1 |
| VIT-20 / docs/11 | Стоп-условия бюджет/квота, отчётность отклонений/exclusions, формат result bundle |
| ADR-0011/0012 + новый ADR | Нужен отдельный ADR/схема для sidecar-квот, retention sidecar и (если понадобится) новых кодов/полей; сейчас формат v1/v2 не меняется |
| VIT-43 / диагностика | Read-only экспозиция статуса бюджета/эффективных лимитов, если она понадобится агенту |

### 9.2. Открытые вопросы

1. **Единое или раздельное sidecar-хранилище?** Одна SQLite-БД с
   policy/ledger/audit + proposal/approval/provenance v2 или два хранилища с
   распределёнными транзакциями? Предложение: предпочтительно одно
   sidecar-хранилище с раздельными схемами/версиями и одним writer-сервисом;
   решение принять с VIT-42/VIT-65.
2. **Коды ошибок.** Достаточно ли переиспользования `SimErrorCode`
   (`QuotaExceeded`/`InsufficientResources`/`NoSpace`/`Busy`) или нужен
   версионированный `SimV2ExtensionCode` для бюджетных состояний (например,
   `BudgetExhausted`)? Предложение: пока переиспользовать v1-коды; новые коды —
   только отдельным ADR/версией.
3. **Wall/CPU-стоп и научная статистика.** Как именно в docs/11 оформлять
   остановленные по недетерминированному дедлайну прогоны (ITT vs exclusion/
   deviation) и требуется ли для них отдельный отчётный статус? Нужно
   согласовать с VIT-20.
4. **Идентичность и несколько пользователей/машин.** Как хост назначает
   `Verified` в локальном stdio/local-headless (ОС-пользователь, токен сессии,
   профиль); как учитывать общий компьютер с несколькими ОС-пользователями;
   кто владеет общим `repo`-бюджетом при смене пользователя.
5. **OS-изоляция на всех платформах.** Windows Job Objects / Linux cgroups v2 /
   macOS: какой fallback, если ОС-лимиты недоступны; разрешать ли untrusted
   Research jobs без жёсткой memory/CPU-изоляции (предложение: нет, только
   явный профиль доверия).
6. **Атрибуция CAS-байтов при дедупликации и форках.** Как делить уникальные
   байты checkpoint между job/актором, если объекты общие между ветками/форками
   и что делать при последующем GC: списанные `consumed` не возвращаются, но
   нужно ли хранить peak/created bytes или корректировать `Adjust`? Нужна
   согласованная формула с persistence.
7. **Retention и экспорт/импорт sidecar/research-артефактов.** Как переносить
   result bundle вне машины (без секретов и без изменения `.vgs` v1), какие
   поля обязательны для воспроизводимости; кто чистит удалённые/осиротевшие
   артефакты и как отражается `protected_excess`.
8. **Fair-share и приоритеты.** Должны ли веса задаваться пользователем/UI,
   как избежать starvation Research jobs при постоянном потоке Interactive;
   допустимо ли privileged-переопределение hard-квоты (предложение: только
   явное действие пользователя с записью в аудит, по умолчанию нет).
9. **Прозрачность для агента.** Нужны ли MCP-инструменты `GetBudgetStatus`/
   `CheckPolicy` в VIT-41 или достаточно ошибок и sidecar-аудита; не раскрывают
   ли они лишнюю информацию о других акторах (только own-scope).
10. **Rate-limit отказов и аудит-флуд.** Как ограничивать запись отказов в
    ledger/audit, не теряя значимые инциденты; нужен ли отдельный счётчик
    отказов/token bucket на запись аудита.
11. **Импорт `.vgs` и память.** Связать бюджет памяти/CPU импорта с VIT-23
    (большие дефолтные лимиты `.vgs` уже отмечены как риск в
    [threat-model.md](threat-model.md) §4.1/4.5); кто резервирует память до
    staging.
12. **Tamper-evidence.** Нужна ли хеш-цепочка/подпись ledger/audit (защита от
    локального процесса с правами пользователя) и в каком ADR; сейчас —
    только отдельный каталог/ACL и план.
13. **Распределённый/кластерный режим.** Часы, leases и агрегация между
    узлами (Virtual Cluster/будущий LAN) — вне текущего local-first
    предложения; при возврате потребуется отдельный дизайн/ADR.

## 10. Связанные документы

- [AGENTS.md](../../AGENTS.md), [docs/README.md](../README.md),
  [10-glossary.md](../10-glossary.md)
- [ADR-0011: Synapse](../adr/0011-synapse-agent-access-and-skills.md),
  [ADR-0012: внешние интервенции и провенанс](../adr/0012-external-interventions-and-provenance.md),
  [ADR-0008: Simulation Gateway v1](../adr/0008-simulation-gateway-v1.md),
  [ADR-0005: persistence CAS и `.vgs`](../adr/0005-persistence-cas-and-vgs.md)
- [15-synapse-decisions.md](../15-synapse-decisions.md),
  [14-nexus-decisions.md](../14-nexus-decisions.md),
  [11-scientific-protocol.md](../11-scientific-protocol.md),
  [persistence-spec.md](../persistence-spec.md),
  [13-debugger-contract.md](../13-debugger-contract.md)
- [sim-protocol-v1.md](../protocol/sim-protocol-v1.md),
  [sim-protocol-v2-extensions.md](../protocol/sim-protocol-v2-extensions.md),
  [save-format-v1.md](../protocol/save-format-v1.md)
- [threat-model.md](threat-model.md),
  [mcp-and-agent-host.md](mcp-and-agent-host.md)
- Код для сверки (только чтение):
  [retention.rs](../../crates/vitagene-persistence/src/retention.rs),
  [gc.rs](../../crates/vitagene-persistence/src/gc.rs),
  [error.rs](../../crates/vitagene-persistence/src/error.rs),
  [sim_v2.rs](../../crates/vitagene-protocol/src/sim_v2.rs),
  [registry.rs](../../crates/vitagene-protocol/src/sim/registry.rs),
  [reply.rs](../../crates/vitagene-protocol/src/sim/reply.rs),
  [manifest.rs](../../crates/vitagene-protocol/src/manifest.rs),
  [host.rs](../../crates/vitagene-scheduler/src/host.rs)

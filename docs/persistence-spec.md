# Персистентность, checkpoint-ы и эволюционная история

- **Статус:** принятая спецификация v1 (реализация поэтапно: P0–P4)
- **Аудитория:** coding agents и разработчики ядра
- **Язык реализации:** Rust
- **Область:** headless-first; для MVP UI не требуется
- **Связанные документы:** [ADR-0005](adr/0005-persistence-cas-and-vgs.md),
  [protocol/save-format-v1.md](protocol/save-format-v1.md),
  [02-architecture.md](02-architecture.md),
  [07-evolution-analytics.md](07-evolution-analytics.md),
  [08-roadmap-and-quality.md](08-roadmap-and-quality.md)

## 0. Миссия и инварианты

Реализовать долговременные, компактные, версионируемые сохранения мира,
эволюционные checkpoint-ы, восстановление и ветвление.

Обязательные инварианты:

- Сохранять **всё состояние, влияющее на будущую симуляцию**.
- **Не сериализовать** память ECS, указатели, GPU-буферы, дискриминанты Rust-перечислений
  и производные кэши «как есть».
- **Не требовать** проигрывания мира от генезиса для загрузки сохранения.
- **Никогда не аппроксимировать** восстановленное состояние молча.
- **Не обещать** ограниченный объём хранения, сохраняя неограниченную точную
  историю: применять явную политику retention и сообщать о закреплённых данных,
  превышающих квоту.
- Использовать существующие модули workspace; следовать [`AGENTS.md`](../AGENTS.md);
  никакого Python-тулинга (см. политику C#-first/file-based scripts); не
  устанавливать SDK без согласования.
- Не реализовывать несвязанные системы симуляции «ради персистентности»: пока
  ядро не готово, использовать фикстуры и адаптеры.

## 1. Архитектурное решение

Локальный **content-addressed репозиторий (CAS)** с неизменяемыми независимо
сжатыми Zstandard-бинарными объектами и транзакционным **SQLite-каталогом**.
Переносимые экспорты `.vgs` — индексированные бинарные контейнеры с независимыми
Zstd-фреймами.

> **Важно:** не сжимать весь контейнер одним Zstd-фреймом. Zstd — это кодек, а не
> контейнерный формат; единый фрейм лишает random access, инкрементальной записи
> и дедупликации.

```mermaid
flowchart TD
  S["Scheduler commit barrier"] --> P["Snapshot provider"]
  P --> E["Canonical binary encoder"]
  E --> H["BLAKE3 content hash"]
  H --> C["CAS object store / Zstd"]
  C --> M["Checkpoint manifest"]
  M --> D["SQLite catalog / branches / tags"]
  M --> X["Portable VGS export"]
  D --> R["Restore planner"]
  C --> R
  R --> V["Validate / migrate / rebuild"]
  V --> S
```

```text
worlds/<world-id>/
  catalog.sqlite
  objects/ab/cd/<64-hex-digest>.vgo
  staging/
  locks/
  exports/
```

- Каталог — изменяемый индекс; манифесты и объекты неизменяемы.
- CAS разделяется ветками внутри мира. Кросс-мировая дедупликация вне MVP.
- Вложенные ZIP/TAR не нужны. Portable-экспорт включает все объекты, достижимые
  из выбранных манифестов, ровно по одному разу и не требует внешнего репозитория.

## 2. Ответственность модулей

| Крейт | Ответственность |
| --- | --- |
| `vitagene-protocol` | Wire-схемы, type ID, реестр версий, каноническое кодирование |
| `vitagene-persistence` | CAS, сжатие, каталог, манифесты, checkpoint-сервис, restore, GC, import/export |
| `vitagene-replay` | Журнал входов, совместимость и верификация replay |
| `vitagene-scheduler` | Безопасный commit barrier, захват снапшота, атомарная замена мира |
| `vitagene-world` / `vitagene-cell` | Стабильные ID, snapshot-адаптеры, перестройка производных индексов |
| `vitagene-genome` | Неизменяемые blob-ы геномов, genome ID, валидация ссылок |
| `vitagene-lineage` | DAG происхождения, milestone-события, метрики поколений |
| `vitagene-analytics` | Исторические сводки, агрегаты, не зависящие от retention |

Направление зависимостей: **`vitagene-protocol` не должен зависеть от persistence
или крейтов симуляции.** Persistence потребляет snapshot DTO; scheduler/host
оркестрирует захват и восстановление. Циклические зависимости запрещены.

## 3. Контракт снапшота

Захват выполняется **только на границе закоммиченного тика**, после рождений,
смертей и разрешения действий. Мутации на короткое время приостанавливаются для
захвата согласованного неизменяемого представления; кодирование, сжатие и запись
идут в фоне.

- Ограниченная очередь: по умолчанию **1 активный + 1 ожидающий** захват;
  коалесцируются только автосохранения; ручные сохранения **никогда не
  отбрасываются молча**.
- Начинать с синхронной эталонной реализации; copy-on-write страницы добавлять
  после профилирования.
- Соблюдать бюджет памяти и backpressure. UI/CLI должны различать состояния
  `queued`, `writing`, `committed`, `failed`.

Обязательное состояние (когда соответствующая функция существует):

| Секция | Содержимое |
| --- | --- |
| **World** | World ID, размеры, топология, сценарий, тик, игровое время, конфигурация и версии правил |
| **Scheduler** | Фазы подсистем, аккумуляторы, запланированные события, следующие счётчики стабильных ID |
| **Cells** | ID, позиция, скорость, ориентация, возраст, целостность, ресурсы, энергия, ссылки на геномы, фенотип |
| **VM** | Регистры, память, IP, активный ген, состояние исполнения, таймеры, эпигеном |
| **Bonds** | ID концов, механические свойства, состояние транспорта, ожидающие сигналы |
| **Fields** | Концентрации химии, температура, свет, течения, рельеф, источники и стоки; оба буфера, если нужны |
| **Genetics** | Канонические неизменяемые байты геномов, версия ISA, параметры мутаций |
| **Randomness** | Алгоритм/версия PRNG и полное состояние потоков либо ключи/счётчики |
| **Physics** | Персистентное состояние solver-а, warm-start импульсы, если влияют на будущие тики |
| **Evolution** | ID линий, родительские связи, счётчики поколений, состояние milestone-детекторов |
| **Replay** | Курсор журнала, последовательность внешних входов, метаданные бэкенда и детерминизма |

**Производные данные:** пространственный индекс, буферы рендеринга, GPU-ресурсы,
UI-состояние, вычисляемые компоненты связности организмов и кэшированные метрики
можно перестраивать **только если** это не меняет будущее поведение. Любой кэш,
реально влияющий на симуляцию, либо сохраняется, либо нормализуется каждый тик в
reference mode. Транзиентные ECS entity handles не сохраняются; перед разрешением
ссылок перестраивается отображение стабильных ID.

## 4. Бинарный протокол v1

Канонические правила:

- явные little-endian скаляры фиксированной ширины и массивы с префиксом длины;
- канонический порядок по стабильному ID;
- float кодируется битами IEEE-754; нефинитные значения симуляции отклоняются,
  если схема явно не разрешает их; знаковый ноль сохраняется, если он влияет на
  семантику;
- никаких нативных `usize`, неявного padding, порядка итерации `HashMap` и
  неограниченных аллокаций;
- каждая секция имеет независимую схему; явные field/column ID и секции с длиной;
  неизвестные **опциональные** секции можно пропускать, неизвестные **обязательные** —
  ошибка;
- внутри версии схемы — фиксированные раскладки для плотных числовых массивов
  (SoA); развитие через явные миграции;
- предпочтительны небольшие рукописные кодеки на стандартном I/O (`byteorder`);
  `serde`/`postcard` допустимы только для неканонических метаданных при
  закреплённых и протестированных формате и версии; JSON — для диагностики, не
  для авторитетного плотного состояния.

### 4.1. Конверт объекта `.vgo`

Фиксированный заголовок **64 байта**:

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 4 | magic `VGO1` |
| 4 | 2 | версия конверта `u16` |
| 6 | 1 | кодек `u8` (`1` = Zstd) |
| 7 | 1 | flags `u8` |
| 8 | 2 | kind объекта `u16` |
| 10 | 2 | версия схемы `u16` |
| 12 | 4 | reserved, нули |
| 16 | 8 | длина без сжатия `u64` |
| 24 | 8 | длина сжатых данных `u64` |
| 32 | 32 | content digest |

Далее — ровно `compressed_length` байт (один Zstd-фрейм). Отклонять:
неподдерживаемые flags, неверные длины, trailing data, несовпадение хеша.
Хеш канонического preimage:

```text
BLAKE3("VGO1" || kind_le_u16 || schema_le_u16 || canonical_payload)
```

Уровень сжатия не входит в идентичность. Проверять длину после декомпрессии и
digest. Хеш — целостность/идентичность контента, **не аутентификация**.

Типы объектов (числовые ID резервируются навсегда; новые типы требуют обновления
реестра и тестов совместимости):

| Kind | Объект | Kind | Объект |
| --- | --- | --- | --- |
| 1 | Manifest | 8 | RngState |
| 2 | WorldConfig | 9 | SchedulerState |
| 3 | CellPage | 10 | LineageSegment |
| 4 | VmPage | 11 | JournalSegment |
| 5 | BondPage | 12 | AnalyticsSegment |
| 6 | FieldTile | 13 | PhysicsState |
| 7 | Genome | 14 | EvolutionState |

### 4.2. Чанкирование и дедупликация

- **Cell/VM pages** ключуются диапазоном стабильных ID (стартово 4096 ID на
  страницу); разреженные страницы содержат отсортированные ID и плотные колонки.
  Не перепаковывать все страницы при смерти клетки. Измерять фрагментацию
  разреженных ID; альтернативное бакетирование вводить только при необходимости
  и с версией.
- **Field tiles**: стартово 64×64 на поле/слой; пропускать default-тайлы только
  при явно заданной семантике default-значений.
- **Bond pages**: ключ по стабильному bond ID или каноническому ключу концов;
  выбрать одно правило и задокументировать.
- **Genome**: один канонический объект на каждый различный геном и версию ISA.
  Страницы клеток ссылаются на компактные checkpoint-локальные genome ID или
  стабильные digest-ы. При использовании локального словаря его ID должны быть
  стабильны между checkpoint-ами, чтобы не инвалидировать страницы.
- **Lineage и journal**: неизменяемые «запечатанные» сегменты (цель 1–4 MiB
  сырых данных); активный хвост захватывается как неизменяемый объект. Не хранить
  полную копию предков в каждом checkpoint-е.
- Хешировать канонические байты; при совпадении digest переиспользовать
  существующий объект. Сжатие по умолчанию: Zstd уровень 3 для автосейвов, 6 для
  ручных/экспорта; архивное пересжатие 9–12 — опционально после бенчмарков.
  Словари в MVP не используются; будущие словари версионируются и входят в
  dependency closure экспорта.
- Сжатие независимо на объект. Никакой квантизации авторитетного состояния;
  lossy-сводки — только отдельные объекты аналитики.

## 5. Манифест checkpoint-а и каталог

Манифест содержит:

- world ID, branch ID, tick, игровое время, причины checkpoint-а, ID родительского
  checkpoint-а (историческая ссылка, **не** требуется для реконструкции состояния),
  метрики поколений, engine build ID, ruleset hash, версию ISA, версию схемы
  снапшота, профиль детерминизма;
- отсортированные дескрипторы секций: `(kind, logical key, object hash, required)`;
- курсор журнала, канонический state hash.

`CheckpointId = digest манифеста`. Wall-clock метаданные, отображаемые имена и
pin-флаги живут в каталоге и **не входят** в state hash. State hash покрывает
каноническое авторитетное состояние, но не метаданные ветки, timestamps и сжатие.

Каждый манифест описывает **полное** логическое состояние, даже если большинство
объектов переиспользуются. Восстановление читает манифест и объекты напрямую, без
цепочек дельт. Родительская ссылка может указывать на удалённый (pruned)
checkpoint; лёгкие исторические метаданные при этом сохраняются или помечаются
как pruned. Родители в линии происхождения — отдельная сущность от родословной
checkpoint-ов.

Логическая схема SQLite-каталога (псевдокод, **не** готовая миграция):

```sql
worlds(id PRIMARY KEY, created_at, config_version);
branches(id PRIMARY KEY, world_id, name, head_checkpoint, fork_checkpoint);
checkpoints(id PRIMARY KEY, world_id, branch_id, parent_id, tick, created_at, state_hash, status);
checkpoint_tags(checkpoint_id, tag, PRIMARY KEY(checkpoint_id, tag));
checkpoint_objects(checkpoint_id, object_hash, PRIMARY KEY(checkpoint_id, object_hash));
objects(hash PRIMARY KEY, kind, schema_version, raw_bytes, stored_bytes);
leases(id PRIMARY KEY, owner, expires_at);
```

Требования:

- Реализовать типы, ограничения, индексы, внешние ключи и границы транзакций.
- Каталог: WAL и `synchronous = FULL` для долговечных коммитов.
- Живые бэкапы каталога — через SQLite backup API; **нельзя** копировать только
  основной файл во время записи WAL.
- Хранить dependency closure объектов или обходить ссылки манифеста при GC; не
  полагаться только на reference counts.

## 6. Триггеры checkpoint-ов и семантика поколений

Единой синхронной «генерации» в асинхронном мире клеток нет. Фиксировать:

- **глубину рождения** по вертикальной линии: основатель = 0; асексуальный
  ребёнок = parent + 1; при нескольких вертикальных родителях = max + 1; **HGT
  не увеличивает глубину** (см. [07-evolution-analytics.md](07-evolution-analytics.md));
- медиану/p95/max глубины по популяции, метрики по линиям и тик.

Не отождествлять максимальную глубину с поколением всего мира. Определить
настраиваемую метрику поколения популяции (по умолчанию **медиана глубины
рождения живых клеток**; может уменьшаться); пороги триггеров считать по
пересечениям с сохранёнными high-water marks ветки. У пустой популяции медианы
нет.

| Триггер | Начальная политика (настраиваемая) |
| --- | --- |
| **Manual** | Любой закоммиченный тик; по умолчанию закрепляется (pinned) |
| **Autosave** | Каждые 5 реальных минут, пока симуляция продвигается, или каждые 10 000 тиков — что раньше; коалесцировать |
| **Generation** | Каждые 100 шагов медианной глубины рождения (настраиваемо); состояние хранит `next_generation_threshold` и `highest_threshold_emitted` |
| **First stable multicellular lineage** | Стабильная многоклеточная линия: ≥4 связанных клетки, устойчиво 1000 тиков, подтверждённое размножение многоклеточной линии (расширенные критерии — Stable Multicellularity + Reproducing Multicellular Lineage, см. docs/12); детектор должен быть определён и протестирован |
| **New lineage** | Цель v1: дистанция ≥0.35 до предкового представителя, ≥8 живых потомков, устойчивость ≥600 тиков, ≥2 вертикальные передачи; параметры настраиваемые |
| **Population crash** | Замер раз в 60 тиков, окно 60 замеров, baseline — медиана окна (полное окно, baseline ≥20), срабатывание `P_now <= 0.2*baseline`, cooldown 3600 тиков, сохранение baseline и повторное взведение после 10 замеров ≥50% baseline |
| **Extinction** | `previous > 0 && current == 0`, одно событие на эпизод; на tick 0 пустой мир события не даёт; при совпадении с crash в одном тике причины коалесцируются |
| **User intervention** | Перед крупными правками среды/генома; опционально после |
| **Branch fork** | Сохранить состояние форка как защищённый checkpoint |

Правила:

- Детекторы milestone-ов испускают события, а не пишут файлы напрямую.
- Debounce, гистерезис, cooldown (по умолчанию 1000 тиков для некритичных
  milestone-ов), лимиты на категорию и коалесценция событий.
- Checkpoint может нести несколько причин.
- Точное восстановление «до события» требует заранее захваченного checkpoint-а
  или проверенного replay; **никогда не называть** состояние после события
  состоянием до события.
- Состояние детекторов сохраняется, чтобы после reload не дублировать milestone-ы.
- Значения — tuning defaults, а не биологические истины.

## 7. Retention и оценка объёма

Политика по умолчанию:

- последние **10 автосейвов** на ветку;
- часовые checkpoint-ы за **24 часа**, дневные за **7 дней**, недельные за **4 недели**;
- до **20 незакреплённых** эволюционных milestone-ов на ветку (по возрасту/важности);
- ручные пины и корни веток защищены до явного снятия.

Применять **объединение** правил, затем глобальные квоты репозитория:

- soft quota — по умолчанию **10 GiB**;
- hard quota — по умолчанию **12 GiB**;
- считать физически уникальные stored bytes плюс накладные расходы каталога/staging;
  резервировать место под активные записи.

Вытеснять сначала самые старые малозначимые незакреплённые checkpoint-ы. Если
защищённые данные превышают квоту — сообщать о storage pressure и отклонять новые
сохранения, которые не помещаются; **никогда не удалять пины молча**. Лёгкие
исторические сводки хранить отдельно; точное состояние удалённых checkpoint-ов
недоступно, если только его не покрывает проверенный replay.

Иллюстративная оценка (не гарантия):

- 100 000 клеток × 256 сырых байт = 25,6 МБ; 1 000 000 клеток = 256 МБ (без
  полей, связей, геномов и накладных расходов).
- При гипотетическом сжатии 3:1 полезная нагрузка клеток — 8,53 МБ / 85,33 МБ.
- При 100 checkpoint-ах и изменении 10% сжатых страниц на каждом для 1M клеток:
  ~930 МБ против ~8,53 ГБ без дедупликации.
- Если двигаются все клетки и меняется VM-состояние, меняются почти все страницы;
  дедупликация тогда помогает в основном неизменяемым геномам и статичным полям.

**Не закладывать 10% churn или 3:1 сжатие в приёмочные тесты.**

### Опциональная фаза 2: lossless XOR-дельты

- Только для страниц фиксированного размера в одной схеме; сжимать независимо.
- Использовать, только если дельта как минимум на **25% меньше** полного фрейма
  с учётом метаданных.
- Хранить base hash, target hash и длины. Максимальная глубина цепочки — **4**,
  периодические полные якоря; GC обходит base-ссылки; экспорт по умолчанию
  материализует полные объекты.
- Сохранять полный путь v1; реализовывать дельты только после измеримой выгоды.
- Избегать общих бинарных диффов всего мира и неограниченных цепочек дельт.

## 8. Атомарное сохранение, crash recovery и GC

Порядок сохранения:

1. Взять координацию писателя репозитория; захватить закоммиченное состояние на
   tick barrier.
2. Закодировать страницы, посчитать хеши, переиспользовать проверенные
   существующие объекты либо записать уникальные временные файлы в той же ФС.
3. Сделать flush/sync объектных файлов, атомарно опубликовать без перезаписи
   конфликтующих объектов, синхронизировать каталоги, где поддерживается.
   Проверить длины/хеш; если durability-примитивы не поддерживаются —
   задокументировать ограничения.
4. Опубликовать объект манифеста тем же процессом.
5. Одной SQLite-транзакцией вставить записи каталога, связи объектов, теги и
   обновить head ветки (сравнить с ожидаемым предыдущим head, чтобы устаревшее
   асинхронное сохранение не откатило head назад). Коммитить только после
   долговечности объектов.
6. Подтверждать успех только после коммита. При ошибке сохранять предыдущий head;
   staging/orphan-объекты могут остаться для GC.

**GC:**

- Mark from retained checkpoints, branch roots, active save/restore/export leases
  и всех транзитивных зависимостей; sweep unmarked после grace period (по
  умолчанию **24 ч**).
- Координация GC с писателями и читателями через блокировку репозитория/leases;
  в MVP допустима грубая эксклюзивная блокировка для GC и разделяемая для
  restore/export.
- Не удалять объект, пока читатель может его открыть.
- **Crash recovery:** удалять устаревший staging, проверять head-ы каталога,
  сообщать об отсутствующих/повреждённых объектах, предлагать последний
  проверенный checkpoint; **никогда не загружать молча другой**.
- `verify` в режимах full и quick.
- Восстановление каталога из манифестов — best-effort: пины, имена и head-ы веток
  могут потребовать отдельного бэкапа каталога. Бэкапы хранить отдельно.

## 9. Portable-контейнер `.vgs`

Одиночный файл с индексом случайного доступа и независимо сжатыми записями `.vgo`.

**Заголовок (32 байта):**

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 8 | magic `VITASAVE` |
| 8 | 2 | major `u16` |
| 10 | 2 | minor `u16` |
| 12 | 4 | flags `u32` |
| 16 | 16 | reserved, нули |

Далее — записи объектов (полные конверты `.vgo`). В конце — индекс и footer.

**Индекс `VGIX`:**

- magic `VGIX`;
- version `u16`, reserved `u16`;
- `root_count u32`, `entry_count u32`;
- root digests: `root_count × 32` байт;
- отсортированные записи: `(digest[32], offset u64, record_length u64)`.

**Footer (64 байта):**

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 8 | magic `VGSEND01` |
| 8 | 8 | `index_offset u64` |
| 16 | 8 | `index_length u64` |
| 24 | 8 | `total_file_length u64` |
| 32 | 32 | BLAKE3 digest индекса |

Все целые — little-endian. Индекс и footer не сжимаются. Корневые манифесты
могут включать опциональную историю; экспорт по умолчанию — один самодостаточный
checkpoint. Внутри контейнера нет путей; распаковка в произвольные пути не
выполняется.

**Валидация и лимиты:**

- проверять offset-ы с checked-арифметикой, непересечение диапазонов, границы,
  counts, дубли digest-ов, замыкание корней и хеши;
- настраиваемые лимиты: raw size объекта (по умолчанию **64 MiB**), Zstd window
  (по умолчанию **64 MiB**), суммарный decompressed объём, число записей, число
  клеток мира;
- потоковое декодирование; отклонять decompression bombs и некорректные фреймы;
- экспорт: писать во временный файл-сосед, sync, атомарный rename;
- импорт: в staging, проверять полное замыкание до коммита каталога; сохранять
  исходные ID; коллизии обрабатывать явно; **не перезаписывать** существующие
  head-ы веток без явного намерения пользователя;
- неизвестный major — отказ; minor принимается, только если понятны все
  обязательные flags и схемы.

Формат документируется в [`protocol/save-format-v1.md`](protocol/save-format-v1.md);
golden-бинарные фикстуры поддерживаются в тестах.

## 10. Восстановление, replay и ветвление

**Restore pipeline:**

1. resolve checkpoint;
2. validate manifest и совместимость;
3. загрузить/декомпрессировать/проверить хеши объектов;
4. мигрировать DTO при необходимости;
5. выделить мир в изоляции;
6. восстановить стабильные ID и ссылки;
7. перестроить производные индексы;
8. проверить state hash (до миграции; после миграции — новый хеш) и инварианты;
9. атомарно заменить живой мир на scheduler barrier.

Неудачный restore оставляет текущий мир неизменным. Восстановленный мир стартует
**на паузе**. GeneVM во время загрузки не исполняется.

**Replay — дополнение, а не авторитетная персистентность:**

- Журналировать только внешние недетерминированные входы (правки мира, команды,
  изменения сценария) с тиком, фазой и стабильным порядковым номером; писать seed
  и все необходимые внешние данные.
- **Не логировать каждое действие клетки** по умолчанию.
- В детерминированном CPU reference mode: replay от ближайшего checkpoint-а и
  сравнение периодических канонических state hash (по умолчанию каждые **1000
  тиков**).
- Точный откат к произвольному тику возможен только при совместимых
  engine/ruleset/ISA и полном журнале.
- GPU/параллельные float-режимы могут не быть бит-в-бит детерминированными:
  маркировать как snapshot-only или verified replay, если детерминизм доказан.
- Одного seed недостаточно. Нужны стабильный порядок итераций/редукций и явные
  PRNG-потоки; проверять бенчмарками при разном числе потоков.

**Ветвление:**

- Загрузка старого checkpoint-а для просмотра не мутирует историю.
- Продолжение с него по умолчанию создаёт **новую ветку**.
- Fork разделяет объекты CAS; изменения создают новые объекты.
- Слияние миров в MVP отсутствует. Журнальные сегменты после форка — локальны
  для ветки.
- Исходная история остаётся read-only, пока пользователь явно не запросит pruning.

## 11. Версионирование и миграции

Разделять версии:

- контейнера (`.vgs`);
- конверта объектов (`.vgo`);
- схемы каждой секции;
- ISA GeneVM;
- правил симуляции (ruleset version/hash);
- engine build ID.

Правила:

- Никогда не переиспользовать ID и не переинтерпретировать старые значения opcode.
- Поддерживать чтение v1 и явные пути миграции для будущих версий.
- Миграции работают над DTO, а не над сырой памятью ECS, и создают новый
  checkpoint с provenance; оригиналы остаются целы.
- Различать **структурную совместимость** (можно загрузить) и **поведенческую**
  (можно продолжить точно). Если старые правила недоступны, требуется явное
  согласие на миграцию; нельзя утверждать, что эволюция будет идентичной.
- Неизвестные обязательные поля или несовместимая ISA — отказ с понятной
  диагностикой.
- Golden-фикстуры в тестах; тестировать миграции и отказ от downgrade.

## 12. Публичные интерфейсы и CLI

Иллюстративный API (адаптировать к существующим Rust-типам; не выставлять
внутренности хранилища в ECS):

```rust
pub trait SnapshotProvider {
    fn capture_committed(&self) -> Result<WorldSnapshot, SnapshotError>;
}

pub trait CheckpointStore {
    fn commit(&self, snapshot: &WorldSnapshot, request: SaveRequest)
        -> Result<CheckpointId, PersistenceError>;
    fn load(&self, id: CheckpointId) -> Result<WorldSnapshot, PersistenceError>;
}
```

Публичные операции:

- список checkpoint-ов с фильтрами по ветке, тику, поколению, причине;
- прогресс сохранения; логический и физический размер; коэффициент дедупликации;
- verify, export/import, pin/unpin, fork, retention dry-run, GC dry-run.

Команды CLI (реализованы в `vitagene-headless`, VIT-105; exit codes: `0` —
успех, `1` — операционная ошибка/найденные проблемы, `2` — ошибка аргументов):

```sh
vitagene-headless worlds list|show|manifest [--data-dir DIR] [--json]
vitagene-headless checkpoints list|show|manifest --world W [--branch B] [--tick-min N --tick-max N] [--pinned] [--tag T] [--reason R] [--include-pruned] [--json]
vitagene-headless verify --world W [--full] [--checkpoint ID] [--json]
vitagene-headless fsck --world W [--repair [--dry-run] [--repair-head]] [--json]
vitagene-headless gc --world W --dry-run|--apply [--grace-secs N] [--staging-max-age-secs N] [--now N] [--no-staging]
vitagene-headless retention --world W --dry-run|--apply [policy options] [--now N]
vitagene-headless backup --world W --output NEW_FILE
vitagene-headless restore --backup FILE (--target NEW_FILE | --target-dir NEW_DIR | --world NEW_DIR)
vitagene-headless quota show|set|ledger [--scope S] [--unit U] [--soft N] [--hard N] [--limit N]
vitagene-headless research prune --world W --tick N [--branch B] [--dry-run]
vitagene-headless leaderboard import|export|verify|list|pin|hall-of-fame|compare ... [--json]
vitagene-headless pin --world W --checkpoint ID [--unpin]
vitagene-headless tag --world W --checkpoint ID [--add T]... [--remove T]... [--list]
vitagene-headless export --world W --checkpoint ID... --output FILE.vgs [--container v1|v2]
vitagene-headless import FILE.vgs --world W [--collision fail|skip] [--head never|fill|replace] [--created-at N]
vitagene-headless migrate --world W --checkpoint ID --target-branch HEX [--dry-run] [--pinned] [--tag] [--created-at N]
vitagene-headless replay --journal FILE [--checkpoint REPO[#ID]] [--ticks N] [--hash-checks FILE] [--hash-checks-out FILE] [--hash-every N] [--json-out FILE] [--checkpoint-out DIR]
```

- `verify --full` декодирует все секции v1/v2, проверяет canonical re-encode,
  world_id/tick и state hash; `snapshot_issues` и `sections_checked` добавлены в
  `VerifyReport`. Повреждённые CAS-объекты остаются `corrupt_objects`.
- `fsck` по умолчанию read-only; `--repair --dry-run` показывает план без
  мутаций; `--repair` в одной SQLite-транзакции перестраивает
  catalog/objects/checkpoints/checkpoint_objects/branches из валидированных
  CAS-манифестов (повреждённый каталог отправляется в quarantine
  `.fsck-corrupt*`), а `--repair-head` требуется отдельно для смены head.
  Повреждённые CAS-объекты никогда не удаляются; repair идемпотентен, а
  неразрешённые проблемы оставляют exit code `1`.
- Backup/restore каталога: restore разрешён только в новый путь; CAS-объекты в
  каталожный backup не входят.

### Leaderboard snapshot archive (VIT-143, ADR-0021)

- **DTO/канонический артефакт:** `vitagene_protocol::leaderboard_archive::
  LeaderboardSnapshotV1` (`vitagene.leaderboard-snapshot` v1) фиксирует
  `world_id`, `branch_id`, `tick`, `state_hash`, `SnapshotRefV1`, версии
  ruleset/ISA/snapshot schema/palette/phenotype/fitness/protocol minor,
  query filters/sort/top-N, top-N строк с явными `career_ref` +
  `ScorecardV1`-агрегатами и summary (`partial`/right-censored/evicted/
  truncated). Канонический JSON — pretty JSON с фиксированным порядком полей и
  завершающим `\n`; `digest` = BLAKE3 hex канонического тела с пустым
  `digest`. Импорт принимает только побайтово-канонический JSON с известными
  полями и проверяет digest; подмена поля/digest/байтов отклоняется
  `ProtocolError::DigestMismatch`/`InvalidPayload`.
- **Хранение:** `LeaderboardArchive` (`vitagene-persistence`) кладёт JSON в
  существующий `ResearchArtifactStore`
  (`<world>/research_artifacts/objects/...`), а в sidecar v2 SQLite — только
  bounded metadata (`ResearchJob`/`ResearchArtifact`, label
  `leaderboard-snapshot`, media type
  `application/vnd.vitagene.leaderboard-snapshot.v1+json`, content hash, size,
  pin/expiry, `SidecarContext`). Снимок отсутствует в `ManifestV1`,
  `state_hash`, `ObjectKind`, `.vgo`/`.vgs`; промптов/секретов и свободного
  текста не хранит. `publish_snapshot`/`import_snapshot_bytes` проверяют digest
  до записи, идемпотентны для того же `artifact_id`/содержимого и возвращают
  `SidecarConflict` при конфликте. `load_snapshot`/`verify_all` проверяют blob
  BLAKE3 (`CorruptObject`), размер метаданных, каноничность JSON и digest
  (`PersistenceError::Protocol(DigestMismatch)`).
- **Retention/pin/quota:** `set_snapshot_pinned` +
  `Catalog::{set_research_artifact_pinned, set_research_job_pinned}`
  управляют pin-флагом. `prune_expired` использует существующий pin-aware
  research prune: pinned expired metadata и их blob-ы (включая общие)
  сохраняются, unpinned unique blob-ы удаляются с возвратом байтов в квоту
  через `adjust_consumed_quota`; при жёсткой квоте новые записи отклоняются
  `SidecarQuotaExceeded`, а существующие pinned данные не удаляются.
- **Экспорт/сравнение/Hall of Fame:** `vitagene-analytics::leaderboard_archive`
  даёт чистые функции `build_leaderboard_snapshot`,
  `export_leaderboard`/`build_export_document` (JSON/CSV/Markdown с
  units/raw/derived, явными `Unavailable`/censored-пометками,
  детерминированным порядком строк и CSV-экранированием),
  `compare_snapshots` (`Comparable` только при совпадающих
  версиях/query/base_hz; иначе `Incomparable { reasons }`, без тихого diff;
  seed-прогоны с одинаковыми версиями сравнимы, `ruleset_hash` — провенанс),
  `build_hall_of_fame` (доски best-by-category + эволюция по тикам/поколениям).
- **CLI:** `vitagene-headless --leaderboard-out FILE [--leaderboard-group ...]`
  пишет канонический снимок из финального состояния прогона, не меняя
  `state_hash`/RNG; `vitagene-headless leaderboard
  import|export|verify|list|pin|hall-of-fame|compare` работает поверх
  `--world`; import по умолчанию pinned, `--unpinned --expires-at-tick N`
  участвует в `research prune`. `compare` возвращает exit code `1` при явном
  `Incomparable` или ошибке проверки. Тесты:
  `crates/runtime/protocol/tests/leaderboard_archive.rs`,
  `crates/runtime/analytics/tests/leaderboard_archive.rs`,
  `crates/runtime/persistence/tests/leaderboard_archive.rs`,
  `apps/headless/tests/leaderboard.rs`.

### Diff/compare checkpoint-ов и веток (VIT-106)

Read-only API `vitagene_persistence::diff` (реэкспорт из корня крейта):
`WorldRepository::diff_checkpoints(left, right, options)` и
`compare_branches(left_branch, right_branch, options)` возвращают
`CheckpointDiff` / `BranchCompareReport`. Коллекции
`DiffCollection::ALL`: world config, scheduler, cells, vm, bonds, fields,
genomes, rng, lineage, physics, evolution, replay, analytics. Сравнение идёт по
декодированным полям DTO (не short-circuit по hash), с детерминированными
путями изменений и summary `added/removed/modified`; пагинация
`DiffOptions { offset, limit }` ограничена `MAX_DIFF_LIMIT` и `has_more`.
LCA/divergence вычисляется по parent links, затем по fork metadata ветки; при
отсутствии данных возвращается честный `Unavailable` с `lca_checkpoint_id =
None`. Смешанный diff v1/v2 отклоняется typed-ошибкой `InvalidRequest`;
отсутствующие/повреждённые/припруненные checkpoint-ы дают существующие
typed-ошибки; репозиторий и `state_hash` не мутируются.

Для сверки порядка вытеснения карьер откройте коллекцию `Scheduler` в
`WorldRepository::diff_checkpoints` или в результате `compare_branches`.
Поля `careers.capacity` и `careers.evicted` показывают вместимость архива и
число вытесненных записей. Изменения записей видны в `careers.live` и
`careers.archived`. Если у снимков различается идентификатор клетки на одной
и той же позиции очереди, поле `careers.archived[i].cell_id` показывает
первую такую позицию (от нуля) и оба идентификатора. Изменение счётчиков
в более ранней записи не скрывает эту разницу. Поле `careers.present`
показывает, что расширение есть только в одном из двух снимков.

### Replay runner/player (VIT-102)

`vitagene-replay` экспортирует `ReplayReport` (`vitagene.replay-report` v1,
переиспользует `FirstMismatchingCheck`, интервал
`[prior_matching_tick, mismatch_tick]` и `HONESTY_CAVEAT`) и закрывает разрывы
`seq` (`ReplayError::SequenceGap`: последовательность должна быть непрерывной,
`0 -> 2` отклоняется; пропуск индекса сегмента — `InvalidSegmentOrder`).
`ReplayLog` хранит необязательные `ReplayCompatibility`-метаданные, которые
добавляются в заголовок canonical JSONL аддитивно (`compatibility`); старые
JSONL без поля читаются, layout v1/v2 сохранений не меняется.

У новых журналов JSONL, манифестов прогона и описаний артефактов есть
`genesis_binding_v1` — 64 шестнадцатеричные цифры в нижнем регистре.
Это BLAKE3 от конкатенации байтов ASCII `vitagene-replay-genesis-v1`,
32 байтов `ruleset_hash_for_config` с фиксированным `WorldId` из ASCII
`vitagene-genesis`, 32 байтов дайджеста первого интернированного генома
и 32 байтов `genesis_digest`. Остальные слоты набора основателей и явно
заданные позиции уже входят в запись генезиса. Исходная запись и двоичные
сегменты журнала не меняются.

`ReplayLogSnapshot` содержит двоичные сегменты, активные записи, ограничения
размера и курсор. У такого снимка журнала нет заголовка JSONL, поэтому
`ReplayLog::restore` оставляет `genesis_binding_v1` и `compatibility` пустыми.
При загрузке контрольной точки `Simulation::from_snapshot_v2` заново вычисляет
привязку из сохранённых конфигурации, хранилища геномов и записи генезиса.
Хранилище сохраняет геном первого основателя даже после вымирания всех
клеток. Внешний файл JSONL для загрузки мира не требуется.

Несовпадение привязки завершает проверку до первого шага с ошибкой
`genesis_mismatch`. Для полного журнала без привязки требуется ожидаемый
контрольный хеш на тике из проверяемого интервала, кратном шагу сверки.
Иначе возвращается `unverified_genesis`. Контрольные хеши старого формата
проверяют только наблюдаемые на указанных тиках данные `state_hash`.
Они не доказывают тождество всех исходных настроек.

`vitagene-scheduler::run_replay` (и `apply_replay_input`) — runner/player:
- проверяет `ReplayCompatibility` (engine_build_id, ruleset_hash, isa_version,
  determinism_profile): `Incompatible`/`SnapshotOnly` возвращаются typed
  ошибкой до первого шага;
- выравнивает внешний журнал с журналом симуляции/checkpoint: полный журнал
  обязан совпасть с применённым префиксом, суффикс может начинаться с
  `last_seq + 1`, позиция курсора ведётся через `ReplayLog::next_record`;
- декодирует канонические внешние входы (`ScenarioChange` genesis и
  `VGV2INT1`-интервенции `GenomeInject`/`EnvironmentEdit`) и применяет их по
  тику/фазе до шага/проверки; неизвестный kind, повреждённый/неканонический
  payload, разрыв или неверный порядок — typed ошибки без мутации мира
  (preflight + откат по снимку при ошибке после шагов);
- снимает периодические `state_hash` с шагом `HashCheckCadence`, сравнивает с
  ожидаемым файлом/последовательностью и останавливается на первом
  расхождении; при mid-checkpoint replay ожидаемые проверки до стартового тика
  считаются согласованным префиксом (`ignored_prefix_check_count`), проверка на
  стартовом тике включается;
- применённые записи дописываются в журнал симуляции, поэтому
  checkpoint -> replay N -> checkpoint -> продолжение совпадает с непрерывным
  прогоном и даёт те же hash-check.

CLI `vitagene-headless replay` поддерживает genesis-replay по JSONL (`--journal`)
и продолжение из v2 checkpoint-репозитория (`--checkpoint REPO[#ID]`, по
умолчанию head ветки headless), пишет детерминированный JSON-отчёт
(`--json-out`), фактические hash-check (`--hash-checks-out`; существующий файл
в `--hash-checks` трактуется как ожидаемый, отсутствующий — как выходной), и
новый checkpoint (`--checkpoint-out`). Exit code `0` только при
`status=compatible`; несовпадение/ошибка печатают отчёт с
`first_mismatching_check=null` для typed-ошибок и возвращают ненулевой код.

Зависимости (подобрать совместимые версии в workspace, без непроверенных пинов):
`zstd`, `blake3`, `rusqlite` (bundled при необходимости), `thiserror`, `tempfile`;
для тестов — `proptest`, `criterion`. Типизированные ошибки и структурированные
логи. Не раскрывать произвольные пути хоста через инструкции генома.

### StateRootHash v2 и полнота авторитетного состояния (VIT-34, ADR-0022)

- Введён отдельный placement-independent логический корень
  `StateRootHashV2` (домены `vitagene-state-root-v2`/`.../leaf`/
  `.../collection`, `algorithm_version = 2`) над 28 обязательными логическими
  коллекциями (`WorldConfig`, `SchedulerControl`, `SchedulerCounters`,
  `AuditLedger`, `Allocator`, `Cell`, `VmState`, `Bond`,
  `TransmissionJunction`, `Genome`, `LineageEvent`, `RngStream`,
  `PhysicsState`, `PhysicsBody`, `FieldState`, `FieldBlock`, `PendingAction`,
  `DivideRequest`, `Heading`, `PendingAttach`, `PendingHgt`, `Reinforcement`,
  `Reservation`, `OrganismComponent`, `OrganismEdge`, `CareerState`,
  `CareerRecord`, `InstructionCounter`). Ключи типизированы и сортируются
  численно; `FieldBlock` — dense-блоки фиксированного `64×64` независимо от
  `chunk_size`; `schema_version` коллекции = 1. `chunk_size`,
  `sim_state_hash`, derived surface markers и replay/journal исключены.
- `ManifestV1`/`VGSTATE1`/`CheckpointId`/`.vgo`/`.vgs` v1/v2 не изменены;
  `StateRootHashV2` вычисляется через `WorldSnapshotV2::state_root_v2()`,
  `Simulation::state_root_v2(world_id)` и
  `LoadedCheckpointV2::state_root_v2()` и не подменяет поле `state_hash`
  манифеста. Диагностика расхождений — `diff_state_root_v2` с первым
  расхождением коллекции/листа и honesty caveat (аналогично replay
  `FirstMismatchingCheck`).
- **Порядок смертей в пределах одного тика.** В `StateRootHashV2` записи
  `CareerRecord` упорядочены по `CellId`. Позиция в очереди архива в корень
  не входит. Например, при вместимости 2 очереди `[1, 2]` и `[2, 1]` с
  одинаковыми записями о смерти в одном тике дают одинаковый корень.
  После гибели клетки 3 останутся `[2, 3]` и `[1, 3]`. Это влияет на выборку
  рейтинга. Ход симуляции и её `Simulation::state_hash` остаются одинаковыми.
  Секция планировщика хранит исходный порядок, поэтому `WorldSnapshotV2::state_hash`
  различается уже до вытеснения. Для точной сверки очереди используйте
  `diff_checkpoints` или сравните `scheduler.careers.archived` без сортировки.
- При загрузке `LineageStateV2` глубину сверяют в порядке `event_id`.
  Позднее повторное появление родительского генома не меняет глубину
  уже родившейся клетки. Если входные номера заданы в произвольном порядке,
  сохраняется прежняя проверка ацикличности и глубин по геномам на
  начальном отрезке, содержащем все нужные зависимости. После продолжения
  такого мира новые события проверяются последовательно. Повторная загрузка
  не пересчитывает исходные глубины по будущим мутациям.
  Цикл без более раннего источника, отсутствующий донор, повтор номера или
  переполнение следующего номера отклоняются. Индекс глубин и судеб строится
  заново из событий, формат секции не изменился. См. [§ 7.1](07-evolution-analytics.md).
- Additive scheduler extension v12 (`SchedulerLongStateV2`) явно хранит
  `external_matter_input_raw`, глобальный `vm_instructions_u128` и
  отсортированные scoped-счётчики инструкций по клеткам; legacy-захват
  `Simulation::to_snapshot_v2` остаётся байт-идентичным (extension не пишется),
  полный захват — `to_snapshot_v2_complete`; `age_ticks: u64`,
  lifecycle-резервы/таймеры, pending actions/attach/HGT/headings/reservations,
  RNG-потоки, повторные lineage-события/рёбра, эпигеном/полярность,
  phenotype/envelope и career-записи входят в корень. Старые v2-снимки без
  v12 читаются (replay-fallback для external matter, global из legacy `u64`,
  пустые scoped); старые reader-ы отвергают v12 типизированно.
- [Страницы больших снимков](adr/0033-paged-checkpoint-sections.md) сохраняют
  поле, историю компонентов и планировщик в обязательных объектах схемы 3
  при размере секции свыше 64 МиБ. Для истории свыше 1 048 576 клеток
  используется расширение 13 и то же разбиение независимо от размера.
  Предел истории в 8 388 608 записей отделён от числа живых клеток.
  Все страницы входят в зависимости единого манифеста. При ошибке записи
  прежняя вершина ветки остаётся доступной. Для вмешательства обе точки
  публикуются и закрепляются вместе. При сборке мусора сохраняются
  зависимости обеих точек. См. [формат страниц](protocol/save-format-v1.md#страницы-в-снимках-v2-vit-209)
  и [границы работы хоста](protocol/sim-protocol-v1.md).
- В обычной настольной сессии количество записей родства и размер полей
  не расходуют квоту работы на снимок. Квоту можно явно задать для хоста.
  При открытии локального хранилища с настройками по умолчанию старые
  цельные секции схемы 2 этих трёх видов читаются до 256 МиБ. Повторное
  сохранение разбивает их на страницы для экспорта в стандартный VGS.
- По [ADR-0063](adr/0063-expanding-world.md) команда расширения сохраняет
  исходный мир и создаёт отдельную ветвь с закреплённым полным снимком на
  том же тике. Журнал новой ветви начинается с этого состояния. Сторона
  сетки восстанавливается из конфигурации v2, независимо от состава сеанса.
  Предел для полей составляет 3 211 264 узла при лимите секции 256 МиБ.
  Ошибка записи не активирует расширенный мир.
- [ADR-0050](adr/0050-compact-organism-history.md) сохраняет большие
  родословные в виде наборов битов и списков. Суммарно допускается до
  268 435 456 номеров групп, после кодирования до 256 МиБ на секцию.
  Предки не отбрасываются. Внешние границы отдельных объектов и VGS
  остаются прежними.
- Хост, контрольные точки вмешательства, резерв для отката и обычный
  экспорт CLI используют полный захват. Для обмена со старыми версиями
  предусмотрен явный профиль [`legacy-v11`](../apps/headless/README.md).
  При проверке артефактов текущего профиля сверяются привязки генезиса
  и корень полного состояния до и после восстановления.
- Diff v2 (`diff/v2.rs`) отражает изменения `long_state`; потерянные/битые/
  неподдерживаемые секции и версии остаются типизированными ошибками, а
  roundtrip/continuation сохраняют legacy `state_hash` и `StateRootHashV2`.

### Публикация вмешательства на паузе

Хост сохраняет исходную вершину ветки и готовит новое состояние в
отдельной симуляции. Для обеих контрольных точек он проверяет ограничения
формата и бюджет восстановления, если он задан. Хранилище готовит объекты и
манифесты в CAS. При подготовке второй точки учитываются и ожидающие
регистрации объекты первой. Проверка доступного места не резервирует
байты на диске.

Одна транзакция SQLite `IMMEDIATE` проверяет повтор, регистрирует обе
закреплённые точки, сверяет вершину ветки, полномочия и одобрение,
расходует право и квоту, записывает происхождение и ответ на повтор.
Первая точка ожидает исходную вершину, в том числе пустую, вторая —
первую точку. При ошибке до фиксации транзакция откатывается целиком.
Только после успешного `COMMIT` хост меняет работающую симуляцию и
журнал. При потере ответа можно повторить запрос по тому же ключу
с теми же привязками [протокола v2](protocol/sim-protocol-v2-extensions.md).

Блокировка записи действует внутри экземпляра хранилища. Для разных
экземпляров SQLite последовательно выполняет регистрацию и проверку
ссылок при откате. Перед новой регистрацией проверяются наличие и
длина файла. При откате удаляются только созданные в этой попытке
объекты без записи в каталоге. В случае сомнений файлы остаются для
сборки мусора. После сбоя процесса до `COMMIT` тоже могут остаться
файлы без ссылок. Эта гарантия не распространяется на одновременное
внешнее обслуживание каталога и не исправляет старые неполные записи.

## 13. План реализации и приёмочные ворота

### P0 — протокол и фикстуры

- DTO, реестр типов/версий, канонический encoder/decoder, конверт `.vgo` и хеш.
  Фикстуры: world, cells, VM, bonds, fields, genome, RNG.
- Golden byte-тесты, тесты некорректного ввода, ограниченные аллокации,
  детерминированное кодирование независимо от порядка вставки.
- **Ворота:** одинаковые входы → одинаковые байты; любые повреждённые входы →
  ошибка без паники/OOB/перерасхода памяти.

### P1 — долговечный CAS и checkpoint-репозиторий

- Zstd-объекты, миграции SQLite, манифесты, атомарный commit, list, restore,
  verification.
- **Ворота:** roundtrip фикстуры даёт точный state hash; неизменённый второй
  снапшот не создаёт новых state-объектов (манифест может отличаться); изменённая
  страница создаёт только изменённые объекты; отсутствующий/повреждённый объект
  приводит к ошибке без изменения живого мира.

### P2 — интеграция и эволюционные milestone-ы

- Scheduler barrier, восстановление стабильных ID, политики сохранения,
  milestone-детекторы, ветвление, retention/GC.
- **Ворота:** save at N → continue M → reload N → run M → сравнить финальный state
  hash в CPU-детерминированном режиме. Тесты порогов поколений при асинхронных
  рождениях, падении популяции, пустой популяции, изоляции веток, pin-retention и
  исчерпании квоты.

### P3 — portable-экспорт и replay

- Indexed reader/writer `.vgs`, standalone import, журнал, проверка replay, хуки
  миграций.
- **Ворота:** export/import в пустой репозиторий → совпадение state hash. Отклонять
  усечённый footer, перекрывающиеся offset-ы, отсутствующую зависимость,
  превышающий лимит Zstd-фрейм, неизвестную обязательную секцию и неподдерживаемый
  major. Crash injection до/после каждой границы публикации/транзакции: предыдущий
  закоммиченный checkpoint остаётся читаемым.

### P4 — производительность

- Бенчмарки 10k / 100k / 1M клеток, низкий/высокий churn, повторяющиеся геномы,
  плотные поля. Отчёт: capture pause p50/p95, wall time сохранения, время restore,
  пик RSS, raw/stored bytes, уникальные байты на checkpoint, время и пропускная
  способность GC.
- Начальная цель для 100k клеток: capture pause p95 ≤ 50 мс и save/restore ≤ 5 с
  на документированном железе. Цель аспирационная и пересматривается по замерам;
  **никаких жёстких обещаний производительности до бенчмарков.**
- Тестировать backpressure очереди и ограниченную память. XOR-дельты
  рассматривать только после профилирования.

## 14. Результаты и порядок работы агента

1. Изучить workspace и `AGENTS.md`; зафиксировать предположения и реальные
   границы модулей.
2. Спецификация лежит в `docs/persistence-spec.md`; ссылки из архитектурных
   документов добавлены (см. [02-architecture.md](02-architecture.md),
   [ADR-0005](adr/0005-persistence-cas-and-vgs.md)).
3. Реализовывать фазы инкрементально; сохранять работоспособным CPU reference
   path. Использовать Rust/shell/C#-инструменты по правилам проекта.
4. Добавлять протокольную документацию, golden-фикстуры, интеграционные тесты,
   отчёты бенчмарков и примеры CLI.
5. Запускать доступные проверки: `cargo fmt --all -- --check`,
   `cargo check --workspace`, `cargo test --workspace`,
   `cargo clippy --workspace --all-targets`. Сообщать о фактических результатах
   и блокерах; не заявлять о выполнении того, что не запускалось.
6. Явно документировать отклонения, решения по миграциям, неподдерживаемый
   детерминизм бэкендов и измеренное поведение хранилища.

**Definition of Done:** мир можно сохранить, завершить приложение, восстановить
из локального репозитория или standalone `.vgs` и продолжить с проверенной
детерминированной эквивалентностью на reference backend; исторические milestone-ы
можно просматривать и ветвить; повторные checkpoint-ы дедуплицируют неизменяемый
контент; нехватка места обрабатывается без повреждения сохранений и без тихого
удаления защищённой истории.

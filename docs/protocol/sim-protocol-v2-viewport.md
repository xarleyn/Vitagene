# Протокол кадров вьюпорта v2 (проект; 100k+ streaming)

- **Статус:** спецификация принята ADR-0020; wire-кодек и golden-фикстуры v2
  ещё не реализованы. Прототип VIT-101 реализует bounded capture и
  `FrameGap`-совместимость для v1 `SimFrameV1` Full.
- **Связанные документы:**
  [ADR-0020](../adr/0020-100k-viewport-capture-and-gpu-field-compute.md),
  [sim-protocol-v1.md](sim-protocol-v1.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md),
  [02-architecture.md](../02-architecture.md),
  [research/scalability-100k-1m-path.md](../research/scalability-100k-1m-path.md).

## 1. Область и границы

Спецификация описывает **аддитивный** версионированный поток производных
неавторитетных кадров вьюпорта для 100k+ клеток:

- v1 `SimFrameV1` (Full-only, лимиты 131 072 клеток / 262 144 связей / 256
  тайлов / 32 MiB) **не меняется**: ни байты, ни коды ошибок, ни
  `SimMessageV1`, ни `FrameKindV1`, ни `CapabilitiesV1`, ни
  `FrameGapEventV1`.
- v2 — отдельный конверт `ViewportFrameV2` с `schema_version = 2`, собственным
  пространством типов сообщений/событий и явным согласованием возможностей.
  v1-клиент никогда не получает v2-байты; v2-клиент может откатываться на v1
  Full (пересобранный/усечённый по v1-лимитам) или на страницы/чанки.
- Кадры не являются состоянием мира: не входят в `state_hash`, `WorldSnapshot`,
  `ManifestV1`, `ObjectKind`, replay-журнал, checkpoint и `.vgo`/`.vgs`.
- Камера, выделение, LOD-политика, picking и интерполяция остаются в
  `vitagene-render`/UI. Выборка/LOD-подсказка в v2 — только производная
  презентационная метадата.

## 2. Версионирование и согласование

### 2.1. Конверт

```text
magic: [u8; 4]                    // "VGVP" (Vitagene ViewPort)
envelope_version: u16             // 2
message_kind: u16                 // 1 CapabilitiesV2, 2 SubscribeViewportV2,
                                  // 3 UnsubscribeViewportV2,
                                  // 4 RequestKeyframeV2, 5 ViewportFrameV2,
                                  // 6 FrameGapV2, 7 ViewportAckV2
message_schema_version: u16       // 2
body...
```

Правила кодека — как в v1: little-endian целые, строгий позиционный разбор,
неизвестные `message_kind`/версии/лишние байты — типизированная ошибка
`ProtocolError`; нет «пропуска неизвестных полей». v2 не использует
v1-сообщения и не меняет `SimMessageKindV1` (1..=4).

### 2.2. Согласование возможностей

v1 `CapabilitiesV1::v1()` остаётся с `supports_delta_frames = false` и
`max_frame_cells = 131_072`. Сервер может дополнительно рекламировать
`ViewportCapabilitiesV2`:

```text
protocol_major: u16               // 2
protocol_minor: u16               // 1
supports_keyframes: bool
supports_delta: bool
supports_pages: bool
supports_chunks: bool
supports_deterministic_sampling: bool
max_cells_per_message: u32        // <= 131_072
max_bonds_per_message: u32        // <= 262_144
max_message_bytes: u32            // <= 32 MiB (см. §5)
max_chunks_per_frame: u16
max_queued_messages: u16
max_delta_chain_len: u16
max_retained_keyframes: u16
page_grid_size_world_q16: i32     // размер страницы в Q16.16 world units
```

Клиент включает v2 только явным `SubscribeViewportV2` с выбранным подмножеством
режимов; иначе поведение и поток остаются v1. Смена версии/режима — новая
подписка; live-переинтерпретации байт нет.

## 3. Режимы кадра

Один логический кадр идентифицируется `frame_id: u64 != 0` и может доставляться
как один ключевой кадр/дельта или как упорядоченный набор чанков. Все массивы
в теле строго отсортированы по стабильному ID (`cell_id`, затем `bond_id`);
дубли запрещены.

### 3.1. Keyframe

Полный срез выбранной области (мир целиком, страница или набор страниц):

- `frame_kind = 1 (Keyframe)`, `base_frame_id = None`;
- содержит `world_id`, `branch_id`, `world_epoch`, `revision`, `tick`;
- `cells: FrameCellV2[]` и `bonds: FrameBondV2[]` в каноническом порядке;
- `page: Option<PageCoordV2>` и `window: Option<WorldRectV2>` (если задано
  пространственное ограничение);
- `summary`: `total_cell_count` (в выбранной области до выборки),
  `included_cell_count`, `total_bond_count`, `included_bond_count`,
  `sampled: bool`, `sample_rule`, `state`, скорости, `sim_time_q32_32`,
  медиана/максимум глубины рождения в выбранной области.
- Keyframe может использовать тело, семантически совместимое с v1 `Full`,
  но кодируется в v2-конверте; байты v1 не переиспользуются и не меняются.

### 3.2. Delta

Изменения относительно ранее доставленного кадра:

- `frame_kind = 2 (Delta)`, `base_frame_id = Some(base)` обязателен;
- `upsert_cells` (отсортированы по `cell_id`), `remove_cell_ids`
  (отсортированы), `upsert_bonds`, `remove_bond_ids`;
- дельта применяется только к точной базе; если `base_frame_id` эвиктнут,
  устарел (`delta_chain_len > max_delta_chain_len`), не совпадает по
  `world_id/branch_id/world_epoch` или клиент не подтвердил базу — сервер
  обязан прислать новый Keyframe (новый `frame_id`) или `FrameGap` с
  `retry_with_keyframe = true`; частично применённая дельта запрещена;
- сервер может коалесцировать несколько дельт в одну относительно
  сохранённой базы; если коалесценция невозможна — Keyframe;
- удаления всегда явные: отсутствие `cell_id` в дельте не означает смерть.

### 3.3. Пространственные страницы (Page)

Фиксированная детерминированная сетка страниц мира: `page_grid_size_world_q16`
из возможностей сервера; страница `(px, py)` покрывает полуоткрытый
прямоугольник `[px*size, (px+1)*size) × [py*size, (py+1)*size)` в world
Q16.16 (с учётом boundary мира, как в ядре). `PageCoordV2 { px: u32, py: u32 }`.

- В выборку попадают клетки, чья позиция лежит в выбранных страницах или
  `window`; связи включаются, если хотя бы один их конец попал в выборку
  (второй конец может быть вне страницы; клиент рисует связь по известному
  ID либо отбрасывает до получения соседней страницы).
- `window: WorldRectV2 { min_x, min_y, max_x, max_y }` (Q16.16, полуоткрытый)
  — дополнительный фильтр для вьюпорта; результат камеро-независим лишь
  постольку, поскольку клиент сам прислал детерминированный `window`.
- Порядок страниц в ответе детерминирован: `(py, px)` возрастание;
  `frame_id` — один логический кадр, страницы — чанки (§3.4) или отдельные
  кадры с монотонными `frame_id`.
- Page-запрос не является состоянием мира и не влияет на `state_hash`.

### 3.4. Чанки

Для больших ключевых кадров/страниц/дельт тело разбивается детерминированно:

- `chunk_index: u16`, `chunk_count: u16`, `0 <= chunk_index < chunk_count`;
- `chunk_count <= max_chunks_per_frame`;
- один и тот же `frame_id` у всех чанков логического кадра; `chunk_count > 1`
  означает, что клиент применяет кадр только после получения всех чанков
  `0..chunk_count` (атомарная сборка); при пропуске/`FrameGap` неполный кадр
  отбрасывается;
- разбиение: сущности в каноническом порядке (`cell_id`/`bond_id`), затем
  жадное заполнение чанков до `max_cells_per_message`/`max_bonds_per_message`
  и `max_message_bytes`; границы не зависят от сети/времени и одинаковы для
  одного `frame_id` и лимитов; пустые хвостовые чанки запрещены;
- чанк содержит `chunk_payload_hash` (BLAKE3-32 канонического тела чанка) для
  проверки целостности; несовпадение — ошибка протокола, не тихое принятие.

### 3.5. Детерминированная выборка / LOD (`Sample`)

Для очень плотных страниц допускается детерминированная выборка:

- `sample_rule: Option<SampleRuleV2 { stride: u16, offset: u16 }>`, где
  `stride >= 1`, `0 <= offset < stride`;
- в выборку попадает `FrameCellV2`/`FrameBondV2` с `(id % stride) == offset`
  (стабильный ID, не позиция/время); выборка применяется после пространственной
  фильтрации и сортировки;
- `summary.sampled = true`, `total_cell_count` — точное число сущностей в
  области до выборки, `included_cell_count` — после; клиент не имеет права
  считать выборочный кадр полным;
- выборка никогда не используется для авторитетных запросов, симуляции,
  инспектора клетки (для деталей — обычные запросы v1/v2 queries) и не
  сохраняется; это только визуализация.

## 4. `FrameGap` и backpressure v2

Событие `FrameGapV2` (в v2-конверте; v1 `FrameGapEventV1` не меняется):

```text
stream_id: u64
last_frame_id: u64
next_available_frame_id: u64     // > last_frame_id
reason: u16                      // 1 Coalesced, 2 CellLimit, 3 BondLimit,
                                 // 4 ByteLimit, 5 WorkBudget, 6 StaleTick,
                                 // 7 PageLimit, 8 DeltaBaseEvicted,
                                 // 9 SamplingUnsupported
retry_with_keyframe: bool
```

Инварианты и backpressure:

- у подписки ограниченная очередь (`max_queued_messages`, в байтах/кадрах);
  отправка в заполненную очередь **не блокирует тик** и не может расти
  безгранично: сервер либо коалесцирует ожидающие кадры (последний
  Keyframe/Delta-chain побеждает), либо сбрасывает самые старые и шлёт
  `FrameGapV2` с `reason = Coalesced`;
- для v1-совместимого fallback сервер отправляет существующий
  `FrameGapEventV1 { subscription_id, last_frame_id, next_available_frame_id }`
  с `next > last`; причина тогда не передаётся (v1-клиент запрашивает
  Keyframe/ждёт следующий Full);
- при переполнении лимитов захвата (клетки/связи/байты/работа), устаревшем
  тике кооперативного capture или эвикции базы дельты кадр не отправляется
  частично: отправляется `FrameGapV2` (или `FrameGapEventV1` в v1), паники нет;
- `next_available_frame_id` — следующий ID, который сервер реально сможет
  выдать (не меньше `last_frame_id + 1` и `failed_frame_id + 1` для
  отклонённого кадра);
- клиент после `FrameGap`/`DeltaBaseEvicted` обязан отбросить незавершённые
  чанки и запросить Keyframe (`RequestKeyframeV2`); сервер может
  коалесцировать повторные запросы;
- `FrameGap` зависит от тайминга очереди/клиента и не является событием
  симуляционного состояния; он не входит в `state_hash` и не детерминируется
  seed-ом (в отличие от содержимого кадра при фиксированном тике).

## 5. Лимиты и детерминированно-неавторитетные ограничения

Лимиты — локальная политика хоста/подписки, не часть состояния мира,
снапшотов или wire-байт состояния:

| Лимит | Значение по умолчанию v2-проекта | Жёсткий предел |
| --- | --- | --- |
| клеток на сообщение/чанк | 16 384 | 131 072 |
| связей на сообщение/чанк | 32 768 | 262 144 |
| байт на сообщение/чанк | 1 MiB | 8 MiB |
| чанков на логический кадр | 64 | 1024 |
| сообщений/кадров в очереди подписки | 8 | 64 |
| длина delta-цепочки | 16 | 256 |
| удерживаемых Keyframe на подписку | 2 | 8 |

Конкретные значения объявляются в `ViewportCapabilitiesV2` и фиксируются в
подписке; они могут быть уменьшены, но не выше жёстких пределов и не выше
v1-совместимых `SIM_MAX_FRAME_*`/`SIM_MAX_FRAME_BYTES` для одного сообщения.
Любое превышение — детерминированная ошибка лимита → `FrameGapV2`/ошибка
протокола без паники и без частичной выдачи логического кадра.

Детерминизм capture: при фиксированном тике, заголовке и лимитах содержимое
кадра и разбиение на чанки/страницы/выборку детерминированы и не зависят от
wall-clock или от размера кооперативного слайса. Ограничение по времени кадра
на стороне хоста задаётся бюджетами работы/лимитами; измеренное время — предмет
бенчмарка, а не поле кадра.

## 6. Совместимость с v1

- v1-клиент: без изменений, только `SimFrameV1` Full в пределах v1-лимитов;
  при переполнении v1-путь хоста может прислать `FrameGapEventV1`/ошибку
  лимита (реализация прототипа VIT-101).
- Смешанный поток: v1 и v2-подписки независимы; v2-кадры не отправляются в
  v1-канал, v1 golden-байты не меняются.
- Проверка совместимости: при появлении v2-кодека обязательны golden-тесты
  v1 (без изменений) + новые golden v2 (Keyframe/Delta/Page/Chunk/Sample/
  FrameGap), round-trip, лимиты, сортировка/дубликаты, отсутствие влияния на
  `state_hash`/снапшоты/`ObjectKind`.

## 7. Реализовано в VIT-101 и отложено

**Реализовано (прототип, v1-совместимый):**

- `vitagene-scheduler::viewport_capture`: `ViewportCaptureLimits`,
  `CooperativeViewportCapture`, `capture_viewport_frame`,
  `capture_viewport_or_gap`, `ViewportFrameGap`/`FrameGapEventV1`,
  `BoundedFrameQueue`;
- тесты на 100k memory cap/budget (детерминированные unit-тесты + release
  benchmark `vitagene-bench --example viewport_capture_100k`), равенство v1
  `snapshot_frame`, детерминизм, `FrameGap`/typed error без паники;
- ADR-0020 и эта спецификация.

**Отложено (следующие карточки):**

- wire-кодек `ViewportFrameV2`, `ViewportCapabilitiesV2`, `FrameGapV2`,
  golden/fuzz-фикстуры;
- интеграция bounded capture/очереди в `SimHost` worker-loop и v2-подписки;
- страницы/дельты/выборка в `vitagene-render`/desktop;
- измеренный `P100K` benchmark v2 и любой вывод о 1M — только после
  отдельных замеров.

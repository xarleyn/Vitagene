# Масштабирование 100k → 1M: bounded capture, протокол кадров v2 и GPU-решение

- **Статус:** исследование и прототип VIT-101 (2026-12-19); ADR — [ADR-0020](../adr/0020-100k-viewport-capture-and-gpu-field-compute.md),
  спецификация — [sim-protocol-v2-viewport.md](../protocol/sim-protocol-v2-viewport.md).
- **Связанные документы:**
  [02-architecture.md](../02-architecture.md),
  [08-roadmap-and-quality.md](../08-roadmap-and-quality.md),
  [17-benchmark-harness.md](../17-benchmark-harness.md),
  [benchmark-plan-10k-100k-1m.md](benchmark-plan-10k-100k-1m.md),
  [state-root-hash-v2.md](state-root-hash-v2.md),
  [ADR-0004](../adr/0004-viewport-rendering-strategy.md),
  [ADR-0008](../adr/0008-simulation-gateway-v1.md).

## 1. Цели, база и честная граница измерений

Цели из [02-architecture.md](../02-architecture.md) и
[08-roadmap-and-quality.md](../08-roadmap-and-quality.md): оптимизированный CPU
— 100 000 клеток, гибридный CPU/GPU — 1 000 000 клеток. Это **целевые
ориентиры, проверяемые бенчмарками**, а не измеренный факт.

Что уже измерено (цитаты, не новые замеры):

- Baseline 2026-12-19 (до VIT-57, commit `7beb82b`): P1K 718.98 ticks/s,
  P10K 61.68 ticks/s, E10K 9.37 ticks/s, workers=1, sparse-поля
  ([17-benchmark-harness.md](../17-benchmark-harness.md));
- VIT-57 (10k evolving gate, `crates/vitagene-bench/README.md`): E10K 106.28
  ticks/s (медиана 5 прогонов, p50 6.16 мс / p95 30.95 мс; до — 8.61), P10K
  208.78 ticks/s, E10K workers 2/4/8 — 103.87 / 101.02 / 113.23 ticks/s,
  `state_hash` совпадает; параллельна только chunked VM-фаза, плотные
  SoA-арены не внедрялись; расширенное окно E10K 300 тиков — ~50 ticks/s из-за
  `NoSpace`-попыток деления. Это 10k, не 100k.

Что **не** измерено и не обещается:

- `P100K` passive/evolving, плотные поля на 100k, per-phase таймеры фаз;
- snapshot/checkpoint/CAS/verify/fork churn на 100k;
- GPU field compute (compute-шейдеров нет; `vitagene-gpu` — только offscreen
  gradient + CPU readback);
- 1 000 000 клеток — отдельных замеров нет; любые цифры 1M в этом документе
  отсутствуют.

## 2. Прототип bounded capture (VIT-101)

### 2.1. API и лимиты

Новый модуль [`crates/vitagene-scheduler/src/viewport_capture.rs`](../../crates/vitagene-scheduler/src/viewport_capture.rs)
(публичный `vitagene_scheduler::viewport_capture`):

- `ViewportCaptureLimits { max_cells, max_bonds, max_frame_bytes,
  max_work_units }`, `Default` совпадает с v1-лимитами
  (`131_072` / `262_144` / `32 MiB` / `2_000_000` единиц работы).
  `max_frame_bytes` ограничивает максимум из учитываемой кучи
  (`capacity * size_of` клеток + связей + scratch глубин) и консервативной
  canonical wire-оценки (`128 + 46*cells + 36*bonds`); валидация отклоняет
  выход за v1 `SIM_MAX_FRAME_*`.
- Детерминированный бюджет работы: 1 единица на просканированную клетку,
  1 на связь, 1 на финализацию. Wall-clock в содержимое кадра не входит.
- `CooperativeViewportCapture::new/advance(sim, slice_work_units)` — слайсы
  по детерминированному бюджету; кадр привязан к тику, при уходе тика
  возвращается `StaleTick` (→ `FrameGap`). Итоговый кадр одинаков при любом
  размере слайса (тест: 1/2/7/64/4096).
- `Simulation::capture_viewport_frame` — one-shot под лимитами;
  `capture_viewport_or_gap` — отображение лимитных/stale ошибок в
  `ViewportFrameGap` с `FrameGapEventV1` v1-семантики (`next > last`);
  ошибки конфигурации/заголовка остаются `InvalidLimits`/`InvalidHeader`.
- `BoundedFrameQueue` — неблокирующая очередь с ёмкостью > 0: при
  переполнении вытесняет самый старый кадр, возвращает его `frame_id` и
  счётчик коалесценций; тик не блокируется.
- Выход под лимитами валидируется `SimFrameV1::validate`, побайтово равен
  `snapshot_frame` для того же заголовка (тест) и не меняет `state_hash`.
  Wire v1, golden-фикстуры, `SimHost`/v1-поведение не изменены; интеграция
  bounded-пути в worker-loop — follow-up (см. §6).

### 2.2. Измерение на 100k (эта машина)

Сборка release, Rust 1.100.1. Расчёт на CPU.

Синтетическая конфигурация: 100 000 пассивных клеток (`Idle; HALT`, seed 42)
в мире 704×704 (авто-размер по правилу `--bench`), spacing 2.2 wu, начальная
энергия 4096u, поля свет/нутриенты/температура = 0, связей 0.
Лимиты бенчмарка: `max_cells = 131_072`, `max_bonds = 262_144`,
`max_frame_bytes = 8 388 608` (8 MiB), `max_work_units = 1 000 000`.
Обязательный учёт: 5 200 000 байт (100k × (48 + 4) heap), wire-оценка
4 600 128 байт ≤ 8 MiB cap.

Команда:

```sh
  cargo run --release -p vitagene-bench --example viewport_capture_100k -- --samples 30
```

Результаты двух прогонов по 30 измеренных захватов после прогрева
(2026-12-19; `simulation_build_us` 113–129 мс; один процесс на прогон):

| Метрика | Прогон A | Прогон B |
| --- | ---: | ---: |
| capture CPU p50 / p95 / max / mean | 5 233 / 6 151 / 6 193 / 5 183 мкс | 3 930 / 4 527 / 4 547 / 3 822 мкс |
| явный порог capture pause p95 | ≤ 8 333 мкс (половина 60 Hz тика) — выполнен | выполнен |
| учитываемая память кадра | 5 200 000 байт ≤ 8 388 608 байт cap | то же |
| wire-оценка кадра | 4 600 128 байт | то же |
| RSS процесса steady / peak | 182.2 МиБ / 186.8 МиБ | 182.8 МиБ / 187.3 МиБ |
| cooperative capture (слайс 8 192) | 13 слайсов, 7 660 мкс, кадр = one-shot | 13 слайсов, 5 836 мкс, кадр = one-shot |
| очередь cap 2 (3 кадра 100k) | 1 коалесценция (`dropped_frame_id=200`), peak 10 400 000 байт | то же |
| переполнения 100k | `cell_limit` (99 999), `byte_limit` (4 MiB), `work_budget` (50 000) → typed error / валидный `FrameGap`, без паники | то же |

Ранний прогон `--samples 15` дал p50 3 933 мкс / p95 5 431 мкс; разброс
между прогонами — обычная вариативность планировщика/прогрева; порог
≤ 8 333 мкс выполнен во всех трёх. Это замер **только 100k synthetic passive**;
он не является замером 1M, evolving-мира или GPU.

Детерминированные unit-тесты в debug (`cargo test -p vitagene-scheduler
viewport_capture`): равенство v1 `snapshot_frame`, неизменность `state_hash`,
одинаковый кадр при разных слайсах, `StaleTick`, переполнения клеток/байт/
работы → typed error + `FrameGapEventV1`, invalid limits/header/queue → typed
errors, коалесценция очереди. 100k memory cap проверяется в release-бенчмарке
(включая ассерты `accounted_bytes <= cap`).

## 3. Протокол кадров v2 (сводка)

Полная спецификация — [sim-protocol-v2-viewport.md](../protocol/sim-protocol-v2-viewport.md);
решение — [ADR-0020](../adr/0020-100k-viewport-capture-and-gpu-field-compute.md).
Ключевое:

- v1 `SimFrameV1` Full/лимиты/golden **не меняются**; v2 — отдельный конверт
  `ViewportFrameV2` (`schema_version=2`) с явным согласованием возможностей.
- Режимы: Keyframe, Delta (с `base_frame_id`, upsert/removals, пределом
  delta-цепочки), пространственные Page (фиксированная сетка страниц в
  Q16.16), Chunk (детерминированное разбиение по байтам/клеткам с хешем
  чанка), детерминированная Sample/LOD (по стабильному ID, только
  презентация, `sampled=true` + точные total/included).
- `FrameGapV2` с причиной (`Coalesced`, `CellLimit`, `BondLimit`, `ByteLimit`,
  `WorkBudget`, `StaleTick`, `PageLimit`, `DeltaBaseEvicted`,
  `SamplingUnsupported`) и `retry_with_keyframe`; очередь подписки ограничена,
  тик не блокируется; v1-fallback использует неизменный `FrameGapEventV1`.
- Лимиты — локальная политика хоста, не входят в `state_hash`/снапшоты/replay;
  превышение даёт типизированную ошибку/`FrameGap`, не частичный кадр и не
  панику; содержимое при фиксированном тике/лимитах детерминировано
  (тайминг `FrameGap` — нет).

## 4. GPU field compute: запись решения (No-Go)

**No-Go (отложено)** до выполнения условий допуска из ADR-0020 §3. Никаких
compute-шейдеров полей не добавляется; авторитетное состояние — CPU
(`CPU_FIXED_REFERENCE_V1`); `vitagene-gpu` остаётся offscreen-рендером с CPU
readback (ADR-0004 этап B), GPU не является источником истины.

Причины сейчас:

- VIT-57 показывает 106 ticks/s на E10K без GPU; per-phase тайминги и P100K
  dense-поля не измерены, доказанной доли времени полей нет;
- нет parity-профиля/золотой батареи `GPU_FIXED_VALIDATED_V1` против
  `CPU_FIXED_REFERENCE_V1`; фиксированная целочисленная семантика (Q16.16,
  округление/насыщение/порядок) на GPU не валидирована;
- нет отдельного ADR/замера выигрыша end-to-end с учётом transfer/readback и
  рисков device-loss/GPUI-интеграции.

Условия допуска (все обязательны, фиксируются в ADR-0020): CPU-профиль P100K
dense с долей фазы полей ≥ 20% wall-time или недостижением CPU-цели без GPU;
целочисленный fixed-point GPU-путь с побитовым parity к
`CPU_FIXED_REFERENCE_V1` по `state_hash`/replay/checkpoint на нескольких
сценариях, граничных случаях и ≥ 2 backend/адаптерах (DX12/Vulkan) → статус
`GPU_FIXED_VALIDATED_V1`; измеренное ускорение фазы ≥ 1.5× и end-to-end тика
≥ 1.2×; ограниченная GPU-память, CPU-fallback, без общего device с GPUI. До
этого возможна только явно неавторитетная визуализация, никогда не
сохраняемая.

## 5. Пробелы 100k snapshot/persistence churn для бенчмарк-плана

Дополнение к [benchmark-plan-10k-100k-1m.md](benchmark-plan-10k-100k-1m.md)
(§3.4–3.5, §5–7), без дублирования VIT-57 gate (10k) и уже описанной схемы
отчёта `vitagene.bench-report` v1:

1. **P100K profiles:** добавить passive (`P100K`) и evolving (`E100K` или
   аналог) прогоны 100k (sparse и dense поля, workers 1/2/4/8), замерить
   ticks/s, p50/p95/p99, RSS/peak, bytes/cell, `state_hash`; сейчас
   `BenchmarkKind` содержит только P1K/P10K/E10K.
2. **Snapshot/capture 100k:** сравнить `snapshot_frame` и bounded capture на
   100k (CPU-время, учитываемая память, wire-size, медиана глубин, phenotype
   cache), измерить `snapshot_churn_frames` при 30 Гц, долю `FrameGap`/
   коалесценций и паузу тика на кадр; зафиксировать порог capture pause
   (прототип: p95 ≤ 8 333 мкс при 100k synthetic passive, 8 MiB cap).
3. **Persistence churn 100k:** checkpoint save/load/verify/fork, DTO
   encode/decode, размер `.vgo`/`.vgs`, CAS put/get/commit, autosave/триггеры
   при низком и высоком churn (рождения/смерти/мутации), capture pause на
   checkpoint, RSS; сейчас harness для симуляционных прогонов отдаёт
   `metrics.persistence = null` и `metrics.state = null`.
4. **`state_hash` 100k:** время одного `state_hash()` и размер состояния на
   100k (включая dense-поля), синхронность с `state-root-hash-v2.md`.
5. **Phase timers / GPU admission:** feature-gated per-phase таймеры (не
   влияющие на `state_hash`/RNG) на P100K dense, чтобы измерить долю полей
   для GPU go/no-go.
6. **1M:** не добавлять в заявления до отдельного прогона и отчёта; любые
   оценки 1M строить только после P100K и плотных полей.

Рекомендуемые первые артефакты: `P100K` JSON по схеме v1 (без изменения
schema), отдельный отчёт `docs/research`/`benchmarks/` с железом и командами;
новые поля отчёта вводить только через `schema_version`.

## 6. Ограничения и follow-up

- Прототип capture не подключён к `SimHost` worker-loop: `publish_frame`
  по-прежнему синхронный v1 Full; API/тесты/бенчмарк готовы для замены на
  bounded pipeline в следующей задаче (вместе с v2-кодеком/подписками).
- 100k benchmark — synthetic passive, без связей/полей/эволюции; он не
  заменяет P100K из §5 и не обещает 1M.
- `size_of::<FrameCellV1>()`/`FrameBondV1` — платформенно-зависимая оценка
  heap-памяти; wire-оценка (46/36 байт) соответствует v1 каноническому коду.
- v2 — пока спецификация; реализация wire-кодека, golden/fuzz и UI-интеграции
  — отдельные карточки.
- GPU-решение пересматривается только после выполнения условий ADR-0020 §3 и
  нового ADR/замера.

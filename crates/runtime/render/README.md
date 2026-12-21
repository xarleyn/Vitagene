# vitagene-render

**Слой:** L5 · **Статус:** реализовано ядро подготовки кадра (этап 3, вьюпорт этапа A по ADR-0004)

Подготовка данных для отрисовки мира без привязки к UI. Зависимостей нет
(даже `vitagene-core` не требуется): вход — собственные Q16.16-снимки
(`WorldSnapshot`/`WorldSnapshotLike`), выход — `ViewFrame`.

## Публичный API

- `Camera` — мир ↔ экран (мир: y вверх, экран: y вниз), `pan_by_screen_delta`,
  `zoom_at_screen`/`zoom_by_steps` (якорь под курсором неподвижен),
  `fit_bounds`, `visible_world_rect`.
- `WorldSnapshot` / `WorldSnapshotLike` — `RenderCell` (Q16.16 мире/радиус/энергия),
  `RenderBond` (Q16.16 сила), `RenderFieldLayer` (значения поля и метаданные слоя).
- `build_view_frame(snapshot, camera, viewport, config)` и
  `build_view_frame_interpolated(prev, current, alpha, camera, viewport, config)` —
  culling по AABB, LOD `Near`/`Mid`/`Far`, детерминированный порядок по id,
  экранные инстансы клеток/связей, `LodCounts`, `ViewFrame::pick`.
- `build_view_frame_with_lod_state(..., &mut LodState)` и
  `build_view_frame_interpolated_with_lod_state(..., &mut LodState)` — те же
  кадры с целевой 5-уровневой классификацией LOD (`CellInstance::lod_level`) и
  per-cell состоянием гистерезиса между кадрами.
- `TargetLodConfig` — целевые пороги `1.5 / 4 / 12 / 32 px` и гистерезис ±10%
  (`TARGET_LOD_THRESHOLDS_PX`, `LOD_HYSTERESIS_RATIO`), вложен в
  `LodConfig::target_lod`.
- `LodLevel` (`Lod0`…`Lod4`) и `LodState` — уровень и память состояния по
  стабильному id клетки; переход между уровнями только при выходе за
  гистерезисную границу (`boundary * (1 ± hysteresis_ratio)`).
- `LodConfig`, `LodTier`, `LodCounts`, `CellInstance`, `BondInstance`,
  `FieldLayerView`, `PickHit`, `PickingIndex` (CPU-сетка на CSR).
- Метаданные слоя поля: `field_id`, `layer`, `channel`, `units`, `range`
  (`FieldRange` в Q16.16), `scale` (`FieldScale`, по умолчанию `Absolute`),
  `derived`, `tick` — переносятся из `RenderFieldLayer` в `FieldLayerView`;
  поиск видимого слоя — `ViewFrame::field_layer(field_id, layer)`.
- `GlowAtlasSpec`, `Rgb8`, `GLOW_PALETTE`, `glow_atlas_rgba`, `glow_atlas_png`,
  `encode_png_rgba` — атлас мягкого свечения (8 тайлов) и минимальный
  PNG-энкодер без зависимостей.
- `PreviewKey`, `PreviewRaster`, `PreviewDescription`, `PreviewTheme`,
  `PreviewLod`, `PreviewPigmentCast`, `PreviewPattern`, `render_preview`,
  `render_preview_optional`, `describe_preview`, `sanitize_preview_visual`,
  `sanitize_preview_size` — детерминированные портреты фенотипа (VIT-141):
  пигментный RGB, толщина/волнистость стенки, формы
  `Round/Wavy/Lobed/Rod/Polygon`, LOD по размеру (`16/24/40/64+ px`), тёмная и
  светлая темы, нейтральный default для отсутствующей/битой/усечённой `PHN1`.
  Растеризация только целочисленная Q16.16 (без `f32`/RNG); для CVD есть
  не-цветовые паттерны пигментов, контраст мембраны и `aria_label`/`alt_text`.
  `PreviewRaster::to_png`/`to_ppm` не требуют внешних крейтов.
- `PreviewCache`, `PreviewAtlas`, `PreviewCacheStats`, `PreviewBatchStats` —
  LRU-кэш/атлас миниатюр по ключу
  `(phenotype_digest, palette_version, shape, size, theme)`;
  `get`/`get_arc`/`resolve_arc`/`get_or_render`/`render_batch`. Попадания
  возвращают borrow/`Arc` без рендера и аллокации пикселей, батч переиспользует
  `Vec<Arc<PreviewRaster>>`; `PreviewAtlas` не обращается к симуляции/хосту.
- `PreviewLayout`, `PreviewRect` — headless-дескриптор раскладки превью для
  Inspector/Genome Lab и будущего Leaderboard UI (VIT-142):
  `leaderboard_row` (24 px), `inspector` (64 px), сетка
  `cell_rect`/`sheet_size_px`, hit-target не меньше 24 px.

## Cell VFX FX model (`vitagene_render::fx`, VIT-163)

Headless, deterministic presentation model for ADR-0025 / `docs/18` §3–6.
`fx` is dependency-free like the rest of the crate: no `gpui`, no
`vitagene-protocol`, no OS timers, no simulation RNG or persistence.

- **Events:** `FxEvent` carries `FxEventId { world_id, world_epoch, branch_id,
  tick, sequence }` plus `FxEventKind`:
  `Attack(FxAttackEvent)` (`Puncture`/`Digest`, applied/mitigated raw,
  `energy_received_raw`/`biomass_raw`/`membrane_raw`, `ruptured`),
  `Damage(FxDamageEvent)` (`Contact`/`Toxin`/`Photo`/`Thermal`/`Other`,
  requested + envelope/pigment/reinforcement mitigated + applied),
  `Death(FxDeathEvent)` (7 `FxDeathCause` values + `Unknown(u16)`, optional
  ghost pose/genome/colour), `Transfer(FxTransferEvent)` (`bond_id:
  Option<u64>`, `substance: u8` `N/F/B/M/D/X`, `amount_raw`),
  `TransmissionImpulse`/`TransmissionFire`/`TransmissionPlasticity`, and
  `SignalEmit`. Each payload implements `Default`, constructors,
  `FxEvent::validate` and `FxEvent::sanitize` (negative/unknown/huge values
  never panic; structural rejects become `Unavailable` records).
- **Config/palette:** `FxConfig { palette, style, reduced_motion,
  max_active_effects, coalesce_window_ms, max_flashes_per_cell_per_second,
  keep_selected_death_marker }`, `FxStyle` (timing defaults from docs/18 §4.6),
  `FxPalette::v1` with `palette_version = FX_PALETTE_VERSION (1)`,
  `FxLodTier::{Near, Mid, Far}`. Default active budget is
  `FX_DEFAULT_ACTIVE_BUDGET = 384` (recommended range 256–512; sanitization
  allows `1..=4096` for constrained hosts/tests). The per-cell flash limiter
  defaults to `FX_MAX_FLASHES_PER_CELL_PER_SECOND = 3` in a sliding
  `FX_FLASH_WINDOW_MS = 1000` ms window (same effective UI ms counts as one
  burst; `0` disables it for diagnostics); excess flash events stay in the log
  and dedup memory, return `FxIngestStatus::SuppressedFlash` and increment
  `FxFrameStats::flashes_suppressed` / `FxTimelineCounters::flashes_suppressed`.
- **Timeline:** `FxTimeline::ingest`/`ingest_batch` deduplicates identical
  event ids and coalesces transfers by `(bond_id, substance, source, target)`
  in `~100 ms`, damage by `(target, kind)`, and impulses by
  `(bond_id, source, target, due_tick)`. `update(FxClock { now_ms, tick,
  paused }, scene, FxUpdateOptions)` accepts a `ViewFrame` or the lightweight
  `FxSceneMap`; it returns sorted `FxInstance` descriptors, explicit
  `FxUnavailableEffect` entries, and `FxFrameStats` (expired/evicted/
  coalesced/culled offscreen/suppressed LOD/unavailable).
  `set_clock`, `clear_active` (gap/reset without forgetting dedup ids) and
  `reset` (full reset) cover pause/`FrameGap`/restore/fork handling. Pausing
  freezes both UI afterglow time and tick-based `due_tick` progress.
- **Descriptors:** every `FxInstance` has event id, rich `FxEffectKind`,
  linear `progress` + `eased_progress` + `easing`, `alpha`, `severity`
  (`FxSeverityBucket`), `lod`, `reduced_motion`, `frozen`, `glyph`, `label`,
  `short_description`, `aria_text`, colour and `palette_version`, plus a typed
  `FxDescriptor::{Attack, Damage, Death, Transfer, TransmissionImpulse,
  TransmissionFire, TransmissionPlasticity, SignalEmit}` with screen/world
  anchors, radii, wedge/ring/arc/segment/cross/packet/shard geometry, glyphs
  and directions ready for desktop painting.
- **Two-layer damage:** `mitigated_arc` exists only when summed mitigation
  `> 0`; `applied_arc` exists only when `applied_raw > 0`; severity buckets
  use raw thresholds `16_384`/`49_152` (`0.25`/`0.75` Q16.16) and never invent
  a zero layer.
- **Transfers/attacks/death:** `TRANSFER` uses one deterministic shape+glyph
  per `N/F/B/M/D/X` (`F` is a fuel substance labelled `F (fuel)`, not
  `energy_raw`), 1–3 intensity steps/packets from `amount_raw`, and a fixed
  baseline + arrival ring. `short_description`/`aria_text` include the exact
  substance label and `amount_raw` in raw units; a `Some(bond_id)` transfer
  rejects missing or non-matching bond pairs as `MissingBond` instead of
  drawing an unrelated line, while `bond_id=None` uses only the visible
  cell-pair fallback from docs/18 §3.1. `PUNCTURE`/`DIGEST` render a wedge, impact ring,
  Near-only notches and `DIGEST` reverse `B/M/F` packets only for nonzero
  resources; toroidal contact vectors use `toroidal_wrap_delta`/
  `toroidal_contact_vector` with `FxWorldSize`. Death supports the four
  animation groups (rupture, damage/toxin, starvation/biomass,
  environmental/user command), ghost pose, 4–6 hash-derived rupture shards
  (deterministic from `fx_visual_hash`, no simulation RNG), and a persistent
  static dashed ring + `×` with `DEAD / NOT IN CURRENT FRAME` for selected
  ghosts. Signals cover tick-bound impulses with `due_tick` freeze/late
  arrival marker, fire threshold rings, plasticity `↑`/`↓`, and broadcast
  `SignalEmit` rings.
- **LOD/culling/budget:** viewport early cull skips geometry for offscreen
  effects; `ViewFrame` uses the five-level target LOD (`FxLodTier::from_lod_level`):
  `Lod3/Lod4` (cell screen radius >= 12 px) -> `Near`, `Lod1/Lod2`
  (1.5-12 px) -> `Mid`, `Lod0` (< 1.5 px) -> `Far`. `Near` is full geometry,
  `Mid` drops small notches/rays/droplets and caps packets/shards (one packet,
  up to 3 shards), and `Far` suppresses flows and particles completely while
  keeping a short death/selected ring/point. Deterministic recency eviction
  keeps the active set within the budget. Desktop additionally gates all VFX
  text labels/glyphs on `FX_LABEL_MIN_SCREEN_RADIUS_PX = 12 px`, so arrows and
  rings stay clean at normal/zoomed-out view and captions appear only when
  zoomed close.
- **Reduced motion / pause:** `FxConfig::reduced_motion = true` returns
  static descriptors with fixed progress/alpha (no movement or fade) for all
  effects; `clock.paused` freezes transient afterglows and tick-bound
  impulses.

## LOD и совместимость

- Текущие 3 уровня (`LodTier::Far`/`Mid`/`Near`) и пороги `LodConfig`
  (`mid_radius_px`, `near_radius_px`) сохранены без изменений и продолжают
  управлять отрисовкой этапа A.
- Целевая шкала `LodLevel` аддитивна: без `LodState` уровни вычисляются по
  номинальным порогам детерминированно; с `LodState` переходы применяют
  гистерезис ±10% и сохраняют состояние по `cell_id` между кадрами (повторный
  рендер того же входа и перестановка входных клеток дают одинаковые уровни).
- Новые поля `LodConfig`, `RenderFieldLayer`, `CellInstance` и `FieldLayerView`
  имеют значения по умолчанию (`Default`); при создании `RenderFieldLayer`
  без метаданных используйте `..RenderFieldLayer::default()`.

## Ответственность
- Headless VFX-модель `vitagene_render::fx`: нормализация событий, тайминги,
  коалесценция, LOD/reduced motion, детерминированные дескрипторы
  (`tests/fx_descriptors.rs`), лимит вспышек 3/с на клетку, без влияния на
  `state_hash`, RNG и мир.
- Golden-манифест дескрипторов `tests/goldens/fx/manifest.txt` (VIT-166):
  PUNCTURE/DIGEST, двухслойный урон contact/toxin/photo/thermal, 4 группы
  смерти + toxin, TRANSFER всех 6 веществ × направление/интенсивность,
  импульсы excite/inhibit/late/paused, fire, plasticity, signal, Mid/Far LOD и
  reduced motion; ключевые поля/геометрия/глифы/тайминги + FNV-1a digest на
  кейс (`tests/fx_goldens.rs`, перегенерация через `UPDATE_VITAGENE_GOLDENS=1`).
- QA-тесты VFX: `tests/fx_accessibility.rs` (reduced motion статичен для всех
  видов, не-цветовые глифы/подписи/aria для всех видов, WCAG AA ≥ 4.5:1
  палитры на тёмном фоне `#0B0F14`, лимит 3 вспышки/с), `tests/fx_performance.rs`
  (10k сцена, пиковый поток 10k событий, budget 384, early cull, Far LOD,
  steady-state без роста, замер без хрупкого CI-порога) и
  `tests/fx_phenotype_smoke.rs` (default + PHN1 `PhenotypeVisual` через
  `ViewFrame`/`build_view_frame` и ghost-цвет/геном). Rendered release-замер
  10k: ingest 10k событий 22.8 мс, update 384 дескрипторов
  0.29 мс, early cull 384 0.04 мс; см. docs/18 §6/§10; Criterion-бенч
  `cargo bench -p vitagene-bench --bench vfx_fx`.

- Камера и преобразование мир → экран; pan/zoom (включая zoom-to-cursor).
- LOD, culling, упаковка видимых клеток, связей и полей в `ViewFrame`.
- Целевые 5 уровней LOD с гистерезисом ±10% и per-cell состоянием в рендере.
- Метаданные слоёв полей для легенд и диагностики.
- Индекс для picking (стабильные ID → экранные bounds); интерполяция между
  двумя последними `SimFrame`.
- Генерация атласа мягкого свечения для этапа A вьюпорта.
- Детерминированные портреты/превью фенотипа и LRU-кэш/атлас миниатюр
  (VIT-141); `state_hash`, RNG и авторитетное состояние мира не затрагиваются.
- Golden-артефакты превью в `tests/goldens/preview/`: PNG для 5 форм/размеров/
  тем и `manifest.txt` с CRC32/Adler-32/FNV-1a и digest-ключами для матрицы
  5 форм × 4 размера, 5 цветов, 4 толщин стенки и 2 тем.

## Границы

- **Не импортирует `gpui`/`gpui_platform`.** `ViewFrame` не содержит UI-типов.
- Не мутирует мир и не владеет состоянием симуляции.
- Offscreen `wgpu`-рендер — в `vitagene-gpu`/`apps/desktop` (этап B, ADR-0004).
- GPUI-виджет превью живёт в отдельном `vitagene-ui-phenotype` (зависит от
  `gpui` + `vitagene-render`), `apps/desktop` и `vitagene-ui-editor` не
  затронуты; интеграция в Inspector/Leaderboard — VIT-142.

## Проверки

```sh
cargo test -p vitagene-render
cargo test -p vitagene-render --test fx_goldens
cargo test -p vitagene-render --test fx_accessibility
cargo test -p vitagene-render --test fx_performance -- --nocapture
cargo test -p vitagene-render --test fx_phenotype_smoke
cargo clippy -p vitagene-render --all-targets -- -D warnings
cargo fmt -p vitagene-render -- --check
cargo bench -p vitagene-bench --bench vfx_fx
# Перегенерация golden-файлов после намеренного изменения рендера:
UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test preview_goldens
UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens
```

Спецификация: [docs/06-interface-gpui.md](../../../docs/06-interface-gpui.md),
[ADR-0004](../../../docs/adr/0004-viewport-rendering-strategy.md),
[ADR-0021](../../../docs/adr/0021-cell-careers-and-leaderboards.md).

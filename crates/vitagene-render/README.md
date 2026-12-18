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

- Камера и преобразование мир → экран; pan/zoom (включая zoom-to-cursor).
- LOD, culling, упаковка видимых клеток, связей и полей в `ViewFrame`.
- Целевые 5 уровней LOD с гистерезисом ±10% и per-cell состоянием в рендере.
- Метаданные слоёв полей для легенд и диагностики.
- Индекс для picking (стабильные ID → экранные bounds); интерполяция между
  двумя последними `SimFrame`.
- Генерация атласа мягкого свечения для этапа A вьюпорта.

## Границы

- **Не импортирует `gpui`/`gpui_platform`.** `ViewFrame` не содержит UI-типов.
- Не мутирует мир и не владеет состоянием симуляции.
- Offscreen `wgpu`-рендер — в `vitagene-gpu`/`apps/desktop` (этап B, ADR-0004).

## Проверки

```sh
cargo test -p vitagene-render
cargo clippy -p vitagene-render --all-targets -- -D warnings
cargo fmt -p vitagene-render -- --check
```

Спецификация: [docs/06-interface-gpui.md](../../docs/06-interface-gpui.md),
[ADR-0004](../../docs/adr/0004-viewport-rendering-strategy.md).

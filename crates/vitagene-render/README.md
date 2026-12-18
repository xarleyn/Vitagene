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
  `RenderBond` (Q16.16 сила), `RenderFieldLayer` (заготовка полей).
- `build_view_frame(snapshot, camera, viewport, config)` и
  `build_view_frame_interpolated(prev, current, alpha, camera, viewport, config)` —
  culling по AABB, LOD `Near`/`Mid`/`Far`, детерминированный порядок по id,
  экранные инстансы клеток/связей, `LodCounts`, `ViewFrame::pick`.
- `LodConfig`, `LodTier`, `LodCounts`, `CellInstance`, `BondInstance`,
  `FieldLayerView`, `PickHit`, `PickingIndex` (CPU-сетка на CSR).
- `GlowAtlasSpec`, `Rgb8`, `GLOW_PALETTE`, `glow_atlas_rgba`, `glow_atlas_png`,
  `encode_png_rgba` — атлас мягкого свечения (8 тайлов) и минимальный
  PNG-энкодер без зависимостей.

## Ответственность

- Камера и преобразование мир → экран; pan/zoom (включая zoom-to-cursor).
- LOD, culling, упаковка видимых клеток, связей и полей в `ViewFrame`.
- Индекс для picking (стабильные ID → экранные bounds); интерполяция между
  двумя последними `SimFrame`.
- Генерация атласа мягкого свечения для этапа A вьюпорта.

## Границы

- **Не импортирует `gpui`/`gpui_platform`.** `ViewFrame` не содержит UI-типов.
- Не мутирует мир и не владеет состоянием симуляции.
- Offscreen `wgpu`-рендер — в `vitagene-gpu`/`apps/desktop` (этап B, ADR-0004).

Спецификация: [docs/06-interface-gpui.md](../../docs/06-interface-gpui.md),
[ADR-0004](../../docs/adr/0004-viewport-rendering-strategy.md).

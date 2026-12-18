# vitagene-render

**Слой:** L5 · **Статус:** заглушка (этап 0)

Подготовка данных для отрисовки мира без привязки к UI.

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

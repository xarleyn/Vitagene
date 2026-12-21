# vitagene-gpu

**Слой:** L5 (опционально) · **Статус:** спайк этапа B (offline/offscreen wgpu + readback)

Опциональный GPU-бэкенд на `wgpu`/WGSL. Крейт остаётся headless: не зависит от
`gpui`/`gpui_platform` и не трогает окна.

## Ответственность

- На этапе B `OffscreenRenderer` рисует в отдельную текстуру и возвращает
  упакованные пиксели BGRA8. Примеры измеряют градиент и сцены с 10 000
  и 100 000 видимых клеток.
- Вычисления полей остаются на CPU согласно
  [ADR-0020](../../../docs/adr/0020-100k-viewport-capture-and-gpu-field-compute.md).

## Измерение отрисовки клеток

```powershell
cargo run --release -p vitagene-gpu --example viewport_cells_readback -- --frames 300
```

Пример проверяет пиксели на двух разрешениях, учитывает память буферов
и показывает время до получения кадра на CPU. Показ в GPUI в замер
не входит. [Методика и границы замера](../../../docs/research/viewport-cells-readback.md).

## API спайка

- `offscreen::OffscreenRenderer::new(width, height)` — создаёт собственный
  `wgpu::Device`/`Queue` и рендер-таргет; `render_frame()` возвращает
  `RenderedFrame { width, height, pixels_bgra, pixel_format }`.
- `pixels_bgra` — плотно упакованные BGRA8-байты (сверху вниз), готовые для
  `gpui::RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_raw(...))])`
  в UI-слое. Порядок каналов BGRA подтверждён по исходникам GPUI 0.3.0
  (`RenderImage` → D3D11-атлас `DXGI_FORMAT_B8G8R8A8_UNORM`).
- Замер: `cargo run --release -p vitagene-gpu --example offscreen_readback`
  (опционально `--frames N`, `WGPU_BACKEND=vulkan|dx12`).

Подробности проверки GPUI 0.3, реальные цифры и ограничения:
[docs/research/gpui-wgpu-viewport-spike.md](../../../docs/research/gpui-wgpu-viewport-spike.md).

## Границы

- **Не авторитетное состояние:** истина живёт в CPU-ядре (до отдельного ADR).
- GPU/float-режимы явно маркируются по детерминизму (snapshot-only / verified replay).
- Не подключается к `vitagene-core`/`vitagene-scheduler` неявно; только явной фичей/адаптером.
- На Windows/macOS не предполагается общий GPU-девайс с GPUI: на Windows GPUI
  использует D3D11, а `wgpu` 31 — DX12/Vulkan/GL, отдельный offscreen-девайс.

Спецификация: [docs/02-architecture.md](../../../docs/02-architecture.md),
[ADR-0004](../../../docs/adr/0004-viewport-rendering-strategy.md).

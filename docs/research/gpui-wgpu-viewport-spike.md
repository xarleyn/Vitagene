# Спайк GPUI 0.3 + wgpu: offscreen-рендер и readback в `RenderImage`

- **Карточка:** VIT-52 (GPUI Stage B viewport spike)
- **Дата:** 2026-12-19
- **Статус:** выполнен на Windows; GPUI-сторона (загрузка в атлас и отрисовка)
  не измерялась end-to-end
- **Связанные документы:** [ADR-0004](../adr/0004-viewport-rendering-strategy.md),
  [ADR-0001](../adr/0001-gpui-as-visual-shell.md),
  [docs/06](../06-interface-gpui.md),
  [crates/runtime/gpu/README.md](../../crates/runtime/gpu/README.md)

## 1. Краткий вывод

1. В GPUI 0.3.0 **нет публичного API внешней GPU-текстуры** на Windows. Единственный
   «surface»-элемент (`gpui::elements::Surface`) собран только под
   `cfg(any(target_os = "macos", target_os = "ios"))` и принимает `CVPixelBuffer`.
   Единственный документированный путь показать произвольный рендер — CPU-изображение
   `RenderImage` (или `Image::from_bytes` с закодированным PNG/другим форматом).
2. `RenderImage` хранит **готовые BGRA8-байты** (`image::Frame`/`RgbaImage` — только
   контейнер формы; порядок каналов GPU-атлас не меняет, см. раздел 2).
3. GPUI на Windows рисует через **D3D11** (`gpui_renderer_d3d11`, приватный
   `ID3D11Device`), а `wgpu` 31.0.1 (используется `gpui_renderer_wgpu` и нашим
   спайком) **не имеет DX11-бэкенда**: есть `dx12`, `vulkan`, `gles`, `metal`,
   `wgpu`/`webgpu`, `wgsl`. Общего `wgpu::Device` с GPUI на Windows нет; отдельный
   offscreen-девайс — реальность, а не предположение.
4. Минимальный прототип `crates/runtime/gpu` **собран, покрыт тестами и запущен** на
   этой машине: offscreen-градиент → copy в staging-буфер → readback → упаковка в
   BGRA8 → байты, пригодные для `gpui::RenderImage::new(...)`.
   Замеры round-trip на дискретном адаптере (300 кадров, 30 прогрева, серийно по кадру):
   - 1920×1080: медиана **1.25–1.55 мс** (avg 1.27–2.52 мс), ~1.3–2.0 мс типично;
   - 2560×1440: медиана **2.03–2.38 мс** (avg 2.05–2.91 мс).
   Подробности, разброс и оговорки — в разделе 4.
5. Для VIT-28 / этапа B readback в `RenderImage` — **рабочий временный путь**, но
   перед выбором против форка/upstream нужно измерить GPUI-сторону (создание
   `RenderImage` каждый кадр, загрузка в атлас, отдельная dedicated-текстура >512 px)
   и проверить семантику альфы/цвета. Для интерактивных 100k–1M клеток устойчивый
   путь — расширение GPUI внешней текстурой (upstream или минимальный форк), см.
   раздел 5.

## 2. Что реально есть в GPUI 0.3.0 (по исходникам из cargo registry)

Проверены исходники `gpui-0.3.0`, `gpui_platform-0.3.0`,
`gpui_platform_windows-0.3.0`, `gpui_renderer_d3d11-0.3.0`,
`gpui_renderer_wgpu-0.3.0` (версии из `Cargo.lock`).

### 2.1. Типы изображений

| Тип / API | Где | Что делает |
| --- | --- | --- |
| `RenderImage` | `gpui-0.3.0/src/assets.rs` | `id: ImageId`, `data: SmallVec<[image::Frame; 1]>`; `RenderImage::new(impl Into<SmallVec<[image::Frame; 1]>>)`, `as_bytes(frame_index)`, `size(frame_index)`, `frame_count()`, `delay()`. Doc-комментарий: *"A cached and processed image, in BGRA format"*. |
| `RenderImageParams` | `assets.rs` | `{ image_id: ImageId, frame_index: usize }` — ключ в атласе (`AtlasKey::Image`). |
| `Image` | `platform.rs` | «сырые» закодированные байты: `{ format: ImageFormat, bytes: Vec<u8>, id: u64 }`, `Image::from_bytes(format, bytes)`. Декодируется через `image` crate в `RenderImage` асинхронно. |
| `ImageFormat` | `platform.rs` | `Png/Jpeg/Webp/Gif/Svg/Bmp/Tiff/Ico/Pnm` + mime/extension. |
| `ImageSource` | `elements/img.rs` | `Resource(Resource)`, `Render(Arc<RenderImage>)`, `Image(Arc<Image>)`, `Custom(...)`. `img(source)` создаёт элемент. |
| `Window::paint_image` | `window.rs` | Публичный низкоуровневый путь отрисовки `Arc<RenderImage>` с `frame_index`; кладёт байты в sprite atlas через `AtlasKey::Image`. |

Важно: `gpui` **не реэкспортирует** `image` crate. Чтобы собрать `RenderImage` из
readback-байтов, потребителю (например, `apps/desktop`) понадобится прямая
зависимость `image = "0.25"` (в `Cargo.lock` уже 0.25.9 как транзитивная у `gpui`,
но это не делает её доступной из кода без записи в `Cargo.toml`).

### 2.2. Формат пикселей и преобразования

- `platform.rs::decode_static_image_from_decoder` декодирует статические PNG и т.п.
  в `RgbaImage`, затем **меняет местами R и B** (`pixel.swap(0, 2)`) перед
  `Frame::new`. `decode_animated_frames` делает то же для анимаций.
- D3D11-атлас (`gpui_renderer_d3d11/src/directx_atlas.rs`): `AtlasKey::Image`
  относится к `AtlasTextureKind::Polychrome`; текстура создаётся с
  `DXGI_FORMAT_B8G8R8A8_UNORM`, а `DirectXAtlasTexture::upload` вызывает
  `UpdateSubresource` с исходными байтами без своппинга каналов.
- `wgpu`-атлас (`gpui_renderer_wgpu/src/wgpu_atlas.rs`): формат `Bgra8Unorm`
  принимает байты как есть; `swizzle_upload_data` своппит RGBA→BGRA только если
  целевой формат `Rgba8Unorm`.
- Следствие: **в `RenderImage` надо класть BGRA8** (байты `B, G, R, A`). Обёртка
  `image::RgbaImage::from_raw(width, height, bgra_vec)` — лишь способ отдать
  владеемый `Vec<u8>` в `image::Frame`; семантически каналы остаются BGRA.
  Наш спайк рендерит сразу в `Bgra8Unorm` и отдаёт байты без своппинга (fallback
  `Rgba8Unorm` + CPU-своппинг тоже реализован и покрыт unit-тестом).
- Премультиплицированная альфа: в шейдерах/рендерерах есть флаг
  `premultiplied_alpha`, но отдельно семантика альфы для `RenderImage` в спайке не
  проверялась (тестовый кадр непрозрачный, `A = 255`). Открытый вопрос для
  полупрозрачного вьюпорта.

### 2.3. Жизненный цикл и цена обновления `RenderImage`

- `RenderImage::new` выдаёт новый `ImageId` из глобального `AtomicUsize`. Поля
  приватные, данные за `Arc<RenderImage>` неизменяемы (`as_bytes` — только чтение).
  Значит, для потокового обновления кадров UI вынужден каждый кадр создавать новый
  `RenderImage` с новым `ImageId` (либо использовать многокадровую анимацию, но
  менять её кадры на лету тоже нельзя).
- Ключ атласа — `(image_id, frame_index)`. Изображения, у которых ширина **или**
  высота `> 512` px, получают **отдельную (dedicated) текстуру** (порог
  `DEDICATED_TEXTURE_THRESHOLD = 512` в обоих атласах; максимум — 16384 px).
  То есть кадр вьюпорта 1920×1080 или 2560×1440 на каждый новый `RenderImage`
  приводит к созданию/освобождению отдельной текстуры соответствующего размера
  (в D3D11-атласе — `CreateTexture2D` + `UpdateSubresource`, ~8.3 МБ и ~14.7 МБ
  данных на кадр соответственно).
- GPUI отслеживает живые `Arc<RenderImage>` через `live_images: FxHashMap<ImageId,
  Weak<RenderImage>>` и удаляет записи атласа, когда `Arc` отпущен
  (`Window::reap_dropped_images`, `Window::drop_image`, тест
  `test_dropping_last_render_image_arc_reaps_atlas_entry` в `window.rs`). Это
  защищает от утечки, но не от per-frame churn'а выделения текстур и upload'а.

### 2.4. Свойства рендерера и платформы

- `gpui_platform_windows` тянет `gpui_renderer_d3d11`; `gpui_renderer_d3d11::
  DirectXDevices` создаёт `IDXGIAdapter1` и `ID3D11Device`/`ID3D11DeviceContext`
  через `D3D11CreateDevice` внутри приватного модуля. Публичного API для
  получения `ID3D11Device` у GPUI нет. `gpui_renderer_d3d11` в зависимостях только у
  `gpui_platform_windows`, не у приложения.
- `gpui_renderer_wgpu` (Linux/Web) использует `wgpu = "31.0.1"`; на Windows этот
  рендерер не подключается.
- `wgpu` 31.0.1: дефолтные фичи — `std, dx12, metal, gles, vulkan, wgsl, webgpu`;
  DX11-бэкенда в списке нет. На этой машине `InstanceDescriptor` без явного
  `WGPU_BACKEND` выбрал **Vulkan**; с `WGPU_BACKEND=dx12` —
  **Dx12**.
- Headless/тестовый контекст GPUI: `gpui_platform::current_headless_renderer()`
  реализован только для macOS (`MetalHeadlessRenderer`) и Linux
  (`WgpuHeadlessRenderer`); для Windows возвращает `Ok(None)`. `HeadlessAppContext`
  умеет принимать фабрику `PlatformHeadlessRenderer`, но на Windows готового
  рендерера нет; `TestApp`/`TestAppContext` работают на `TestPlatform` без
  реального GPU-рендера. Отдельного публичного «offscreen GPU context» в GPUI 0.3.0
  на Windows нет — наш спайк создаёт собственный `wgpu::Device`/`Queue`.

## 3. Прототип в `crates/runtime/gpu`

Файлы:

- `crates/runtime/gpu/src/lib.rs` — экспорт API;
- `crates/runtime/gpu/src/offscreen.rs` — `OffscreenRenderer`, `RenderedFrame`,
  `FramePixelFormat`, `OffscreenError`, упаковка строк и тесты;
- `crates/runtime/gpu/examples/offscreen_readback.rs` — замер round-trip.

Зависимости: `wgpu = "31.0.1"` (та же версия уже в `Cargo.lock` как зависимость
`gpui_renderer_wgpu`) и `pollster = "0.4.0"` (уже в `Cargo.lock`). `gpui` и `image`
в `crates/runtime/gpu` **не добавлялись** — соблюдается ADR-0001 (ни один
`crates/*` не зависит от `gpui`). `Cargo.lock` изменён только записью зависимостей
пакета `vitagene-gpu` (+4 строки).

Что делает `OffscreenRenderer`:

1. `wgpu::Instance::new(InstanceDescriptor::new_without_display_handle_from_env())`
   — переменные окружения `WGPU_BACKEND` и т.п. работают; адаптер выбирается с
   `PowerPreference::HighPerformance`, `compatible_surface: None`,
   `force_fallback_adapter: false`.
2. `adapter.request_device(&DeviceDescriptor::default())` — собственный
   `Device`/`Queue`.
3. Выбор формата: если `Bgra8Unorm` поддерживает `RENDER_ATTACHMENT` — рендер в
   него (`FramePixelFormat::Bgra8Unorm`); иначе `Rgba8Unorm` + CPU-своппинг
   RGBA→BGRA (`Rgba8UnormSwizzledToBgra8`).
4. WGSL-шейдер на fullscreen-треугольнике пишет градиент:
   `R = u`, `G = v`, `B = 0.25`, `A = 1`, где `u/v` — от верхнего левого угла.
5. Render pass (`Clear` + `draw(0..3)`), `copy_texture_to_buffer` в staging-буфер
   с `bytes_per_row`, выровненным до 256 байт
   (`COPY_BYTES_PER_ROW_ALIGNMENT`), `map_async`, `device.poll(PollType::Wait {
   submission_index: <Option<SubmissionIndex>>, timeout: None })`.
6. `get_mapped_range()` → упаковка строк без padding'а в `Vec<u8>` BGRA8 →
   `RenderedFrame { width, height, pixels_bgra, pixel_format }`.

Адаптер к GPUI (в потребителе, например `apps/desktop`; требует `image = "0.25"`):

```rust
let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels_bgra)
    .expect("frame buffer size matches dimensions");
let render_image = gpui::RenderImage::new(vec![image::Frame::new(buffer)]);
let image = std::sync::Arc::new(render_image);
// Далее: img(ImageSource::Render(image.clone())) или window.paint_image(...).
```

`vec![Frame]` конвертируется в `SmallVec<[Frame; 1]>` через
`impl From<Vec<A::Item>> for SmallVec<A>`. ВАЖНО: `pixels_bgra` уже в порядке
BGRA, `RgbaImage` здесь — только контейнер для владения `Vec<u8>`.

## 4. Замеры

### 4.1. Окружение и методика

- **Платформа** · Windows, дискретный адаптер.
- **Софт:** `rustc`/toolchain 1.100.1 (из `rust-toolchain.toml`), `wgpu` 31.0.1,
  release-профиль.
- **Бэкенды:** по умолчанию выбран `Vulkan`; принудительно
  `WGPU_BACKEND=dx12` — `Dx12`. Оба используют отдельный
  `wgpu::Device`, не связанный с D3D11-девайсом GPUI.
- **Команды:**

  ```sh
  cargo run --release -p vitagene-gpu --example offscreen_readback -- --frames 300
  WGPU_BACKEND=dx12 cargo run --release -p vitagene-gpu --example offscreen_readback -- --frames 300
  ```

  Также выполнялись 3 прогона на каждый бэкенд (`WGPU_BACKEND=vulkan` и
  `WGPU_BACKEND=dx12`).
- **Что измеряется:** один кадр — серийный (без пайплайнинга) round-trip:
  `Instant::now()` вокруг `OffscreenRenderer::render_frame()`, внутри которого:
  кодирование command encoder, render pass (clear + fullscreen triangle), копирование
  текстуры в staging-буфер, `queue.submit`, `map_async` + блокирующий
  `device.poll(Wait)`, `get_mapped_range`, упаковка строк в новый `Vec<u8>`.
  На кадр создаётся новый `Vec` (как понадобится новому `RenderImage`).
- **Кадры:** 30 прогревочных (не учитываются), затем 300 измеренных на каждое
  разрешение; считаются `avg`, медиана (`p50`), `p95`, `max` по индивидуальным
  замерам кадра, `fps = frames / суммарное_время_цикла`, `readback_payload =
  width * height * 4 * frames / время` (для 1920×1080 и 2560×1440 ширина × 4 уже
  кратна 256, так что padding'а в payload нет).
- **Что НЕ входит в замер:** GPUI `RenderImage::new`, декодирование/загрузка в
  атлас D3D11, `UpdateSubresource`, отрисовка спрайта в сцене GPUI, VSync/композитор
  ОС, сборка `ViewFrame` и работа симуляции. Это чистое время «wgpu offscreen →
  CPU-буфер». GPU timestamp-запросы не использовались; цифры — wall-clock.
- Один полный прогон (3-й из трёх) для наглядности:

| Бэкенд | Разрешение | Формат | avg | median | p95 | max | fps | readback payload |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Vulkan | 1920×1080 | `Bgra8Unorm` | 1.630 мс | 1.485 мс | 2.299 мс | 9.521 мс | 540.5 | 4483 МБ/с |
| Vulkan | 2560×1440 | `Bgra8Unorm` | 2.378 мс | 2.286 мс | 3.020 мс | 4.402 мс | 367.2 | 5414 МБ/с |
| Dx12 | 1920×1080 | `Bgra8Unorm` | 1.270 мс | 1.247 мс | 1.466 мс | 1.855 мс | 690.9 | 5731 МБ/с |
| Dx12 | 2560×1440 | `Bgra8Unorm` | 2.050 мс | 2.026 мс | 2.241 мс | 2.348 мс | 427.4 | 6302 МБ/с |

- **Разброс между тремя прогонами** (важно для честности):
  - Vulkan, 1920×1080: медианы 1.422 / 1.548 / 1.485 мс; avg 1.508 / 2.517 /
    1.630 мс; в одном прогоне был выброс `max = 18.568 мс` и `p95 = 7.807 мс`
    (похоже на шедулинг ОС/фоновую нагрузку на машине).
  - Vulkan, 2560×1440: медианы 2.379 / 2.255 / 2.286 мс; avg 2.490 / 2.322 /
    2.378 мс.
  - Dx12, 1920×1080: медианы 1.441 / 1.261 / 1.247 мс; avg 1.478 / 1.283 /
    1.270 мс.
  - Dx12, 2560×1440: медианы 2.583 / 2.133 / 2.026 мс; avg 2.907 / 2.183 /
    2.050 мс; `max` до 8.135 мс в первом прогоне.
  - `WGPU_BACKEND` не задан: выбран Vulkan (как и ожидалось по умолчанию wgpu на
    этой машине); на результат влияет порядок перечисления бэкендов/драйверов,
    для воспроизводимости важно явное значение `WGPU_BACKEND`.
- **Интерпретация:** readback-путь на этой машине укладывается в ~1.3–2.4 мс
  round-trip на кадр (без GPUI), т.е. по грубой оценке позволяет держать
  ≥60 FPS по этой части с большим запасом, **но** это не измерение FPS вьюпорта:
  не учтена GPUI-сторона (создание dedicated-текстуры >512 px на каждый новый
  `ImageId`, upload ~8–15 МБ на кадр, отрисовка) и не учтена возможная блокировка
  UI-потока на `map_async`/`poll`. Для честного решения нужен end-to-end замер в
  `apps/desktop` с реальным `RenderImage` и `img(...)`/`paint_image`.

## 5. Варианты external texture / zero-copy: upstream vs форк

Состояние 0.3.0 (проверено по исходникам):

- Публичной сцены для внешней GPU-текстуры нет; `Surface` — только Apple
  (`CVPixelBuffer`), на Windows его конструктора нет.
- Рендерер D3D11 и wgpu-рендерер имеют собственные атласы и приватные GPU-ресурсы;
  `Scene` оперирует фиксированными примитивами. Кастомный `Element` может рисовать
  только через `Window`/сцену (квады, пути, спрайты, `RenderImage`), но не может
  привязать произвольную `ID3D11ShaderResourceView`/`wgpu::TextureView`.

Варианты:

1. **Readback в `RenderImage` (текущий спайк).**
   Плюсы: не требует изменений GPUI, работает на всех бэкендах, ядро остаётся
   headless, интеграция в `apps/desktop` минимальна, уже проверено на железе.
   Минусы: копия GPU→CPU→GPU каждый кадр, новая `RenderImage`/`ImageId` и
   dedicated-текстура >512 px на каждый кадр, синхронное ожидание readback,
   риск churn'а памяти/драйвера; для пониженного разрешения/полей/снимков/экспорта
   приемлемо.
2. **Upstream-вклад в GPUI: примитив внешней GPU-текстуры.**
   Добавить в `Scene` примитив вида `ExternalTexture`/`GpuImage` с платформенными
   дескрипторами (D3D11 SRV / Metal MTLTexture / wgpu TextureView) и публичный
   `Element`/API, который принимает владельца текстуры и синхронизирует её
   жизненный цикл. Плюсы: архитектурно чистый zero-copy путь для всех платформ.
   Минусы: нужен дизайн и ревью upstream (вероятность и сроки принятия не
   проверялись — гипотеза), изменения в 3+ рендерерах, версионирование API 0.x;
   на Windows всё равно нужно решить, как отдавать текстуру из отдельного
   `wgpu` DX12/Vulkan девайса в D3D11-рендерер GPUI (DXGI shared handle/keyed
   mutex, D3D11On12 и т.п. — отдельная сложная работа, в спайке не проверялась).
3. **Минимальный форк GPUI.**
   Плюсы: можно быстро добавить узкий примитив под Windows D3D11 или перевести
   Windows-рендерер на общий wgpu-путь. Минусы: поддержка форка при обновлениях
   0.3.x, дублирование/расхождение с upstream, риск для ADR-0001 («GPUI пинован,
   обновления через ADR»); форк должен быть минимальным и документированным
   (отдельный ADR по требованию ADR-0004). Затраты и совместимость с текущим
   `gpui_renderer_d3d11` не оценивались в коде — только качественная оценка.
4. **Гибрид (рекомендуется как fallback).**
   Интерактивный вьюпорт — этап A (GPUI-native примитивы/атлас), тяжёлые кадры
   (экспорт, скриншоты высокого качества, оффлайн-рендер) — offscreen `wgpu` +
   readback. Сохраняет этап A как рабочий путь и не блокирует MVP форком.

Предварительная рекомендация для VIT-28 / этапа B:

- Не форкать GPUI до end-to-end замера readback-пути в `apps/desktop` (включая
  загрузку в атлас/отрисовку и поведение с альфой). На текущем этапе readback
  достаточно для проверки сценария «offscreen `wgpu` → `RenderImage`» и для
  пониженного разрешения/экспорта.
- Если замер покажет, что readback+upload не укладывается в бюджет 100k–1M клеток
  или создаёт неприемлемый per-frame churn, заводить отдельный ADR и делать
  минимальный форк/upstream-вклад внешней текстуры (сначала для Windows D3D11 +
  Linux wgpu; macOS Metal — по мере необходимости).
- До решения по форку держать `vitagene-gpu` без зависимости от `gpui`:
  `OffscreenRenderer` отдаёт BGRA8-байты, а адаптер к `RenderImage` живёт в
  `apps/desktop` (или отдельном UI-крейте с префиксом `vitagene-ui-*`).

## 6. Риски и открытые вопросы

1. **GPUI-сторона не измерена.** Создание `RenderImage` на каждый кадр →
   новый `ImageId` → dedicated-текстура >512 px (`CreateTexture2D`/
   `UpdateSubresource` ~8–15 МБ на кадр в D3D11). Нужен бенчмарк в `apps/desktop`
   с реальным `img`/`paint_image` и профилированием.
2. **Синхронность readback.** В спайке `device.poll(Wait)` блокирует поток; в UI
   это нельзя делать на каждый кадр в главном потоке — нужен фоновый поток,
   double/triple buffering и коалесценция последнего кадра; иначе UI-поток
   встанет на время readback.
3. **Цвет и альфа.** `RenderImage` загружается в `DXGI_FORMAT_B8G8R8A8_UNORM`
   (не sRGB), порядок BGRA подтверждён; семантика premultiplied alpha и гаммы для
   полупрозрачных клеток/свечения не проверялась. Нужен тест с эталонным PNG/цветом
   и прозрачностью в GPUI.
4. **Два GPU-девайса.** Отдельный `wgpu` DX12/Vulkan девайс + D3D11-девайс GPUI:
   дублирование драйверных ресурсов/VRAM, отдельная обработка device lost,
   возможные конфликты при переключении GPU в ноутбуках/нескольких мониторах.
   На этой машине оба бэкенда работали; других конфигураций не проверяли.
5. **Выбор бэкенда/адаптера.** На этой машине по умолчанию выбран Vulkan; на
   другой машине может быть DX12/софтверный адаптер. Для воспроизводимости
   замеров и стабильности стоит явно задавать `WGPU_BACKEND`/адаптер и покрыть
   fallback (нет `Bgra8Unorm` renderable → `Rgba8Unorm` + CPU-своппинг, тест
   покрывает только логику упаковки, не реальный fallback-рендер).
6. **Кроссплатформенность.** Проверено только на Windows. Linux
   (`gpui_renderer_wgpu` + wgpu 31.0.1) и macOS (Metal/D3D11-путь отсутствует)
   не запускались; формат/бэкенд и наличие external texture на них другие.
7. **Вес зависимости.** `wgpu` 31.0.1 с дефолтными фичами (`dx12, metal, gles,
   vulkan, wgsl, webgpu`) тянет `naga`, `wgpu-core`, `wgpu-hal` и др. в сборку
   workspace; на Windows для этапа B, возможно, стоит ограничить фичи (например,
   `dx12` + `vulkan` + `wgsl`), но это решение для следующего шага и требует
   кросс-платформенной проверки.
8. **Текущие границы зоны.** `docs/README.md`, `docs/06-interface-gpui.md`,
   `docs/adr/*` и `apps/desktop` в этом спайке не менялись (вне зоны VIT-52);
   индекс `docs/README.md` и возможный ADR по форку/upstream — задача оркестратора
   или следующей карточки.

## 7. Проверки

Выполнены только целевые проверки `vitagene-gpu` (полный workspace-gate — за
оркестратором; паралелльные изменения других агентов не трогались):

```sh
cargo fmt -p vitagene-gpu -- --check
cargo check -p vitagene-gpu
cargo clippy -p vitagene-gpu --all-targets -- -D warnings
cargo test -p vitagene-gpu
cargo run --release -p vitagene-gpu --example offscreen_readback -- --frames 300
WGPU_BACKEND=dx12 cargo run --release -p vitagene-gpu --example offscreen_readback -- --frames 300
```

Результаты:

- `cargo fmt -p vitagene-gpu -- --check` — чисто.
- `cargo check -p vitagene-gpu` — успешно (есть только предупреждения workspace
  `cargo::unused_workspace_dependencies` для `vitagene-gpu`/`persistence`/
  `signaling`, не относятся к коду спайка).
- `cargo clippy -p vitagene-gpu --all-targets -- -D warnings` — чисто.
- `cargo test -p vitagene-gpu` — 3 unit-теста прошли: `padded_row_stride_aligns_to_256_bytes`,
  `pack_rows_strips_padding_and_swizzles`, `gpu_gradient_readback_matches_shader`
  (последний реально создал `wgpu`-девайс и проверил цвета BGRA-градиента на
  дискретном адаптере; при отсутствии адаптера/девайса тест печатает skip и возвращается, но
  на этой машине он выполнен полностью).
- `cargo run --release ...` — см. раздел 4; оба бэкенда (Vulkan и Dx12)
  отработали, формат `Bgra8Unorm`.

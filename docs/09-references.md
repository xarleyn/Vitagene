# 09. Источники и ориентиры

Внешние ссылки и технические факты, на которые опирается документация. Даты среза
указаны там, где информация может устареть.

## 9.1. Проекты-вдохновители

| Проект | Чем полезен | Ссылка |
| --- | --- | --- |
| **Avida** | Эволюция цифровых организмов, исполняющих программы; проектирование GeneVM и мутаций | <https://github.com/devosoft/avida> |
| **ALIEn** | GPU-ориентированная искусственная жизнь, клеточные структуры, самоорганизация; один из самых близких по идее проектов | <https://github.com/chrxh/alien> |
| **The Bibites** | Эволюция виртуальных существ с генетикой и нейронными сетями; игровые механики и инструменты наблюдения | <https://www.thebibites.com/> |
| **Lenia** | Непрерывные клеточные автоматы со сложными движущимися структурами | <https://github.com/Chakazul/Lenia> |
| **Cell Lab: Evolution Sandbox** | Клеточная специализация, проектирование многоклеточных организмов, эксперименты со средой | — (мобильная игра; канонический сайт не фиксируется) |
| **Gene Pool** | Эволюция формы тела, движения и репродуктивного поведения | — |
| **Tierra** | Пионерская система эволюции самореплицирующихся программ | — |
| **Polyworld** | Эволюция нейронных сетей и поведения цифровых организмов | — |
| **OpenWorm** | Биологически детализированное моделирование организма (C. elegans) | <https://github.com/openworm/OpenWorm> |
| **Neural Cellular Automata** (Growing NCA) | Рост и морфогенез из локальных правил | <https://distill.pub/2020/growing-ca/> |
| **NEAT / HyperNEAT / CPPN** | Нейроэволюция и косвенное кодирование структуры сети | — (Stanley & Miikkulainen, 2002; Stanley et al., 2009) |

## 9.2. Визуальные и атмосферные референсы

- **Volvox** — колонии зелёных водорослей, ARTIS-Micropia (Амстердам):
  <https://www.artis.nl/en/micropia/>.
- **Биолюминесцентные динофлагелляты** — материалы Mediamatic.
- **Robert Steven Connett** — биоморфная живопись:
  <https://www.meer.com/en/58137-robert-steven-connett>.
- Исходные изображения-настроения из первого черновика были ссылками на
  OpenAI-статику и для документации не используются; важнее описанные в
  [01-vision.md](01-vision.md) принципы: тёмный фон, биолюминесценция,
  полупрозрачные мембраны, видимые связи, глубина масштабирования.

## 9.3. Технологии

| Технология | Роль в проекте | Ссылка |
| --- | --- | --- |
| **GPUI 0.3.0** | Визуальная оболочка (`gpui`, `gpui_platform`) | <https://github.com/zed-industries/gpui>, <https://crates.io/crates/gpui/0.3.0>, <https://gpui.rs/docs/> |
| **wgpu / WGSL** | GPU-вычисления и offscreen-рендер вьюпорта | <https://wgpu.rs/> |
| **Bevy ECS** (`bevy_ecs`) | Библиотека ECS без Bevy Engine (опционально, за фасадом ядра) | <https://docs.rs/bevy_ecs/> |
| **Rayon** | Параллельные вычисления с детерминированным слиянием | <https://github.com/rayon-rs/rayon> |
| **Zstandard** | Сжатие объектов `.vgo` (не контейнер) | <https://github.com/facebook/zstd> |
| **SQLite** | Транзакционный каталог checkpoint-ов (WAL) | <https://www.sqlite.org/> |
| **BLAKE3** | Content-addressed хеши геномов и объектов | <https://github.com/BLAKE3-team/BLAKE3> |
| **Apache Arrow / Parquet** | Аналитические выгрузки и агрегаты | <https://arrow.apache.org/>, <https://parquet.apache.org/> |
| **Criterion** | Бенчмарки | <https://github.com/bheisler/criterion.rs> |
| **Tracy** | Профилирование | <https://github.com/wolfpld/tracy> |
| **ASP.NET Core** | Опциональный сервер (вне MVP) | <https://learn.microsoft.com/aspnet/core/> |

## 9.4. Проверенные факты о GPUI 0.3.0 (срез 2026-12-18)

Проверено по исходникам `gpui-0.3.0`, `gpui_platform-0.3.0`,
`gpui_platform_windows-0.3.0`, `gpui_renderer_d3d11-0.3.0`, а также по
документации репозитория GPUI:

- `gpui = "0.3.0"` и `gpui_platform = "0.3.0"` опубликованы на crates.io;
  лицензия Apache-2.0.
- Рендерер зависит от платформы: Windows — Direct3D 11 (`gpui_renderer_d3d11`),
  macOS — Metal, Linux и Web — `wgpu`.
- Для release-сборки на Windows нужен `fxc.exe` из Windows SDK (debug-сборка
  обходится без него); требуются MSVC Build Tools и Windows SDK.
- GPUI 0.3.0 требует Rust 1.100+ (в репозитории используется 1.100.1;
  `trim_prefix_suffix` в `gpui-macros` не собирается на 1.99.1).
- Публичная сцена 0.3.0 состоит из фиксированных примитивов (`Shadow`, `Quad`,
  `Path`, `Underline`, `MonochromeSprite`, `SubpixelSprite`, `PolychromeSprite`,
  `Surface` только на Apple-платформах, `NativeView`); API для пользовательского
  шейдера, инстансного примитива или внешней GPU-текстуры в сцене нет.
  Отсюда поэтапная стратегия вьюпорта в
  [ADR-0004](adr/0004-viewport-rendering-strategy.md).
- Есть `canvas` и трейт `Element` (`request_layout`/`prepaint`/`paint`) для
  кастомной отрисовки, `window.on_next_frame`/`request_animation_frame`,
  `cx.notify()`, `test-support` для тестов.

Эти факты привязаны к версии 0.3.0; при обновлении GPUI их нужно перепроверить и
обновить ADR/документацию.

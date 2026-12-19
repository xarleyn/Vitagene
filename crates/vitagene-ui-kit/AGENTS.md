# Правила разработки UI в `vitagene-ui-kit` (GPUI 0.3)

Этот файл — краткая инструкция для AI-агентов и разработчиков, работающих с
общим UI-крейтом Vitagene (`crates/vitagene-ui-kit`, package
`vitagene-ui-kit`, lib `vitagene_ui_kit`). Общие правила репозитория —
в корневом [`AGENTS.md`](../../AGENTS.md); архитектурное решение —
в [ADR-0027](../../docs/adr/0027-shared-gpui-ui-kit.md), дизайн-токены —
в [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md) §6.6.

## 1. Границы и зависимости

- `vitagene-ui-kit` — презентационный leaf-крейт. Единственная внешняя
  зависимость — `gpui` (workspace, `0.3.0`); `gpui_platform` подключается
  только при реальной необходимости (обычно тестам/харнессу).
- Крейт **не зависит** от ядра симуляции, `vitagene-protocol`,
  `vitagene-render`, `vitagene-scheduler`, мира, `SimBridge`, i18n
  `apps/desktop`, `a11y_ui`/AccessKit-FSM desktop и других `vitagene-ui-*`.
- Направление зависимостей: `apps/desktop` и `vitagene-ui-*` → `vitagene-ui-kit`
  → `gpui`. Обратные зависимости запрещены.
- `#![forbid(unsafe_code)]`. Никаких `unsafe`, сетевых/ФС-действий, глобального
  изменяемого состояния и обращения к симуляции из компонентов.
- Доменные экраны (`LeaderboardPanel`, `EditorViewport`, ...) и доменные модели
  остаются в `vitagene-ui-leaderboard`, `vitagene-ui-editor`,
  `vitagene-ui-phenotype` и `apps/desktop`. В kit — только общие токены,
  метрики, примитивы и виджеты без знания о `Cell`/`Genome`/`Lineage`/protocol.
- `PreviewTheme` и растры фенотипа остаются в `vitagene-render` и
  `vitagene-ui-phenotype`; синтаксическая палитра редактора — в
  `vitagene-ui-editor` (производная от базовых токенов). В kit их не переносить.

## 2. Терминология и сигнатуры GPUI 0.3

Старые `Model<T>`, `View<T>`, `ViewContext<T>` и `WindowContext` не
используются. Актуальные типы:

- **`Entity<T>`** — дескриптор состояния/вьюхи.
- **`Context<T>`** — контекст конкретной сущности (`Render::render`,
  `cx.new(|cx| ...)`, `cx.listener(...)`). `Context` дереференсится до `App`.
- **`App`** — контекст приложения (глобальные состояния, `RenderOnce`).
- **`Window`** — контекст окна (фокус, рендер, ввод, события).

```rust
// Stateful-вьюха:
impl Render for MyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ...
    }
}

// Stateless-компонент (предпочтительно для примитивов):
#[derive(IntoElement)]
pub struct MyButton { /* ... */ }

impl RenderOnce for MyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // ...
    }
}
```

## 3. `RenderOnce` или `Entity<T> + Render`

1. **`#[derive(IntoElement)]` + `RenderOnce`** — для stateless-компонентов:
   кнопки, бейджи, статусы, заголовки, строки таблиц, разделители, слоты.
   Данные и коллбэки приходят через Builder-методы на каждом рендере; не
   создавай `Entity` на каждую кнопку/ячейку.
2. **`Entity<T>` + `Render`** — только если компоненту действительно нужно:
   - внутреннее состояние между кадрами (`TextInput`, открытый `Dropdown`/
     `Popover`, `UniformListScrollHandle`, скролл/focus state);
   - подписка на другие сущности (`cx.subscribe(...)`) или фоновые задачи
     (`cx.spawn(...)`).

## 4. Замыкания, события и лайфтаймы

### 4.1. `cx.listener` внутри `Render`

Не заимствуй `&mut self` напрямую в `.on_click(...)` — лайфтайм `'static` не
даст это скомпилировать.

```rust
div()
    .id("refresh-btn")
    .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
        this.refresh_data();
        cx.notify(); // обязательное уведомление для перерисовки Entity
    }))
```

В `RenderOnce` компонент принимает внешний коллбэк и хранит его как
`Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>` (или
`Box<dyn Fn(...)>`), вызывая внутри `.on_click(...)`.

### 4.2. Без двойного заимствования `cx`

В GPUI одновременное чтение и мутация одной и той же `Entity<T>` вызывают
панику (`cannot borrow entity mutably while already borrowed`).

- Не вызывай `entity.update(cx, ...)` внутри `entity.read(cx)`.
- Если нужно прочитать данные из `other_entity` и обновить `self`, сначала
  скопируй/клонируй нужные значения (`SharedString`, `bool`, маленькие DTO),
  заверши заимствование и только потом изменяй `self`.

### 4.3. `cx.spawn` и `WeakEntity`

В фоновых задачах не захватывай сильную `Entity<T>`, иначе сущность не
освободится после закрытия окна. Используй `WeakEntity<T>`:

```rust
cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
    let data = fetch_async().await;
    this.update(cx, |this, cx| {
        this.data = data;
        cx.notify();
    })?;
    anyhow::Ok(())
})
.detach();
```

## 5. Тема и стилизация

- Все цвета, радиусы, отступы, размеры шрифтов, focus-ring и минимальная
  hit-area берутся из `Theme` (`src/theme.rs`), а не из литералов `rgb(...)`.
  `Theme` хранится в `gpui::Global` и инициализируется один раз через
  `vitagene_ui_kit::init(cx)`.
- Доступ к теме: `cx.theme()` (трейт `vitagene_ui_kit::ActiveTheme` для
  `gpui::App`; в `Context<Self>` работает через `Deref<Target = App>`).
  `Theme::dark()` содержит точные design tokens v0 из `docs/06` §6.6.
- Вторая палитра/light theme/новые цвета не вводятся. Семантическую
  поверхность можно добавить только после её описания в `docs/06` и проверки
  контраста; сейчас доступные поля: `theme.colors.{bg, panel, panel_alt,
  viewport_bg, line, selection, cyan, teal, amber, magenta, text, muted}`,
  `theme.radii.{sm, md}`, `theme.spacing.{grid, xs, sm, md, lg}`,
  `theme.typography.*`, `theme.focus_ring`, `theme.min_hit_area`.
- Статусы и ранги не передаются одним цветом: нужны глиф и текст/aria
  (`StatusTone::default_glyph()`, `Role::Status`). `Badge`/`Status` следуют
  этому правилу; цветной точки недостаточно.
- Focus-ring: 2 px `cyan`, отступ 2 px, виден и при мышином вводе; минимальная
  hit-area — 24×24 px.
- Примитивы реализуют `Styled`, хранят `StyleRefinement` и позволяют снаружи
  дописывать отступы/размеры: например, `Button::new("id", "Save").w_full()`.
  Не затирай пользовательский `style` при рендере — накладывай его поверх
  базовых стилей.
- Метод `Sizable::size(ControlSize)` пересекается по имени с GPUI
  `Styled::size(width, height)`; при импортированном `gpui::prelude::*`
  используйте UFCS `Sizable::size(control, ControlSize::Sm)` или явный
  inherent-метод компонента (у `Tabs`/`SegmentedControl` он есть).

## 6. Правила вёрстки и интерактивности

- `.on_click(...)`, `.hover(...)`, `.active(...)`, `.tooltip(...)`,
  `.track_focus(...)` и т. п. работают на `Stateful<Div>` — не забывай
  `.id(...)` (для списков/повторов id должен быть уникальным).
- Предпочитай `SharedString` для строк в полях компонентов: дешёвое
  клонирование, `From<&'static str>` и `From<String>`.
- Числовые колонки таблиц — моноширинный шрифт
  (`theme.typography.mono_family`) и выравнивание по правому краю.
- Для длинных списков (> ~50 строк, таблицы, лидерборды, логи) используй
  `uniform_list`, а не `.children(items.map(...))`: рендерится только видимый
  диапазон, без O(N²) и без построения всех строк.
- Контейнер скроллируемого flex-списка должен иметь `.min_h_0()` и
  `.overflow_hidden()`, иначе flexbox растянет его за пределы окна и скролл
  не появится.
- Всплывающие слои (popover, dropdown, modal) размещай через `deferred(...)` /
  `anchored()` (при необходимости `snap_to_window_with_margin`), чтобы их не
  обрезал `overflow_hidden` родителя; закрытие по клику вне области —
  `on_mouse_down_out(...)`. Закрытие по `Esc` и возврат фокуса на триггер —
  ответственность виджета или хоста (документируй границу в модуле).
- Модалки: клики/scroll/pinch внутри карточки не должны всплывать к вьюпорту
  мира (`.on_mouse_down`, `.on_mouse_up`, `.on_scroll`, `.on_pinch` с
  `cx.stop_propagation()`); клик по backdrop вызывает `on_dismiss`.

## 7. Доступность и тесты

- Каждый интерактивный элемент: роль (`Role::Button`, `Role::Tab`,
  `Role::TabList`, `Role::Dialog`, `Role::Status`, ...), доступное имя
  (`aria_label`/`aria_description`), видимый focus-ring и клавиатурная
  активация (где применимо).
- Компоненты, читающие `Theme`, требуют `vitagene_ui_kit::init(cx)` до
  рендера. В тестах используй `TestAppContext::single()` +
  `app.update(|cx| vitagene_ui_kit::init(cx))` и `VisualTestContext` /
  `window.draw(app)`; примеры есть в
  `crates/vitagene-ui-leaderboard/tests/gpui_tests.rs` и
  `crates/vitagene-ui-kit/tests/theme_contract.rs`.
- Тесты должны проверять инварианты, а не только «не паникует»: значение
  токенов, контраст, роль/aria в a11y-дереве, клики/disabled, фокус и
  клавиатуру, закрытие popover/modal, виртуализацию 10 000 строк.
- Не добавляй тестовые обходы, ослабляющие проверки, и не удаляй чужие тесты
  ради зелёного прогона.

## 8. Проверки перед завершением задачи

Для изменений в `vitagene-ui-kit`:

```sh
cargo fmt -p vitagene-ui-kit -- --check
cargo check -p vitagene-ui-kit
cargo test -p vitagene-ui-kit
cargo clippy -p vitagene-ui-kit --all-targets -- -D warnings
```

Если затронуты потребители (`apps/desktop`, `vitagene-ui-*`) — дополнительно
их `fmt`/`test`/`clippy` и обязательный `cargo check --workspace`. Не оставляй
неиспользуемые импорты/переменные и предупреждения компилятора. Для
docs-изменений — `dotnet run --file scripts/check-doc-links.cs`.

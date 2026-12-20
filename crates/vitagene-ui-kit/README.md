# vitagene-ui-kit

Общий GPUI UI-kit Vitagene: design tokens v0, метрики раскладки и
переиспользуемые примитивы/виджеты. Единственный источник базовых токенов для
`apps/desktop` и доменных UI-крейтов `vitagene-ui-*`.

Границы и порядок миграции — в [ADR-0027](../../docs/adr/0027-shared-gpui-ui-kit.md).
Дизайн-токены нормативно описаны в [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md) §6.6.
Правила разработки компонентов — в [`AGENTS.md`](AGENTS.md).

## Границы

- Зависит только от `gpui` (workspace `0.3.0`); `#![forbid(unsafe_code)]`.
- Не импортирует ядро симуляции, `vitagene-protocol`, `vitagene-render`, мир,
  `SimBridge`, desktop i18n/AccessKit-FSM и доменные типы `Cell`/`Genome`/
  `Lineage`. `PreviewTheme` и растры phenotype остаются в
  `vitagene-render`/`vitagene-ui-phenotype`.
- Направление зависимостей: `apps/desktop` и `vitagene-ui-*` →
  `vitagene-ui-kit` → `gpui`.

## Подключение

```rust
// один раз при старте приложения:
vitagene_ui_kit::init(cx);

// доступ к активной теме:
let theme = vitagene_ui_kit::ActiveTheme::theme(cx);
```

`Theme::dark()` содержит точные design tokens v0: `colors.{bg, panel,
panel_alt, viewport_bg, line, selection, cyan, teal, amber, magenta, text,
muted}`, `radii.{sm, md}`, `spacing.{grid, xs, sm, md, lg}`, `typography.*`,
`focus_ring` (2 px cyan, offset 2 px) и `min_hit_area` (24×24 px).

## Состав

### Примитивы (`primitives`, stateless `RenderOnce`)

- `Button::new(id, label)` — варианты `ButtonVariant::{Primary, Secondary,
  Ghost, Outline}`, размеры `ControlSize::{Sm, Md}` (`Sizable`), `.icon`,
  `.tooltip`, `.on_click`, `.aria_label`/`.aria_description`, трейты
  `Disableable`/`Selectable`/`Sizable`/`Styled`.
- `IconButton::new(id, glyph, aria_label)` — квадратная кнопка с обязательным
  accessible label, hit-area ≥ 24×24.
- `Glyph::new(glyph)` / `Icon` — текстовая/Unicode-иконка с наследованием
  цвета и размера (SVG asset pipeline намеренно не входит в kit).
- `Badge::new(label).tone(tone).glyph(glyph)`, `Status::new(label)` и
  `StatusDot::new(label)` — семантические статусы с обязательными
  глифом/текстом (не только цветом), `Role::Status`.
- `Tooltip` + `attach_tooltip(element, text)` — обёртка над GPUI tooltip.
- `TruncatedText::new(id, text)` — однострочный текст с `min_w(0)` +
  `overflow_hidden` + `text_ellipsis`, полным текстом в hover-тултипе и
  AccessKit `Label` (правило «Truncate + Tooltip», VIT-200); `.mono(true)` для
  чисел/ID, `.tooltip_text(...)` для отдельного полного текста.
- `Tabs::new(id, labels, selected)` и `SegmentedControl::new(id, labels,
  selected)` — контролируемые вкладки/сегменты с `.on_select(...)`,
  `.focus_handle(...)`, клавиатурой Left/Right/Home/End/Enter/Space,
  `Role::TabList`/`Role::Tab` и `aria_selected`.
- `InspectorSection::new(id, title, expanded)` — контролируемый аккордеон:
  `.summary(...)`, `.description(...)` (иконка `(i)` 24×24 с Tooltip и
  aria-label), `.on_toggle(next_expanded)`, `.focus_handle(...)`, `.compact(bool)`,
  `.state_labels(expanded, collapsed)`, `.content(...)` (тело рендерится только
  в раскрытом состоянии), `.selected(bool)`/`Selectable`, фокус-ring 2 px cyan,
  `aria_expanded`, Enter/Space через встроенную клавиатурную активацию GPUI.
- `KeyValueRow::new(label, value)` — строка «muted ключ — значение»:
  `KeyValueLayout::{Between, Start}` (`.justify_between()`/`.justify_start()`),
  `.key_width(...)`/`.min_key_width(...)`, `.mono(bool)`,
  `.value_align_right(bool)`, `.tooltip(bool)`; значение обрезается
  (`min_w(0)`/ellipsis), полный текст доступен в tooltip.
- `ProgressBar::new(id, fraction)` — тонкая полоса с клампом доли `0..=1`
  (`NaN -> 0`), `.label(...)`, `.value_label(...)`, `.aria_label(...)`,
  `.aria_value(...)`, `.tone(StatusTone)`, `.mono(bool)`; `Role::ProgressIndicator`
  с `aria_label`, numeric value `0..=1`, min/max и видимой подписью/значением.

### Layout (`layout`)

- `ModalWindow::new(id, aria_label)` — полноэкранный backdrop и карточка с
  `.title(...)`, `.subtitle(...)`, `.tabs(...)`, `.actions(...)`,
  `.body(...)`/`.content(...)`, `.on_dismiss(...)`, `.close_label(...)`,
  `.close_focus(FocusHandle)`, `.width(Pixels)`. Клик вне карточки закрывает
  модалку; клики/scroll/pinch внутри карточки не всплывают к миру. Host
  отвечает за overlay-routing, Esc, focus-trap и AccessKit `modal` flag.
- `ModalWindow::backdrop(id, label, card, cx, dismiss)` принимает уже готовую
  карточку с ролью диалога. Размеры рассчитываются от окна. Дополнительного
  контейнера между фоном и карточкой нет. Приложение назначает фону постоянный
  фокус и флаг модальности, сохраняет порядок переходов и возвращает фокус при
  закрытии. Все окна рабочего стола используют этот вариант (VIT-188).

### Виджеты (`widgets`)

- `Popover::new(id, trigger_label)` — контролируемая выпадающая панель
  (`anchored()`/`deferred()`, `on_mouse_down_out`, Esc, возврат фокуса на
  триггер, `aria_expanded`). Builder: `.content(...)`, `.open(bool)`,
  `.on_toggle(...)`, `.on_dismiss(...)`, `.trigger_content(...)`,
  `.panel_label(...)`, `.focus_handle(FocusHandle)` (интеграция с
  детерминированным tab-порядком/фокус-регистром хоста).
- `FilterDropdown::new(id, label)` — композитный фильтр `Filters (N)` поверх
  `Popover`: `.active_count(n)`, `.content(...)`, `.on_reset(...)`,
  `.reset_label(...)`, `.open(...)`, `.on_toggle(...)`, `.on_dismiss(...)`.
- `DataTable::new(id, columns, row_count, row_builder)` — контролируемая
  таблица над `uniform_list`: `ColumnDef` (alignment/width/sortable),
  `SortState`/`SortDirection`, `on_sort`, `.selected_row`, `.highlight_row`,
  `.row_actions`, `.on_row_click`, `.on_range_built`, `.scroll_handle`,
  `.aria_label`, `.empty_message`. Числовые колонки (`right_aligned`)
  используют моноширинный шрифт темы; рендерится только видимый диапазон
  (10 000 строк — bounded число строк за кадр). Таблице нужна ограниченная
  высота (например `.h(px(320.0))` или `.flex_1().min_h_0()`).

## Правила UI (VIT-200)

1. **Truncate + Tooltip.** Любой текст в списке, таблице, строке или бейдже
   фиксированной/адаптивной ширины должен иметь `min_w(0)` +
   `overflow_hidden` + `text_ellipsis()`/`truncate` и полный текст в
   тултипе/`aria_description`. Используйте `TruncatedText`, `KeyValueRow`,
   `Tooltip` и `DataTable`; не допускайте вылезания текста за карточку,
   строку или панель (актуально для Command Palette VIT-195, Inspector
   VIT-196…199, шапки/рейла VIT-193/194, Leaderboard VIT-168…172, Genome Lab
   VIT-174…179).
2. **Primary vs Meta/Debug.** В Game View (VIT-192) на экране только Primary:
   контрастный основной текст (`theme.colors.text`) и главные действия.
   Вторичные подписи — `Meta` (`theme.colors.muted`) либо под
   hover/focus-тултипом/Details. Технические детали — `Debug` (source/protocol
   labels, LOD/α/CPU ms, GetCell/GetCellVm, gaps/unavailable, внутренние имена
   операций) — показываются только в Dev Mode (F3) или в раскрываемых
   технических Details; они не смешиваются с Primary без иерархии. Полный
   текст остаётся доступным через a11y и tooltip.

## Пример

```rust
use gpui::prelude::*;
use gpui::{Context, IntoElement, div};
use vitagene_ui_kit::{ActiveTheme, Button, ButtonVariant, Status, StatusTone, Tabs};

fn toolbar(cx: &mut Context<MyView>) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .flex()
        .items_center()
        .gap(theme.spacing.sm)
        .bg(theme.colors.panel)
        .child(
            Button::new("save", "Save")
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.save();
                    cx.notify();
                })),
        )
        .child(Status::new("Running").tone(StatusTone::Positive))
        .child(
            Tabs::new("tabs", ["Cells", "Genomes", "Lineages"], 0)
                .on_select(cx.listener(|this, index, _window, cx| {
                    this.set_tab(index);
                    cx.notify();
                })),
        )
}
```

## Миграция потребителей (VIT-187)

- `apps/desktop/src/main.rs`, `apps/desktop/src/accessibility.rs`:
  базовые токены реэкспортируются из `vitagene_ui_kit::theme`, desktop вызывает
  `vitagene_ui_kit::init(cx)` при запуске; AccessKit/CVD/contrast-проверки
  остаются в desktop.
- `crates/vitagene-ui-editor/src/theme.rs`: `TOKEN_*` реэкспортируются из kit,
  синтаксическая `TokenPalette` остаётся в редакторе производной от базовых
  токенов.
- `crates/vitagene-ui-leaderboard/src/panel.rs`: `LeaderboardTheme::default()`
  строится из `Theme::dark().colors`; публичный `LeaderboardTheme` и
  `PreviewTheme` сохранены.
- Guard-тест `tests/token_single_source.rs` не даёт вернуть дубли литералов
  базовых токенов в эти четыре файла. Следующие потребители — существующие
  карточки Leaderboard UI `VIT-168…172` и миграция desktop modal/tooltip
  (`VIT-188`).

## Проверки

```sh
cargo fmt -p vitagene-ui-kit -- --check
cargo check -p vitagene-ui-kit
cargo test -p vitagene-ui-kit
cargo clippy -p vitagene-ui-kit --all-targets -- -D warnings
```

Тесты: `tests/theme_contract.rs` (токены v0, контраст, init),
`tests/token_single_source.rs`, `tests/primitives_a.rs`,
`tests/primitives_tabs.rs`, `tests/inspector_primitives.rs`,
`tests/modal_window.rs`, `tests/popover_filter.rs`, `tests/data_table.rs`.

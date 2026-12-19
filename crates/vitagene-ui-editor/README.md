# vitagene-ui-editor

GPUI-слой представления редактора генома Vitagene: виртуализированный вьюпорт
ассемблера, подсветка синтаксиса, gutter, выделение/курсор, диагностические
маркеры, hit-testing и панель **Problems** с quick fixes. Семантическое состояние
(текст, CST/токены, диагностики, selection, документ, live-валидация и
quick-fix guard) берёт из headless-ядра
[`vitagene-genome-editor`](../vitagene-genome-editor/README.md).

Решение и границы —
[ADR-0015](../../docs/adr/0015-genome-editor-core-crates.md); контракт —
[`docs/13-debugger-contract.md`](../../docs/13-debugger-contract.md) §13.14 и
[`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md) §6.6/§6.10.

## Границы

- Префикс `vitagene-ui-*` разрешает `gpui`/`gpui_platform` по `AGENTS.md`;
  это единственный библиотечный крейт с GPUI помимо `apps/desktop`.
- Зависит от `vitagene-genome-editor` (семантика) и `vitagene-genome`
  (`OpcodeCategory`, `InstructionDescriptor`, `Opcode`); не знает о мире,
  `SimBridge`, протоколе, apply, sandbox и compare.
- UI-локальными остаются геометрия, скролл, раскладка, blink и
  позиционирование; семантикой владеет editor core.
- Крейт не читает и не мутирует мир, RNG, `state_hash`, очереди и
  планировщик; ввод/скролл/фокус — только UI-состояние.
- В UI-крейте допустимы `f32` для логических пикселей и метрик GPUI; смещения
  текста/диагностик остаются целочисленными байтовыми/UTF-16 смещениями ядра.
- Код, имена и комментарии — на английском, документация — на русском.

## Архитектура (VIT-126)

```
EditorDocument (editor core)  →  EditorViewModel (модель, семантика + view-state)
                                         │
                 canvas prepaint (только видимые строки)
                 └─ tab-expand → token spans → GPUI shape_line → PreparedFrame
                                         │
                                  paint: quads + glyphs + underlines
EditorViewport (GPUI Render + Focusable + input)
  ├─ div: track_focus, on_mouse_down/move/up, on_scroll, on_key_down
  ├─ canvas: prepaint/paint только видимого окна строк
  ├─ blink task: таймер 530 мс, App::reduce_motion() ⇒ курсор не мигает
  └─ Rc<Cell<Bounds>>: фактические границы из prepaint для hit-testing
```

- **Виртуализация.** `EditorViewModel` парсит источник один раз (CST +
  диагностики), но текст строки, раскрытие табов, подсветка, shaping и
  отрисовка вычисляются только для `visible_line_range(viewport)` —
  `EditorViewport` рисует через `gpui::canvas` и `ShapedLine` только видимые
  строки. Для 4096 строк в окне ~20 строк выкладывается ~20 строк, а не 4096;
  лимита в 160 строк нет.
- **Реальные метрики.** Ширина и x-координаты берутся из
  `WindowTextSystem::layout_line` / `shape_line` (GPUI shaped text), ширина
  символа не хардкодится. `GpuiTextMeasurer` использует тот же text system
  для hit-testing; `FixedAdvanceMeasurer` — детерминированный headless-хелпер
  для тестов/инструментов без окна.
- **Табы.** Табы раскрываются в пробелы до следующего tab-stop по
  отображаемым колонкам (`tab_width`, по умолчанию 4, диапазон 1..=16).
  Хранятся обратные таблицы `source ↔ display` смещений, поэтому
  hit-testing/selection/диагностики работают в байтах источника, а paint — в
  раскрытом тексте.
- **Scroll/UI scale/DPR.** `scroll_top` — логические пиксели от верха;
  `set_scroll_top`/`set_viewport_size` зажимают диапазон. `EditorTheme::ui_scale`
  (0.5..=3.0) масштабирует `font_size`/`line_height`; `Window::scale_factor()`
  сохраняется в модели (`scale_factor`) и учитывается GPUI при отрисовке
  (логические координаты → device pixels). Тики штрихов — логические пиксели.
- **События.** Клик/драг/двойной/тройной клик вызывают методы editor core
  (`TextBuffer::click/click_extend/double_click/triple_click/drag`), стрелки/
  Home/End/PageUp/PageDown/Ctrl+A — `move_*`/`select_all`, после движения
  курсор прокручивается в видимую область (`scroll_into_view`). Колесо мыши
  меняет `scroll_top` (дельты в строках переводятся через `line_height`).
- **Курсор и reduced motion.** Курсор мигает таймером-задачей; при
  `App::reduce_motion() == true` он остаётся видимым и не переключается.
  Любое взаимодействие сбрасывает фазу в «видим».

## Публичный API

| Тип/функция | Назначение |
| --- | --- |
| `EditorViewport` | GPUI-виджет (`Render`, `Focusable`): `new(model, cx)`, `with_document(doc, cx)`, `model()`, `model_mut()`, `cursor_blink_visible()`, `reset_cursor_blink(cx)`, `viewport_bounds()` |
| `EditorViewModel` | Модель: `new(doc)`, `from_source(src)`, `document()`, `set_document/set_source`, `source()`, `cst()`, `diagnostics()`, `theme()/set_theme()`, `tab_width()/set_tab_width()`, `font_size()`, `line_height()`, `line_count()`, `viewport_size()/set_viewport_size()`, `scale_factor()/set_scale_factor()`, `geometry()`, `scroll_top()/set_scroll_top()/scroll_by()`, `scroll_to_line()`, `ensure_line_visible()`, `scroll_into_view()`, `scroll_to_diagnostic()`, `selection_set()/set_selection_set()`, `selection()/set_selection()`, `click_at/click_extend_at/double_click_at/triple_click_at/drag_selection/select_all/move_cursor`, `gutter_width()`, `text_origin_x()`, `visible_line_range()`, `visible_lines()`, `visible_styled_spans()`, `visible_diagnostics()`, `gutter_markers()`, `hit_test()`, `offset_to_point()` |
| `EditorViewportGeometry` | `{ width, height, scroll_top, scale_factor }`; `new`, `with_scroll_top`, `with_scale_factor` |
| `VisibleLine` | `{ line, display_text, spans }` — видимая строка в раскрытых координатах |
| `StyledSpan` | `{ line, range (display bytes), source_range, kind }` |
| `HighlightKind` | `Comment`, `Keyword`, `Directive`, `Mnemonic(OpcodeCategory)`, `Register`, `Channel`, `ScanChannel`, `Number`, `Label`, `GeneActive`, `Identifier`, `Punctuation`, `Comparator`, `Unknown` |
| `EditorTheme`, `TokenPalette`, `MnemonicPalette`, `TokenStyle` | Тема, палитра токенов и стилей (цвет/вес/наклон) |
| `DiagnosticUnderline` | `Wavy` (error), `Dashed` (warning, quads), `Solid` (info) |
| `EditorHit`, `EditorPoint` | Результаты hit-testing: line (0-based), byte offset/column, char/UTF-16 column, `TextPosition`, x/y в координатах вьюпорта |
| `GutterMarker` | `{ line, severity, glyph, quick_fix }` |
| `CursorMotion` | `Left/Right/WordLeft/WordRight/LineStart/LineEnd/DocumentStart/DocumentEnd/Up/Down/PageUp/PageDown` |
| `EditorTextMeasurer`, `GpuiTextMeasurer`, `FixedAdvanceMeasurer` | Измерение текста: реальные метрики GPUI / детерминированный headless |
| `EditorLanguage`, `EditorStrings` | EN/RU подписи для легенды/тултипов хоста (`for_language`) |
| `EditorViewShell` | Совместимая обёртка каркаса VIT-123 (`new/with_document/document/set_document`, `Render` лениво встраивает `EditorViewport`) |
| `classify_token` | Токен лексера → `HighlightKind` |
| `ProblemsModel` | Детерминированная модель панели: `new(source, diagnostics)`, `from_diagnostics`, `from_view_model`, `update`, `update_from_view_model`, `entries()`, `visible_entries()`, `filter()/set_filter()/clear_filter()`, `counts()`, `selected_index()/selected_entry()/select()/select_next/previous/first/last`, `click_entry()`, `jump_for_selected()`, `take_pending_jump()`, `quick_fixes_for_selected()`, `open_quick_fix_picker()`, `picker()/picker_accept()/picker_cancel()`, `handle_key()`, `empty_message()`, `language()/set_language()` |
| `ProblemsPanel` | GPUI-виджет (`Render`, `Focusable`): `new(model, cx)`, `model()/model_mut()`, `theme()/set_theme()`, `handle_key()`, `click_entry()`, `take_pending_jump()`, `accept_quick_fix_into_document()` |
| `ProblemEntry`, `ProblemSelection`, `ProblemCounts` | Строка проблем (`severity/category/line/column/code/message/source/glyph/quick_fix_available`), цель перехода (`diagnostic_index/span/line/column`) и счётчики errors/warnings/info/structural/runtime |
| `ProblemsFilter` | Фильтр по `severity`, `category` и регистронезависимому `query` (message/code/source/severity/category) |
| `ProblemsKey`, `ProblemsAction` | Клавиши `Up/Down/Home/End/Enter/Escape` и результат (`SelectionChanged`, `Activate`, `QuickFixSelectionChanged`, `AcceptQuickFix`, `Dismissed`, `None`) |
| `QuickFixPicker` | Data-level модель выбора фикса для выбранной диагностики: `open/close/select/select_next/select_previous/accept`, `fixes()`, `selected_fix()` |
| `ProblemsStrings` | EN/RU подписи панели (`for_language`), EN/RU `EditorStrings`-совместимость (`editor_strings`) |
| `reveal_in_view_model` | Применить `ProblemSelection` к `EditorViewModel`: выделить span и `scroll_to_diagnostic` (fallback `scroll_into_view`) |
| Re-exports | `OpcodeCategory`, `Diagnostic`, `DiagnosticCategory`, `DiagnosticSeverity`, `DiagnosticsEngine`, `DiagnosticsSnapshot`, `QuickFix`, `QuickFixError`, `QuickFixKind`, `QuickFixSafety`, `TextEdit`, `Selection`, `SourceSpan`, `Token`, `TokenKind`, `gpui_platform` |

Пример интеграции в desktop (VIT-134/130):

```rust
let model = EditorViewModel::new(editor_document);
let viewport = cx.new(|cx| EditorViewport::new(model, cx));
// ...
div().size_full().child(viewport)
```

Модель можно использовать без окна: `EditorViewModel::from_source(src)` +
`EditorViewportGeometry::new(px(800.0), px(600.0))` +
`visible_styled_spans`/`hit_test`/`offset_to_point` с `FixedAdvanceMeasurer`.

## Problems panel и quick fixes (VIT-129)

- **Модель.** `ProblemsModel` строит `ProblemEntry` из `Diagnostic` ядра и
  `LineIndex` (1-based line/column). Сортировка детерминирована: severity
  (`Error → Warning → Info`), затем location (`line/column/span`), code,
  message и индекс диагностики; `HashMap` не используется. Записи явно
  разделены на `DiagnosticCategory::Structural` (ошибки синтаксиса/ассемблера/
  структурной валидации) и `Runtime` (предупреждения `ValidationReport`), с
  отдельными счётчиками `errors/warnings/info/structural/runtime`.
- **Фильтр и выбор.** `ProblemsFilter` фильтрует по severity, category и
  регистронезависимому тексту (message/code/source/category/severity label).
  Выбор — индекс в `visible_entries()`; `Up/Down/Home/End` перемещают его без
  зацикливания, `Enter` возвращает `ProblemsAction::Activate(ProblemSelection)`
  (span + line/column + `diagnostic_index`) и открывает picker, если для
  диагностики есть проверенные quick fixes; `Escape` закрывает picker/снимает
  pending-переход. `click_entry(index)` выбирает строку и возвращает ту же цель
  перехода. `take_pending_jump()` забирает её для `EditorViewport`.
- **Quick-fix picker.** `QuickFixPicker` хранит список фиксов выбранной
  диагностики (только structural/syntax; runtime warnings фиксов не дают),
  выбранный индекс, `accept()`/`close()`; `ProblemsPanel` рисует его над
  списком и применяет принятый фикс только через
  `accept_quick_fix_into_document(&mut EditorDocument)`, не мутируя документ
  внутри модели. Guard и атомарность даёт editor core (`quick_fixes_for_*`,
  `apply_quick_fix`).
- **Рендер.** `ProblemsPanel` — GPUI `Render` + `Focusable` на `uniform_list`
  (виртуализированный список, только видимые строки), с header-счётчиками,
  цветом severity из `EditorTheme` и обязательным non-color дублированием:
  glyph (`✕`/`⚠`/`✎`) + текстовая подпись severity + category label +
  маркер `✎ quick fix` при наличии фикса. Пустые состояния: `No problems` при
  отсутствии диагностик и `No matching problems` при пустом результате
  фильтра; EN/RU — через `EditorLanguage`/`ProblemsStrings`.
- **Интеграция с view-model.** `ProblemsModel::from_view_model(&model)` и
  `update_from_view_model(&model)` берут `source()`/`diagnostics()`;
  `reveal_in_view_model(&selection, &mut model)` выставляет selection на span
  диагностики и прокручивает через существующий `scroll_to_diagnostic`.
  Существующие API `EditorViewModel`/`EditorViewport` не изменены.

## Тема, токены и подсветка

Тема `EditorTheme::default()` построена на дизайн-токенах v0
(`docs/06-interface-gpui.md` §6.6), второй палитры нет: `bg/panel/panel_alt/
viewport_bg/line/cyan/teal/amber/magenta/text/muted`. Цвета мнемоник по 14
категориям `OpcodeCategory` (из `Opcode::descriptor().category`) — производные
смеси этих же токенов, по одному стилю на категорию (`MnemonicPalette`).

- Токены: комментарии — `muted` italic; ключевые слова (`GENE`, `END`,
  `PRIORITY`, `COST`, `WHEN`, `AND`, `OR`, …) — `magenta` bold; директивы
  (`CONST`, `NONCODING`, `MUTATOR`, `.word`) — `amber` bold; регистры/метки —
  `cyan`; каналы — `teal`; scan-каналы — смесь `teal/cyan`; числа — `amber`;
  `ACTIVE:<n>`/компараторы — `magenta`; unknown/invalid — `amber` bold;
  пунктуация — `muted`.
- Диагностики: цвет `amber` (error/warning) или `cyan` (info), плюс
  non-color маркеры в gutter: `✕` error, `⚠` warning, `✎` info/quick-fix.
  Подчёркивания: error — wavy (`UnderlineStyle { wavy: true }`), warning —
  честная dashed-линия из коротких quads (в GPUI 0.3 нет dashed-underline
  примитива), info — solid `cyan`.
- Gutter: номер строки (1-based, right-aligned), ячейка маркера, текущая
  строка подсвечивается `panel_alt`, разделитель `line`; при фокусе — focus
  ring 2 px `cyan` с inset 1 px.
- Метрики по умолчанию: mono 12 px / line-height 18 px, tab 4, gutter padding
  8 px, текстовая padding 8 px, курсор 2 px, stroke 1 px; всё настраивается
  полями `EditorTheme`.
- i18n: мнемоники ISA, ID, регистры и единицы не переводятся; для легенды/
  тултипов хоста есть `EditorStrings::for_language(EditorLanguage::En/Ru)`.
  Кириллица в комментариях/идентификаторах/метках подсвечивается и
  хит-тестится через UTF-16 смещения ядра.

## Тесты и проверки

```sh
cargo fmt -p vitagene-ui-editor -- --check
cargo check -p vitagene-ui-editor
cargo test -p vitagene-ui-editor
cargo clippy -p vitagene-ui-editor --all-targets -- -D warnings
```

- `tests/viewport_model.rs`: golden token→kind последовательность и стиль для
  каждого вида/категории; unknown/invalid; EN/RU строки и кириллический
  источник; диагностики/маркеры/underlines/scroll-to-diagnostic;
  виртуализация >160 и 4096 строк (только видимое окно, скролл меняет окно);
  hit-testing на табах/кириллице/эмодзи/UTF-16/скролле/gutter + round-trip
  `offset ↔ point`; `ui_scale`; selection-операции; детерминизм.
- `tests/problems_panel.rs`: сортировка/category-разделение и non-color
  glyph/label, фильтры severity/category/query и пустые состояния, навигация
  Up/Down/Home/End/Enter/Escape + click/jump, quick-fix picker
  open/accept/cancel и отсутствие фиксов у runtime warnings, EN/RU строки,
  интеграция с `EditorViewModel`/`reveal_in_view_model`, детерминизм и GPUI
  рендер списка/пустого состояния через `TestApp`.
- `tests/gpui_smoke.rs` (GPUI `test-support`, `TestApp`/`TestAppWindow`):
  отрисовка, клик через реальные shaped-метрики, колесо/скролл, resize,
  `simulate_scale_factor_change` → `scale_factor`, multi-range selection,
  painted quads/underlines (error wavy), reduced-motion blink, рендер только
  видимых строк для 4096 строк, совместимость `EditorViewShell`.
  Примечание: в GPUI 0.3.0 `TestAppWindow::simulate_resize` держит borrow
  `App`, из-за чего отложенный `bounds_changed` callback пропускается; тест
  вызывает `window.bounds_changed(cx)` после `simulate_resize`.

## Ограничения и что осталось для интеграции в desktop

- VIT-126 покрывает вьюпорт/рендер/hit-testing/навигацию; **попапы
  IntelliSense (completion/hover)** — следующие карточки (VIT-127/128/135).
- Текстовый ввод/IME/undo-redo/clipboard в виджет ещё не подключены:
  обрабатываются клик/драг-выделение, навигация стрелками/Home/End/PageUp/
  PageDown, Ctrl+A; правки документа идут через editor core и будут
  подключены в карточке редактирования/desktop-интеграции. `EditorViewModel`
  намеренно не даёт `&mut EditorDocument`, чтобы CST/диагностики не устаревали;
  замена текста — `set_source`/`set_document`.
- Нет горизонтального скролла и soft-wrap: длинные строки обрезаются
  `overflow_hidden`; при клике правее конца строки курсор ставится в конец.
- Hit-testing измеряет строку нормальным начертанием mono-шрифта темы;
  для жирных/курсивных runs в пропорциональном шрифте возможны небольшие расхождения
  (для mono-шрифтов advance совпадает). Ширина таба считается в колонках
  Unicode-скаляров, а не в пикселях глифов.
- Хост отвечает за фокус окна/панель, заголовки и легенду (строки
  `EditorStrings`); вьюпорт рисует только gutter/текст/маркеры.
- **Handoff для desktop (VIT-130/134).** Панель — самостоятельный entity;
  desktop владеет компоновкой (панель рядом/под вьюпортом), обновляет модель
  из `EditorViewModel` (`update_from_view_model`) или из `DiagnosticsEngine`
  snapshot (`DiagnosticsSnapshot::all_diagnostics`), забирает
  `take_pending_jump()` и применяет его через `reveal_in_view_model`, а
  принятый quick fix — через `accept_quick_fix_into_document` (или
  `vitagene_genome_editor::apply_quick_fix`) с последующим commit/validate в
  `GenomeLabState`. Клик по строке и клавиатура уже работают внутри панели;
  live debounce и структурный/runtime split — в editor core
  (`DiagnosticsEngine`/`LiveDiagnostics`), панель лишь отображает снимок.
- Миграция `GenomeLabState` и `apps/desktop/src/genome_lab_ui/editor.rs` на
  этот крейт, а также detachable-окно — VIT-134/130; поведение desktop,
  мира, `SimBridge`, RNG и `state_hash` не затрагивается.
- `EditorViewShell` оставлен как совместимая обёртка каркаса VIT-123; новый
  код должен использовать `EditorViewport`.

## Поиск, структура, сворачивание и power tools (VIT-131)

Новые модули `find`, `outline`, `folding`, `power_tools` и их реэкспорты в
`lib.rs` аддитивны: существующие `EditorViewModel`/`EditorViewport`/
`ProblemsPanel` API не изменены.

- **Find/Replace (`find`).** `FindReplaceModel` — headless-состояние:
  `query()/set_query`, `replace_text()/set_replace_text`,
  `options()/set_options`, `set_case_sensitive`/`set_whole_word` (и toggle),
  `replace_mode()/set_replace_mode/toggle_replace_mode`, `refresh(source,
  caret)`, `matches()/match_count/current_index/current_match/
  current_selection`, `status()` → `FindStatus::{Idle, NoMatches, Match}`,
  `status_text(EditorLanguage)` (`"No matches"`/`"Нет совпадений"`,
  `"1 of 2 matches"`/`"1 из 2 совпадений"`), `next/previous(source, caret)`,
  `step_next/step_previous()`, `select_current_in_document`,
  `replace_current(&mut EditorDocument)`, `replace_all(&mut EditorDocument)`
  (замены одной undo-транзакцией, возвращают `ReplaceResult`).
  `FindStrings::for_language` — EN/RU подписи. `FindBar` — минимальный
  GPUI-entity (`Render`, `Focusable`, `FIND_BAR_HEIGHT_PX = 28`): рисует
  title/query/replace/status/подписи действий; хост владеет текстовым вводом
  и клавишами, обновляет модель через `refresh`/`replace_*`.
- **Outline (`outline`).** `OutlinePanelModel` поверх
  `vitagene_genome_editor::navigation::OutlineModel`: `new(source)`,
  `from_document`, `from_outline`, `refresh(source)`, `outline()`, `filter()/
  set_filter`, `set_query`, `set_kind`, `clear_filter`, `visible_rows()` →
  `Vec<OutlineRow>`, `visible_row_count`, `visible_symbols`,
  `selected_symbol_index/selected_symbol/selected_row_index`,
  `select_row(row) -> Option<OutlineTarget>`, `activate_row(row)`,
  `navigate_selected()`, `navigate_symbol(index)`, `move_selection(delta)`
  (clamp); при смене фильтра selection нормализуется к первому видимому
  символу. `reveal_outline_target_in_view_model(target, &mut EditorViewModel)`
  выставляет caret на offset и прокручивает `scroll_into_view`. `OutlinePanel`
  — минимальный GPUI-entity (`OutlineStrings` EN/RU, до
  `MAX_OUTLINE_PANEL_ROWS = 64` строк, non-color маркер `›`).
- **Folding (`folding`).** `FoldingProjection` оборачивает core
  `FoldingModel` и даёт UI-проекцию без изменения вьюпорта:
  `from_source/from_document/new`, `model()/model_mut()`, `visible_lines(),
  visible_row_count, row_for_source_line, source_line_for_row,
  max_scroll_top(line_height, viewport_height), visible_window(viewport,
  line_height), scroll_top_for_source_line(...), ensure_source_line_visible(
  line, current_scroll, line_height, viewport_height)`. Интеграция в painter
  `EditorViewport` намеренно не выполнялась (сохранение существующего
  поведения/тестов); handoff ниже.
- **Команды (`power_tools`).** `CommandDescriptor { id, title_key, title_en,
  title_ru, shortcut, kind: CommandKind::{Find, Navigation, Edit, View} }`,
  `POWER_TOOLS_COMMANDS`/`power_tools_commands()`, `command_by_id(id)`,
  `commands_of_kind(kind)`; хелперы `bracket_match_for_offset` /
  `bracket_highlight_for_offset` поверх core bracket matching.

### Handoff для desktop (command palette / shortcuts / окно)

Descriptor id и shortcut — для подключения в command palette/keybindings
`apps/desktop` (в этой карточке desktop не редактировался):

| id | EN / RU title | shortcut | kind |
| --- | --- | --- | --- |
| `editor.find` | Find / Найти | `Ctrl+F` | Find |
| `editor.replace` | Replace / Заменить | `Ctrl+H` | Find |
| `editor.findNext` | Find next / Найти далее | `F3` | Find |
| `editor.findPrevious` | Find previous / Найти назад | `Shift+F3` | Find |
| `editor.replaceAll` | Replace all / Заменить всё | `Ctrl+Alt+Enter` | Find |
| `editor.gotoLine` | Go to line / Перейти к строке | `Ctrl+G` | Navigation |
| `editor.outline` | Toggle outline / Показать структуру | `Ctrl+Shift+O` | View |
| `editor.toggleFold` | Toggle fold / Свернуть/развернуть | `Ctrl+Shift+[` | View |
| `editor.foldAll` | Fold all / Свернуть всё | `Ctrl+K Ctrl+0` | View |
| `editor.unfoldAll` | Unfold all / Развернуть всё | `Ctrl+K Ctrl+J` | View |
| `editor.duplicateLine` | Duplicate line / Дублировать строку | `Shift+Alt+Down` | Edit |
| `editor.duplicateSelection` | Duplicate selection / Дублировать выделение | `Ctrl+Shift+D` | Edit |
| `editor.moveLineUp` | Move line up / Переместить строку вверх | `Alt+Up` | Edit |
| `editor.moveLineDown` | Move line down / Переместить строку вниз | `Alt+Down` | Edit |
| `editor.deleteLine` | Delete line / Удалить строку | `Ctrl+Shift+K` | Edit |
| `editor.toggleLineComment` | Toggle line comment / Комментировать/раскомментировать | `Ctrl+/` | Edit |
| `editor.matchBracket` | Match bracket / Перейти к парной скобке | `Ctrl+Shift+\` | Navigation |

Соответствие команд core-API:

- find/replace → `FindReplaceModel`/`FindBar` + `navigation::find`;
  `editor.findNext`/`Previous` → `FindReplaceModel::{next, previous,
  step_next, step_previous}` и `select_current_in_document`.
- `editor.gotoLine` → `navigation::goto::{apply_goto_line, goto_line}`.
- `editor.outline` → `OutlinePanelModel`/`OutlinePanel` +
  `reveal_outline_target_in_view_model`.
- folding → `FoldingProjection::model_mut()` (`fold_at_line`,
  `toggle_at_line`, `fold_all`, `unfold_all`) + `visible_window`;
  для вьюпорта нужен отдельный шаг: painter/`EditorViewModel` пока рисует все
  строки, поэтому desktop должен либо отфильтровать видимые строки через
  `FoldingProjection`, либо ждать отдельной интеграции вьюпорта.
- line ops/comment → `navigation::power_tools::{duplicate_line,
  duplicate_selection, move_lines_up, move_lines_down, delete_current_line,
  toggle_line_comment}` поверх `EditorDocument`.
- auto-pairs → `navigation::power_tools::{handle_auto_pair,
  handle_auto_backspace}` (применить `edits` к документу одной транзакцией и
  выставить `selection`); `editor.matchBracket` →
  `bracket_match_for_offset`/`bracket_highlight_for_offset`.

Ограничения VIT-131:

- `FindBar`/`OutlinePanel` — минимальные render-панели без собственных
  text-input виджетов и keybindings; desktop владеет вводом/фокусом и
  раскладкой, вызывает методы моделей и применяет результаты к документу.
- `FindReplaceModel` не хранит документ и не следит за его ревизиями: после
  внешних правок нужен `refresh(source, caret)`.
- Folding не встроен в `EditorViewport`/`EditorViewModel` (аддитивность и
  обратная совместимость существующих тестов сохранены); доступна модель,
  проекция видимых строк и scroll-хелперы.
- `OutlinePanel` рисует максимум `MAX_OUTLINE_PANEL_ROWS` строк; полный
  список доступен через `OutlinePanelModel::visible_rows()` (для будущей
  виртуализации).
- Bracket matching — только `[`/`]` (грамматика ISA v1), без `()`/`{}`.
- Desktop, `SimBridge`, мир, RNG и `state_hash` не затрагиваются.

Тесты VIT-131: `tests/power_tools.rs` — модели Find/Replace (статусы EN/RU,
опции, next/prev/step, замены одной транзакцией), OutlinePanelModel
(фильтр/выбор/move/navigate/reveal во вьюпорте), `FoldingProjection`
(visible rows/scroll/placeholder), дескрипторы команд (уникальность EN/RU,
shortcuts, kinds, bracket helpers) и GPUI smoke `FindBar`/`OutlinePanel`;
существующие `viewport_model` (11), `gpui_smoke` (6) и `problems_panel` (8)
остаются зелёными.

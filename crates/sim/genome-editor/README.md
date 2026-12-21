# vitagene-genome-editor

Headless-ядро редактора генома Vitagene: единый источник истины для
синтаксиса ассемблера, текстового буфера/выделения/истории, language service
(completion, hover, diagnostics, formatter) и document/edit API.

Решение и границы зафиксированы в
[ADR-0015](../../../docs/adr/0015-genome-editor-core-crates.md); контракт
потребителей — в [`docs/13-debugger-contract.md`](../../../docs/13-debugger-contract.md)
(§13.10 и §13.14), архитектурные границы — в
[`docs/02-architecture.md`](../../../docs/02-architecture.md) (§2.5.1).

## Границы

- Крейт headless: без `gpui`, `gpui_platform`, UI-типов, GPU, файловой
  системы, сети, `unsafe`, `f32`/`f64`. Только целочисленные и фиксированные
  значения.
- Зависит только от публичных API `vitagene-genome` (ISA v1, ассемблер/
  дизассемблер, `InstructionDescriptor`) и `vitagene-genome-lab`
  (`validate_source` и типы валидации).
- Не читает и не мутирует мир, RNG, `state_hash`, очереди, планировщик,
  протокол и персистентность: правка черновика и диагностика не являются
  интервенцией.
- Не владеет draft FSM, apply gate, compare и sandbox — это ответственность
  `vitagene-genome-lab`; не хранит окно, `SimBridge` и UI-сессию — это
  ответственность `apps/desktop`.
- Код, имена и комментарии — на английском, документация — на русском.

## Зависимость от ISA и ассемблера

Нормативная таблица ISA и синтаксис ассемблера живут в
`crates/sim/genome` (`isa.rs`, `asm.rs`, `asm/parser.rs`,
`descriptor.rs`), а не здесь. Editor core строит токенизацию/CST/диагностики
и подсказки поверх этих публичных API и общих `InstructionDescriptor`, не
заводя собственную таблицу opcode и второй ассемблер. На этапе VIT-123
каркас только импортирует `vitagene_genome::ISA_VERSION` и вызывает
`vitagene_genome_lab::validate_source` как минимальный адаптер.

## Модули

| Модуль | Назначение | Статус |
| --- | --- | --- |
| `syntax` (`token`, `lexer`, `cst`, `parser`, `line_index`, `incremental`, `mapping`) | Lossless лексер/CST/парсер ассемблера, error recovery, байты + line/col + UTF-16, `IncrementalParser`, `SourceMap` source↔compiled word | VIT-124 Done |
| `buffer` (`text`, `selection`, `history`, `grapheme`) | UTF-8 `TextBuffer` с инкрементальным line index, selection/`SelectionSet`, клавиатура/мышь/clipboard/IME (data-level), `EditHistory` с атомарными `EditTransaction` | VIT-125 Done |
| `language` (`completion`, `hover`, `diagnostics`, `formatter`) | Структурированные `Diagnostic` (structural Error vs runtime Warning), `validate_assembly`; контекстный autocomplete + сниппеты + `CompletionSession` (VIT-127); hover/signature help/go-to-definition/references (VIT-128); канонический форматтер с guard по байтам сборки (VIT-135) | VIT-124/127/128/135 Done |
| `document` | `EditorDocument`: revision/dirty/commit/rollback, привязка к `DraftId`/`DraftRevision`, stale guard валидации | VIT-125 Done |
| `navigation` (`find`, `goto`, `outline`, `folding`, `brackets`, `power_tools`) | Литеральный find/replace одной транзакцией, go-to-line, outline символов из CST, folding-диапазоны/состояние/видимые строки, парные скобки, duplicate/move line, toggle `; `-comment, data-level auto-closing `[]` | VIT-131 Done |

Поведение desktop-редактора (`GenomeLabState`, `genome_lab_ui/editor.rs`) эти
крейты пока не заменяют — миграция выполняется в VIT-130/134.

## Статус карточек

- **VIT-124 (language service):** lossless лексер/CST/парсер, `LineIndex`,
  error recovery, `SourceMap`, `IncrementalParser`, диагностики и маппинг
  `AsmError`/`ValidationReport`.
- **VIT-125 (editing core):** `TextBuffer`, selection, undo/redo-транзакции,
  clipboard/IME data API, `EditorDocument` revision/dirty/rollback.
- **VIT-127:** `language::completion` — провайдер, сниппеты, `CompletionSession`,
  `CompletionAcceptance` (UI-попап подключается в `vitagene-ui-editor`).
- **VIT-128:** `language::hover` — `HoverProvider` (`hover`, `hover_info`,
  `signature_help`, `definition(s)`, `references_filtered`).
- **VIT-135:** `language::formatter` — `Formatter::{format, format_with_report,
  apply_to_document}`, `FormatResult`, `FormatError`.
- **VIT-129:** live-диагностика и quick fixes.
- **VIT-131:** `navigation` — find/replace, go-to-line, outline, folding,
  bracket matching, line ops, comment toggle, auto-closing pairs.
- **Дальше:** Genome Explorer/остальные панели (VIT-132), интеграция в desktop
  (VIT-134), миграция документов/файлов (VIT-130).

## Проверка

```sh
cargo fmt -p vitagene-genome-editor -- --check
cargo check -p vitagene-genome-editor
cargo test -p vitagene-genome-editor
cargo clippy -p vitagene-genome-editor --all-targets -- -D warnings
```

`tests/scaffold_smoke.rs` — минимальный smoke (`EditorDocument`/`TextBuffer`/
`Selection`, lossless lexer/CST, адаптер валидации);

`tests/language_service.rs` (VIT-124) — lossless round-trip, UTF-16/CRLF spans,
error recovery, маппинг `AsmError`/`ValidationReport`, `SourceMap`,
инкрементальный reparse == полный, 4096 инструкций;

`tests/editing_core.rs` (VIT-125) — операции буфера/selection, undo/redo-
транзакции, clipboard/IME/auto-indent, stale revision guard, property-style и
perf smoke 4096 строк;

`tests/language_completion.rs` (VIT-127) — контексты, операнды из дескрипторов,
фильтрация/ранжирование, сниппеты, `CompletionSession`;
`tests/language_hover.rs` (VIT-128) — hover всех видов, signature help,
definition/references; `tests/language_formatter.rs` (VIT-135) — форматирование,
guard, идемпотентность, Format on Save;
`tests/language_power_tools.rs` (VIT-131) — find/replace (unicode/CRLF/лимиты/
одна undo-транзакция), go-to-line, outline, folding, скобки, line ops, comment
toggle, auto-pairs и 4096 инструкций.

## Навигация и power tools (VIT-131)

Модуль `navigation` (экспортируется также из корня крейта для ключевых типов):

- **Find/Replace (`navigation::find`).** `find_matches(source, query,
  FindOptions)` / `find_matches_in_range` — литеральный поиск без перекрытий,
  опции `case_sensitive` (Unicode lowercase по скалярам), `whole_word`
  (alnum/`_`), `max_matches` (`0` → `DEFAULT_MAX_MATCHES = 10_000`), пустой
  запрос → нет матчей. `FindMatch { span, line (1-based), column (1-based) }`.
  Навигация: `next_match`/`previous_match` (с wrap), `match_at_offset`,
  `nearest_match`, `selection_for_match`. Замены: `replace_current`,
  `replace_in_match`, `replace_match_span`, `replace_all` → `ReplaceResult
  { replaced, changed, selection }`; применяются к `EditorDocument` одной
  undo-транзакцией через публичный buffer API, пустая замена удаляет, current
  выделяет замену, replace_all сохраняет selection через edit adjustment.
- **Go-to-line (`navigation::goto`).** `try_parse_goto_input` (ошибки `Empty`/
  `InvalidSyntax`/`InvalidNumber`), `parse_goto_input`, форматы `N`, `N:M`,
  `N : M`, `N M`; `resolve_goto_target`/`goto_line`/`goto_line_in_document`/
  `apply_goto_line` — 1-based line/col с clamp к границам строки (Unicode
  scalar column → UTF-8 offset), возвращает `ResolvedGoTo { line, line_index,
  column, offset, selection }`.
- **Outline (`navigation::outline`).** `OutlineModel::{from_source,
  from_document, from_cst}`; символы `Gene` (имя, span/line, `gene_index`,
  `instruction_count`, `expected_words`, `priority`, `cost`, `promoter`,
  `detail`), `Label` (имя, `gene_index`, `instruction_index`), `Word` (`.word`),
  `DirectiveConst`/`DirectiveNoncoding`/`DirectiveMutator`; сортировка по
  позиции; `OutlineFilter { query, kind }`, `filtered`, `rows` (с depth),
  `navigate` → `OutlineTarget { offset, line, line_index, column, selection }`,
  `symbol_at_offset`, `find_by_name`.
- **Folding (`navigation::folding`).** `FoldingModel::{from_source,
  from_document, from_cst, from_ranges}`; диапазоны `FoldKind::Gene`
  (`GENE..END`, обязательные) и `FoldKind::CommentBlock` (2+ подряд строк
  `;`/`//`). `FoldRange { id: FoldId { kind, gene_index, name, start_line,
  end_line, span }, hidden_lines, summary }`; placeholder вида
  `… N lines · GENE X …` / `… N lines · comment …` (0-based строки).
  Управление: `fold_at_line`/`unfold_at_line`/`toggle_at_line`,
  `fold_at_offset`/`unfold_at_offset`/`toggle_at_offset`, `fold_all`/
  `unfold_all`, `folded_range_starting_at`, `is_line_hidden`,
  `range_at_line`; видимые строки `visible_lines` → `FoldVisibleLine { line,
  placeholder, folded_range, hidden_count }`, `row_for_line`,
  `source_line_for_row`, `placeholder_at_line`.
- **Bracket matching (`navigation::brackets`).** Синтаксис ISA v1 использует
  только `[`/`]` (`POOL[idx]`, `[Rbase + off]`); `(`/`)`/`{`/`}` не входят в
  грамматику. `matching_bracket` (позиция bracket или `offset - 1`), вложенность,
  `None` для несбалансированных; скобки в `;`/`//` комментариях игнорируются
  через lexer. `bracket_at_offset`, `bracket_highlight_spans`,
  `bracket_pairs`, `unmatched_brackets`.
- **Line ops и comments (`navigation::power_tools`).** `duplicate_line`
  (строка/диапазон строк, перенос selection на копию), `duplicate_selection`
  (копия выделенного текста сразу после и выделение копии; caret → line),
  `move_lines_up`/`move_lines_down` (алиасы `move_selection_*`, сохранение
  selection/курсора, no-op на границах и пустой trailing-строке),
  `delete_current_line`; `toggle_line_comment` (`; ` после отступа, снятие
  `; `/`;`, если все eligible-строки закомментированы; пустые строки и `//`
  не трогаются; selection маппится). Все операции — одна undo-транзакция.
- **Auto-closing pairs (`navigation::power_tools`).** `AUTO_PAIRS` = только
  `[` `]`; `handle_auto_pair(source, selection, typed)` → `AutoPairResult
  { edits: Vec<TextEdit>, selection, skipped_over, wrapped_selection }`:
  вставка `[]` с курсором внутри, оборачивание selection, skip-over при вводе
  `]` перед `]`; `handle_auto_backspace` удаляет пустую пару; в комментариях
  возвращается `None`. Документ не мутируется — edits применяет вызывающий.

Ограничения VIT-131:

- Find — литеральный (без regex), без перекрытий; Unicode case folding
  посимвольный (`to_lowercase`), лимит матчей обрезает выдачу без флага
  `truncated`.
- `replace_all` сохраняет selection через buffer edit adjustment; если
  selection попал внутрь заменяемого span, она сворачивается к началу замены.
- Outline не показывает обычные инструкции (только genes/labels/`.word`/
  директивы); `cost` хранится сырой строкой Q16.16, без f32/f64.
- Folding comment-блоки считаются по префиксу `;`/`//` без учёта строк
  внутри многострочных конструкций (их в грамматике нет); вложенные диапазоны
  (comment внутри gene) поддерживаются, placeholder показывает счётчик
  скрытых строк диапазона. NONCODING-продолжений в синтаксисе нет.
- Bracket matching не знает о строках (строковых литералов в грамматике нет);
  скобки в комментариях игнорируются.
- Auto-pairs только data-level; desktop/UI применяют `TextEdit` к документу
  и выставляют `selection`; `skip-over` возвращает пустые edits.

## Текущие ограничения

- UI-попапы IntelliSense и live-диагностика/quick fixes в `vitagene-ui-editor`
  подключаются отдельными карточками (VIT-126 Done — вьюпорт; VIT-129 — в работе);
  миграция desktop-редактора — VIT-130/134.
- Completion: числовые литералы не перечисляются синтетическими числами; fuel-
  стоимость опкодов не входит в `InstructionDescriptor` (в detail — сигнатура и
  категория).
- Hover: стоимость опкодов в `u` зеркалирует дефолты `vitagene-genevm`;
  определения `CONST`/`POOL[idx]` и signature help для `GENE`/`WHEN` не входят.
- Formatter: невалидный исходник возвращает `InvalidSource` без изменений;
  комментарии сохраняются дословно (включая хвостовые пробелы внутри них).
- `SourceMap` верифицирует расширение псевдоинструкций по длинам генов
  скомпилированного `Genome`; при несовпадении mapping помечается
  `unverified` (reverse lookup возвращает `None`, без угадывания).
- Отдельный mapping `CONST`/`NONCODING` в слова/байты не вводился:
  `NONCODING` принимает `<hex>` или `PHN1 <field value>...` (VIT-85), а
  семантическая проверка PHN1-полей остаётся за ассемблером `vitagene-genome`.
- Графемы — dependency-free подмножество UAX #29; multi-cursor пока только
  модель `SelectionSet` (операции с primary selection).
- Desktop, `GenomeLabState`, `state_hash`, RNG, VGEN и ISA не изменяются;
  wire-команды/DTO и режимы песочницы не добавляются.

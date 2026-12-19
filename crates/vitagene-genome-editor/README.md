# vitagene-genome-editor

Headless-ядро редактора генома Vitagene: единый источник истины для
синтаксиса ассемблера, текстового буфера/выделения/истории, language service
(completion, hover, diagnostics, formatter) и document/edit API.

Решение и границы зафиксированы в
[ADR-0015](../../docs/adr/0015-genome-editor-core-crates.md); контракт
потребителей — в [`docs/13-debugger-contract.md`](../../docs/13-debugger-contract.md)
(§13.10 и §13.14), архитектурные границы — в
[`docs/02-architecture.md`](../../docs/02-architecture.md) (§2.5.1).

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
`crates/vitagene-genome` (`isa.rs`, `asm.rs`, `asm/parser.rs`,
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
- **Дальше:** live-диагностика/quick fixes (VIT-129), документы/файлы (VIT-130),
  навигация/Genome Explorer (VIT-131/132), интеграция в desktop (VIT-134).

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
guard, идемпотентность, Format on Save.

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
- Отдельный mapping `CONST`/`NONCODING` в слова/байты не вводился.
- Графемы — dependency-free подмножество UAX #29; multi-cursor пока только
  модель `SelectionSet` (операции с primary selection).
- Desktop, `GenomeLabState`, `state_hash`, RNG, VGEN и ISA не изменяются;
  wire-команды/DTO и режимы песочницы не добавляются.

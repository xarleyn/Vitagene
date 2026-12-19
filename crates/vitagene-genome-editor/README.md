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
| `language` (`completion`, `hover`, `diagnostics`, `formatter`) | Структурированные `Diagnostic` (маппинг `AsmError`/`ValidationReport`, structural Error vs runtime Warning), `validate_assembly`; completion/hover/formatter — заготовки под VIT-127/128/135 | VIT-124 Done (частично) |
| `document` | `EditorDocument`: revision/dirty/commit/rollback, привязка к `DraftId`/`DraftRevision`, stale guard валидации | VIT-125 Done |

Поведение desktop-редактора (`GenomeLabState`, `genome_lab_ui/editor.rs`) эти
крейты пока не заменяют — миграция выполняется в VIT-126+.

## Как будут развиваться карточки

- **VIT-124 (language service):** настоящие lexer/CST/parser с диапазонами,
  диагностики с маппингом `ValidationIssue`/`AsmError` на `SourceSpan`,
  completion/hover на `InstructionDescriptor`, форматтер канонического
  ассемблера. Тесты сверяют диагностики и сборку с `vitagene-genome` и
  `vitagene-genome-lab`.
- **VIT-125 (editing core):** операции вставки/удаления/замены, выделение,
  undo/redo, ревизии документа, отображение строка↔инструкция и связь с
  optimistic `DraftRevision` в `vitagene-genome-lab`.
- **VIT-126+:** GPUI-вьюпорт и IntelliSense в `vitagene-ui-editor`; затем
  миграция `GenomeLabState`/`genome_lab_ui/editor.rs` в editor core/UI-крейт
  с сохранением поведения мира, `SimBridge` и apply/sandbox.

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
perf smoke 4096 строк.

## Текущие ограничения

- Completion/hover/formatter ещё заготовки (VIT-127/128/135); вьюпорт и
  миграция desktop-редактора — VIT-126+.
- `SourceMap` верифицирует расширение псевдоинструкций по длинам генов
  скомпилированного `Genome`; при несовпадении mapping помечается
  `unverified` (reverse lookup возвращает `None`, без угадывания).
- Отдельный mapping `CONST`/`NONCODING` в слова/байты не вводился.
- Графемы — dependency-free подмножество UAX #29; multi-cursor пока только
  модель `SelectionSet` (операции с primary selection).
- Desktop, `GenomeLabState`, `state_hash`, RNG, VGEN и ISA не изменяются;
  wire-команды/DTO и режимы песочницы не добавляются.

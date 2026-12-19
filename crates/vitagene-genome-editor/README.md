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

## Модули (каркас VIT-123)

| Модуль | Назначение | Карточка наполнения |
| --- | --- | --- |
| `syntax` (`token`, `lexer`, `cst`, `parser`) | `SourceSpan`, `TokenKind`/`Token`, `Lexer`, `CstNode`/`Cst`, `Parser` | VIT-124 |
| `buffer` (`text`, `selection`, `history`) | `TextBuffer`, `Selection`, `EditHistory`/`TextChange` | VIT-125 |
| `language` (`completion`, `hover`, `diagnostics`, `formatter`) | `CompletionProvider`, `HoverProvider`, `Diagnostic::new`, `validate_assembly`, `Formatter` | VIT-124 |
| `document` | `EditorDocument` — источник + выделение; граница document/edit API | VIT-125 |

Сейчас это компилируемый scaffold: типы, конструкторы и минимальные рабочие
значения (пустые токены/CST/кандидаты, форма типа identity, диагностический
адаптер к `vitagene-genome-lab`). Публичные сигнатуры — заготовки для
последующих карточек; поведение desktop-редактора они пока не заменяют.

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

`tests/scaffold_smoke.rs` проверяет компиляцию каркаса, `EditorDocument`/
`TextBuffer`/`Selection`, форматтер-заглушку, пустые lexer/parser и
диагностический адаптер через `vitagene-genome-lab`.

## Ограничения VIT-123

- Реальной лексики/парсинга/CST, истории правок, completion/hover и
  форматирования пока нет — это следующие карточки.
- Desktop, `GenomeLabState`, `state_hash`, RNG, VGEN и ISA не изменяются.
- Новые wire-команды/DTO и режимы песочницы не добавляются.

# ADR-0015: Headless-ядро редактора генома и крейты редактора

- **Статус:** Accepted
- **Дата:** 2026-12-19
- **Карточка:** VIT-123
- **Связанные документы:** [02-architecture.md](../02-architecture.md),
  [13-debugger-contract.md](../13-debugger-contract.md),
  [06-interface-gpui.md](../06-interface-gpui.md),
  [isa-v1.md](../isa-v1.md),
  [ADR-0001](0001-gpui-as-visual-shell.md),
  [ADR-0003](0003-content-addressed-genomes-and-genevm.md),
  [ADR-0007](0007-isa-v1-kept-and-semantics.md),
  [ADR-0010](0010-distribution-ready-invariants.md)

## Контекст

Логика редактирования генома сейчас распределена между тремя местами:

- `vitagene-genome` (`crates/vitagene-genome/src/asm.rs`, `asm/parser.rs`,
  `asm/error.rs`, `descriptor.rs`) хранит ISA v1, парсер/ассемблер,
  дизассемблер и общие `InstructionDescriptor`, но не знает о текстовом
  буфере, выделении, истории правок и language service.
- `vitagene-genome-lab` (`draft.rs`, `validate.rs`, `compare.rs`,
  `sandbox.rs`) владеет детерминированным FSM черновика (`DraftId`,
  `DraftRevision`, `DraftState`, `ApplyGate`), структурной валидацией,
  сравнением и VM-only песочницей, но не является редактором текста.
- `apps/desktop/src/genome_lab/*` и `genome_lab_ui/editor.rs` содержат
  собственный редактируемый буфер, курсор, `line_map`, классификацию строк
  (`analyze_source`, `strip_comment`, `classify_line`) и плоский рендер
  строк. Часть логики дублирует разбор ассемблера (`strip_comment` уже есть
  в парсере `vitagene-genome`), а состояние редактирования смешано с
  GPUI-состоянием и `SimBridge`.

Из-за этого нет единого источника истины для синтаксиса/CST, текстового
буфера, выделения, истории, диагностик с диапазонами, completion/hover,
форматтера и document/edit API. Дальнейшие карточки (VIT-124 language
service, VIT-125 editing core, VIT-126+ UI/IntelliSense) не могут опираться
на стабильный headless-контракт и легко породят ещё несколько расходящихся
реализаций.

При этом сохраняются инварианты проекта: headless-ядро без GPUI/GPU, только
целочисленные/Q16.16 данные, детерминизм, отсутствие доступа к миру и
`state_hash`, а `apps/desktop` остаётся владельцем мира, `SimBridge` и
apply-процесса.

## Решение

### 1. Headless-крейт `vitagene-genome-editor`

Создаётся `crates/vitagene-genome-editor` (пакет `vitagene-genome-editor`) —
единственный источник истины для редакторской части Genome Lab:

- синтаксис ассемблера: токены/диапазоны, lexer, CST и parser boundary
  (`src/syntax/`);
- текстовый буфер, выделение и история правок (`src/buffer/`);
- language service: completion, hover, diagnostics, formatter
  (`src/language/`);
- document/edit API (`src/document.rs`) с привязкой к ревизиям черновика в
  последующих карточках.

Границы крейта:

- зависит только от публичных API `vitagene-genome` и
  `vitagene-genome-lab`; собственной таблицы opcode и второй реализации
  ассемблера не заводит;
- headless: без `gpui`, `gpui_platform`, UI-типов, GPU, файловой системы,
  сети, `unsafe`, `f32`/`f64`; только целочисленные и фиксированные
  значения;
- не читает и не мутирует мир, RNG, `state_hash`, очереди, планировщик,
  протокол и персистентность; правка черновика и диагностика не являются
  интервенцией;
- детерминирован: одинаковый вход даёт одинаковые токены, диагностики,
  правки и форматирование.

Публичные модули и заготовки фиксируются в VIT-123. Наполнение по карточкам:

- **VIT-124 (language service):** настоящие lexer/CST/parser с диапазонами,
  диагностики по `ValidationReport`/`AsmError`, completion/hover на основе
  `InstructionDescriptor`, форматтер; тесты эквивалентности с
  `vitagene_genome::assemble`/`disassemble` и
  `vitagene_genome_lab::validate_source`.
- **VIT-125 (editing core):** операции вставки/удаления/замены, multi-range
  выделение при необходимости, undo/redo, ревизии документа, отображение
  строка↔инструкция, интеграция с optimistic revision черновика
  `vitagene-genome-lab`.
- **VIT-126+:** UI-виджет, вьюпорт, попапы и IntelliSense; перенос
  `GenomeLabState`/`genome_lab_ui/editor.rs` на editor core.

### 2. Опциональный UI-крейт `vitagene-ui-editor`

Создаётся `crates/vitagene-ui-editor` (пакет `vitagene-ui-editor`) с префиксом
`vitagene-ui-*` из `AGENTS.md`:

- владеет только представлением: GPUI-виджет редактора, вьюпорт/раскладка,
  попапы, фокус и ввод;
- единственный библиотечный крейт (помимо `apps/desktop`), которому разрешены
  `gpui`/`gpui_platform`;
- зависит от `vitagene-genome-editor`; семантическое состояние (текст,
  выделение, диагностики, completion) берёт из ядра, а UI-локальными держит
  только геометрию, скролл и позиционирование попапов;
- не знает о мире, `SimBridge`, протоколе, apply/sandbox/compare.

В VIT-123 крейт содержит минимальный компилируемый Render-каркас; наполнение
— VIT-126+.

### 3. Ответственность `apps/desktop` и `vitagene-genome-lab`

- `apps/desktop` остаётся владельцем окна, `SimBridge`, мира, `GenomeLabState`,
  apply-процесса, compare и sandbox UI. Он потребляет `vitagene-genome-editor`
  (и в будущем `vitagene-ui-editor`), но не наоборот.
- `vitagene-genome-lab` сохраняет авторитетность `GenomeLab`/draft FSM,
  `ValidationReport`, `CompareReport` и `Sandbox`.
- Миграция состояния `GenomeLabState` и `genome_lab_ui/editor.rs` в editor
  core/UI-крейт выполняется в последующих карточках; VIT-123 не меняет
  поведение desktop, сцены, `state_hash`, RNG, VGEN и ISA.

### 4. Что НЕ переносится в editor core

- ISA v1, кодирование слов, `InstructionDescriptor` и
  ассемблер/дизассемблер как источник истины — остаются в
  `vitagene-genome`.
- Draft FSM, `ApplyGate`, `validate_*`, `compare`, `Sandbox` — остаются в
  `vitagene-genome-lab`.
- Мир, планировщик, протокол, персистентность, apply и sandbox UI — остаются
  в `apps/desktop` и соответствующих крейтах.
- Мутатор VGEN v2 (VIT-111) и формат VGEN — не затрагиваются.
- Новые wire-команды/DTO не вводятся; `docs/13-debugger-contract.md` лишь
  ссылается на границы крейтов.

### 5. Зависимости

| Крейт | Зависит от | Не зависит от |
| --- | --- | --- |
| `vitagene-genome` | `vitagene-core` | editor core, UI, мира |
| `vitagene-genome-lab` | `vitagene-genome`, `vitagene-genevm` | editor core, UI, мира |
| `vitagene-genome-editor` | `vitagene-genome`, `vitagene-genome-lab` | `gpui`, UI, GPU, ФС, сеть, scheduler, protocol, persistence |
| `vitagene-ui-editor` | `vitagene-genome-editor`, `gpui`, `gpui_platform` | мир, `SimBridge`, protocol, apply |
| `apps/desktop` | editor core, UI-крейты, protocol, scheduler | — |

Циклы запрещены: editor core не зависит от UI и desktop, UI-крейт не
зависит от мира.

## Обоснование

- **Один источник истины.** Синтаксис, буфер и language service перестают
  дублироваться между `vitagene-genome`, desktop и будущим UI.
- **Тестируемость без окна.** Headless-ядро можно проверять unit/
  property-тестами и использовать из CLI/будущих инструментов без GPUI.
- **Чёткая граница GPUI.** Правило `AGENTS.md` «gpui только в
  `apps/desktop` и `vitagene-ui-*`» позволяет строить переиспользуемый
  виджет, не протаскивая UI в ядро.
- **Безопасная миграция.** Текущий desktop-редактор продолжает работать до
  отдельных карточек миграции; поведение мира и `state_hash` не меняется.
- **Готовность к карточкам.** VIT-124/125/126+ получают стабильные крейты и
  модульные границы, а не переписывание с нуля в `apps/desktop`.

## Риски и митигация

- **Расхождение парсера редактора с `vitagene-genome`.** Митигация: CST/
  диагностики строятся поверх публичного API `vitagene-genome` и сверяются
  тестами с `assemble`/`disassemble`; дублирующий разбор не допускается.
- **Двойное состояние во время миграции.** Митигация: до завершения VIT-125+
  desktop остаётся источником истины для UI-сессии; перенос делается
  пошагово с parity-тестами.
- **Раздувание headless-крейта.** Митигация: в ядро попадает только
  редакторская логика; apply/sandbox/compare и мир не переносятся.
- **Нестабильность GPUI 0.3.** Митигация: GPUI изолирован в
  `vitagene-ui-editor`/`apps/desktop`, версия закреплена в workspace.
- **Смешение структурных ошибок и runtime-fault.** Митигация: diagnostics
  сохраняют разделение `ValidationSeverity::Error/Warning` и не выдумывают
  `FaultKind`.

## Рассмотренные альтернативы

| Альтернатива | Причина отказа |
| --- | --- |
| Оставить редактор в `apps/desktop` | Логика недоступна headless-тестам и будущим клиентам; смешивается с `SimBridge` и окном; дублирование сохраняется |
| Положить editor core в `vitagene-genome` | Смешивает неизменяемый геном/ISA с изменяемым текстовым буфером, CST и language service; размывает границу content-addressed генома |
| Положить editor core в `vitagene-genome-lab` | Лаборатория уже отвечает за draft FSM/compare/sandbox; language service и UI-ориентированный буфер расширят её ответственность и усложнят зависимости |
| Не выделять UI-крейт | Любой переиспользуемый виджет пришлось бы держать в `apps/desktop` или нарушить правило «gpui только в `apps/desktop`/`vitagene-ui-*`» |
| Взять готовый редакторный движок | Лишняя зависимость и объём, сложная интеграция с GPUI 0.3 и ISA-специфичными диагностиками/подсветкой |

## План миграции

1. **VIT-123 (этот ADR):** создать каркасы `vitagene-genome-editor` и
   `vitagene-ui-editor`, обновить `docs/02-architecture.md` и
   `docs/13-debugger-contract.md` аддитивно. Desktop не меняется.
2. **VIT-124:** реализовать language service в editor core (токены/CST/
   диагностики/completion/hover/formatter), покрыв тестами сопоставление с
   `vitagene-genome`/`vitagene-genome-lab`.
3. **VIT-125:** реализовать editing core (буфер, выделение, история,
   document/edit API, строка↔инструкция) и связать с ревизиями черновика.
4. **VIT-126+:** наполнить `vitagene-ui-editor` вьюпортом и попапами,
   перевести `GenomeLabState`/`genome_lab_ui/editor.rs` на editor core,
   удалить дублирующие `analyze_source`/`EditorLine` после parity-тестов.

## Последствия

Положительные:

- Появляется единый headless-контракт редактора и предсказуемая зона для
  VIT-124/125/126+.
- Ядро остаётся детерминированным, без UI/GPU/ФС/сети и без влияния на мир.
- GPUI-код изолирован в `vitagene-ui-editor` и `apps/desktop`.

Отрицательные и ограничения:

- В VIT-123 крейты — компилируемый каркас, а не полноценный редактор;
  поведение существующего desktop-редактора пока не меняется.
- До завершения миграции часть логики временно остаётся в desktop; это
  осознанный компромисс, чтобы не менять поведение в каркасной карточке.
- Требуется поддерживать синхронность публичных типов editor core с
  изменениями `vitagene-genome`/`vitagene-genome-lab` (добавление полей в
  будущих карточках — через явные API).

# vitagene-ui-editor

GPUI-слой представления редактора генома Vitagene: вьюпорт/раскладка, попапы
IntelliSense, фокус и ввод. Семантическое состояние (текст, синтаксис,
диагностики, completion) берёт из headless-ядра
[`vitagene-genome-editor`](../vitagene-genome-editor/README.md).

Решение и границы —
[ADR-0015](../../docs/adr/0015-genome-editor-core-crates.md); общий контракт —
[`docs/13-debugger-contract.md`](../../docs/13-debugger-contract.md) §13.14 и
[`docs/02-architecture.md`](../../docs/02-architecture.md) §2.5.1.

## Границы

- Префикс `vitagene-ui-*` разрешает `gpui`/`gpui_platform` по `AGENTS.md`;
  это единственный библиотечный крейт с GPUI помимо `apps/desktop`.
- Зависит от `vitagene-genome-editor`; не знает о мире, `SimBridge`,
  протоколе, apply, sandbox и compare.
- UI-локальными остаются только геометрия, скролл, раскладка и
  позиционирование попапов; семантическими данными владеет editor core.
- Редактор не управляет миром напрямую: любые будущие изменения черновика
  идут через editor core и существующий apply-workflow `apps/desktop`.
- Код, имена и комментарии — на английском, документация — на русском.

## Текущее состояние (VIT-123)

Компилируемый каркас: `EditorViewShell` с `gpui::Render`, хранящий
опциональный `EditorDocument` и рендерящий его исходный текст. Реального
вьюпорта, ввода, выделения, скролла и IntelliSense-попапов пока нет — это
карточки VIT-126+.

План наполнения:

1. VIT-124/125 наполняют headless-ядро (language service и editing core).
2. VIT-126+ добавляет `EditorViewShell`/вьюпорт, попапы completion/hover,
   отображение диагностик и фокуса.
3. Миграция `GenomeLabState` и `apps/desktop/src/genome_lab_ui/editor.rs` на
   editor core и этот крейт выполняется отдельными карточками с parity-
   тестами; VIT-123 поведение desktop не меняет.

## Проверка

```sh
cargo fmt -p vitagene-ui-editor -- --check
cargo check -p vitagene-ui-editor
cargo clippy -p vitagene-ui-editor --all-targets -- -D warnings
```

Замечание: сборка GPUI на Windows требует MSVC Build Tools и Windows SDK;
debug-проверка обходится без `fxc.exe` (см. корневой `AGENTS.md`).

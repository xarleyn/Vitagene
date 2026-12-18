# vitagene-desktop

Десктопная визуальная оболочка Vitagene на **GPUI 0.3** (`gpui` + `gpui_platform`).

- Единственное место в workspace, где разрешены зависимости от `gpui` и `gpui_platform`.
- Отвечает за окно, раскладку, панели, инспектор, Genome Debugger и `WorldViewport`.
- Не владеет состоянием симуляции: получает неизменяемые снапшоты от sim-потока через
  `SimBridge` и отправляет команды через `vitagene-protocol`.
- На этапе 0 это статическая лабораторная оболочка (тёмная тема, зоны вьюпорта,
  инспектора и таймлайна) без подключённой симуляции.

Спецификация: [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md),
решение: [`ADR-0001`](../../docs/adr/0001-gpui-as-visual-shell.md).

Запуск после сборки:

```sh
cargo run -p vitagene-desktop
```

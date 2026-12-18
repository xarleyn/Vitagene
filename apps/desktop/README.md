# vitagene-desktop

Десктопная визуальная оболочка Vitagene на **GPUI 0.3** (`gpui` + `gpui_platform`).

- Единственное место в workspace, где разрешены зависимости от `gpui` и `gpui_platform`.
- Отвечает за окно, раскладку, панели, инспектор, Genome Debugger и `WorldViewport`.
- Не владеет состоянием симуляции: получает неизменяемые снапшоты от sim-потока через
  `SimBridge` и отправляет команды через `vitagene-protocol`.
- На этапе 3 оболочка показывает интерактивный `WorldViewport` (`custom Element`)
  с **синтетическим демо-миром** (2.5K/5K/10K дрейфующих клеток, связи, LOD,
  свечение из атласа `vitagene-render`); ядро симуляции ещё не подключено, и
  все панели явно помечены «SYNTHETIC DEMO · SIM CORE NOT CONNECTED YET».
- Управление: перетаскивание ЛКМ — панорама, колесо — зум к курсору, клик —
  выбор клетки (инспектор), `Space` — пауза/продолжить, `F` — вписать мир,
  `Esc` — снять выделение. В паузе анимационный цикл не запрашивает кадры.

Спецификация: [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md),
решение: [`ADR-0001`](../../docs/adr/0001-gpui-as-visual-shell.md).

Запуск после сборки:

```sh
cargo run -p vitagene-desktop
```

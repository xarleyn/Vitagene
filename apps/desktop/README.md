# vitagene-desktop

Десктопная визуальная оболочка Vitagene на **GPUI 0.3** (`gpui` + `gpui_platform`).

- Единственное место в workspace, где разрешены зависимости от `gpui` и `gpui_platform`.
- Отвечает за окно, раскладку, панели, инспектор, Genome Debugger и `WorldViewport`.
- Не владеет состоянием симуляции и не импортирует внутренности мира/клеток/VM: только
  DTO `vitagene_protocol::sim` и `vitagene_render::ViewFrame`.
- Мир приходит через **SimBridge** (`src/sim_bridge.rs`): рабочий поток владеет
  `FrameSource`, UI отправляет типизированные команды через ограниченную очередь
  `std::sync::mpsc::sync_channel`, а кадры забирает из слота последнего полного
  `SimFrameV1` (`Arc`). Непрочитанные кадры коалесцируются, разрывы считаются и
  показываются как `FrameGap`.
- **Сейчас подключён только синтетический backend** `DemoFrameBackend`
  (`src/demo_world.rs`): он генерирует детерминированные `SimFrameV1` (Full) с
  протокольным конвертом (`frame_id`, `world_id`, `branch_id`, `world_epoch`,
  `revision`, `tick`, `summary`, сортированные `cells`/`bonds`) из 2.5K/5K/10K
  дрейфующих клеток. `vitagene-scheduler` ещё не подключён; все панели явно
  помечены `SYNTHETIC DEMO · SIMBRIDGE PROTOCOL · CORE NOT CONNECTED YET`.
  Заготовка `SchedulerBackend::connect()` честно возвращает `NotFound` и не
  подделывает кадры; шов для будущего адаптера — `SimBridge::spawn(Box<dyn FrameSource>, config)`.

## Конвейер кадра

1. `DemoFrameBackend` (за рабочим потоком `SimBridge`) выдаёт `SimFrameV1` Full
   со скоростью ~30 Гц при `Running`; `Play`/`Pause`/`Step(count)`/`SetSpeed(num/den)`
   и `RequestKeyframe` типизированы DTO протокола.
2. Работник проверяет кадр (`SimFrameV1::validate`, `world_id`/`branch_id`/
   `world_epoch`, монотонность `frame_id`/`revision`/`tick`), отбрасывает
   устаревшие/невалидные кадры с явным уведомлением и запросом keyframe,
   кладёт последний валидный кадр в слот и ведёт счётчики `FrameGap`/коалесинга.
3. UI на `on_next_frame` забирает последний кадр, конвертирует его в
   `WorldSnapshot` (`RenderCell`/`RenderBond`), хранит предыдущий/текущий кадры
   и `alpha`; `vitagene-render` строит `ViewFrame` (камера, LOD Near/Mid/Far,
   picking-индекс, интерполяция позиции/радиуса/энергии, fade-in новых клеток,
   удаление пропавших).
4. `alpha` принудительно сбрасывается в `1.0` на паузе, шаге, смене выделения,
   смене epoch/ветки, `FrameGap` и ресинхронизации. В паузе анимационный цикл не
   запрашивает кадры (перерисовка только по вводу/команде).

## Выделение и инспектор

- Выделение — контекстная `SelectionRef { world_id, branch_id, world_epoch, tick,
  revision, cell_id }` плюс снимок клетки из кадра, в котором сделан выбор.
  При смене epoch/ветки/мира выбор сбрасывается; при расхождении tick/revision
  инспектор показывает данные снимка и помечает их `STALE SNAPSHOT`; если
  клетки нет в текущем кадре — `DEAD / NOT IN CURRENT FRAME`. Кольцо выделения
  следует за выбранным `cell_id` в текущем `ViewFrame`.
- Inspector MVP по `FrameCellV1`: id, kind, позиция (decimal + raw), радиус,
  энергия в `E`/`u`/raw (`1u = 256 raw`, `1E = 65536 raw`), скорость (Q16.16,
  decimal + raw), `visual_flags`, `phenotype_color_index`, `render_id`, число
  связей в снимке, LOD/видимость. Недоступные в v1 поля (Genome/GeneVM, VM/трасса,
  Sensors/Resources, Organism) показаны как `Unavailable` с причиной, а не нулями.
- Picking — CPU-индекс `ViewFrame` (`frame.pick`, детерминированный tie-break:
  ближайшая клетка, затем меньший id).

## Управление

- **ЛКМ клик** — выбрать клетку (клик по пустому месту — снять выбор);
  **Ctrl+ЛКМ по выбранной клетке** — снять выбор (multi-select/Shift-добавление —
  будущее, пока одно выделение).
- **Перетаскивание СКМ** или **Space+drag (ЛКМ)** — панорама. Короткое нажатие
  Space (без перетаскивания) переключает Play/Pause; во время Space+drag
  переключение подавляется. Клавиши обрабатываются только при фокусе корневого
  окна лаборатории (будущий текстовый ввод/редактор генома не перехватывается).
- **Колесо** — zoom к курсору; **Ctrl+колесо** — точный (fine) zoom; pinch сохранён.
- **F** — центрировать/сфокусировать выбранную клетку (если есть выделение).
- **Home** — вписать всё содержимое текущего кадра; **0** — сбросить zoom к 1×;
  **Esc** — снять выделение; **стрелки** — панорама (Shift — быстрее).
- Таймлайн: **Play/Pause [Space]**, **Step +1** (только в паузе), пресеты
  скорости `1/8× … 32×` (`SetSpeed`, меняет только планирование реального
  времени).
- График таймлайна — UI-заглушка по `SimFrameV1.summary` (cells/bonds/field
  tiles) без analytics-запроса; при `FrameGap`/устаревшем кадре показывается
  баннер с кнопкой `RESYNC KEYFRAME`.

## Статусная строка

Показывает источник, состояние (`Paused/Running/Stepping/Restoring/Error` +
pending `STARTING…/PAUSING…`), рациональную скорость, тик, `frame_id`, целевые
30 Гц, UI FPS, счётчики `GAPS`/`COALESCED`/`STALE`/`FRAMES`, cells/visible/bonds,
LOD Near/Mid/Far и CPU-время вьюпорта. В консоль каждые 90 кадров пишется
строка `[vitagene-desktop] simbridge ...` с метриками.

## Ограничения текущего этапа

- `vitagene-scheduler` и реальный sim-поток не подключены; backend синтетический.
- Нет полей (field tiles) в отрисовке; `GetCell`/`GetGenome`/`GetCellVm`/
  трассировка/отладчик/редактор генома не подключены — соответствующие поля
  помечены `Unavailable`.
- Multi-select и Shift+drag рамка не реализованы; выбор одиночный.
- Поля `FrameCellV1` (`x/y/vx/vy/radius/energy_q16_16`) трактуются как Q16.16
  мировые единицы / Q16.16 нормализованная энергия кадра; для реального
  scheduler-адаптера единицы нужно сверить с контрактом ядра.

Спецификация: [`docs/06-interface-gpui.md`](../../docs/06-interface-gpui.md),
решение: [`ADR-0001`](../../docs/adr/0001-gpui-as-visual-shell.md).

Запуск после сборки:

```sh
cargo run -p vitagene-desktop
```

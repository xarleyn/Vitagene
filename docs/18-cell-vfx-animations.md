# 18. Событийные анимации клеточных взаимодействий (VFX v1)

Нормативная основа — [ADR-0025](adr/0025-event-driven-cell-vfx.md). Документ
фиксирует визуальный язык, тайминги, источники данных, ограничения и этапы
реализации анимаций атаки, урона, смерти, передачи вещества и сигналов по
связям. Базовые принципы визуальной кодировки —
[research/visual-encoding.md](research/visual-encoding.md) и
[06-interface-gpui.md](06-interface-gpui.md).

## 1. Инварианты

- **Presentation only.** Анимации не меняют мир, не влияют на `state_hash`,
  simulation RNG, checkpoint, `.vgo`/`.vgs`, replay digest и не требуют
  детерминированного таймера ОС. Визуальный шум/осколки — детерминированный
  визуальный хеш от `(palette_version, event identity)`.
- **Event-driven.** Эффект запускается только по событию ядра или
  подтверждённой дельте committed state. Нет события/данных — нет эффекта
  (допустимы `Unavailable`/запись в логе/статичный маркер).
- **Честность механики.** `TRANSFER` передаёт по связи `N/F/B/M/D/X`.
  В профиле 11 отдельно передаётся доступная энергия `E`. Топливо `F`
  сохраняет собственную форму. `DIGEST` забирает `B`/`M`/энергию контактом.
  Нейронный `EMIT`/`RECEIVE` — дискретные импульсы, отдельные от потока массы;
  broadcast-`EMIT` в поле — ещё один отдельный канал.
- **Форма и текст первичнее цвета.** Каждое событие имеет форму/глиф/паттерн,
  подпись в легенде/инспекторе и запись в списке событий. Не перекрашивать
  клетку целиком в цвет события; не использовать цвет выделения для VFX.
- **Доступность.** Reduced motion убирает движение, fade и пульсации, оставляя
  статичные маркеры/глифы и текст. Без частых вспышек: не более ~3 вспышек/с
  на одну клетку и без полноэкранных вспышек.
- **Время.** Реальная задержка (`due_tick` нейронного импульса) привязана к
  тикам симуляции. Мгновенные события одного тика показываются как короткий
  UI-послесвет и не заявляют физическую скорость/латентность.

## 2. Что реально умеют клетки: таблица событий

| Механика | Где в ядре | Что важно для анимации |
| --- | --- | --- |
| `PUNCTURE` | `handle_contact` (`digest=false`) | Контактный урон через стенку, без пигментов; цели может пробить мембрану/набрать предел повреждений |
| `DIGEST` | `handle_contact` (`digest=true`) | Контактный урон через стенку и `cool`-пигмент + перенос `biomass_raw`/`membrane_raw`/`energy_received_raw` в атакующего |
| Токсин | `handle_excrete_toxin`, `CapturedToxinDamage` | Урон из локального поля `Toxins`; есть `requested/applied/mitigated_raw` |
| Фото/термо | damage chain / периодические фазы | Повреждают клетку без контактной пары; для анимации нужен capture вида урона и разбивки защиты |
| `REPAIR` / `REINFORCE` | `handle_repair`, `handle_reinforce` | Восстановление/временная защита; опциональный обратный/защитный эффект |
| `TRANSFER` | `record_transfer` | По связи с соседом, `substance` = `N/F/B/M/D/X/E`, `amount_raw` содержит доставленную порцию |
| Нейронный `EMIT` | `handle_transmission_emit` | Импульс в каждый инцидентный bond: `source`, `target`, `bond_id`, `due_tick`, `amplitude_raw` (знак = возбуждение/торможение) |
| `RECEIVE`/порог/пластичность | `process_junction` | `CapturedTransmissionFire`, `CapturedTransmissionPlasticity` с `bond_id`, порогом/весами |
| Broadcast-`EMIT` | `handle_emit` | Пишет в поле сигналов, не в bond; отдельное расходящееся кольцо, если событие передано |
| Смерть | `CapturedDeath` (`DeathCause`) | 7 причин; клетка исчезает из следующего кадра, нужен ghost последнего кадра |

## 3. Контракт эфемерных VFX-событий

События публикуются в наблюдательном потоке `SimEventBatchV1` (ADR-0025) с
отдельной версией схемы payload; они не персистятся и не входят в аудит.
Событие идентифицируется `(world_id, world_epoch, branch_id, tick, sequence)`.

### 3.1. Новые типы (аддитивно, коды постоянные)

| EventType | Payload | Поля |
| --- | --- | --- |
| `CellAttack` (0x200C) | `CellAttackEventV1` | `source_cell`, `target_cell`, `attack_kind` (`Puncture=1`/`Digest=2`), `damage_applied_raw`, `damage_mitigated_raw`, `energy_received_raw`, `biomass_raw`, `membrane_raw`, `ruptured: bool` |
| `CellDamage` (0x200D) | `CellDamageEventV1` | `target_cell`, `damage_kind` (`Contact=1`, `Toxin=2`, `Photo=3`, `Thermal=4`, `Other=5`), `requested_raw`, `envelope_mitigated_raw`, `pigment_mitigated_raw`, `reinforcement_mitigated_raw`, `applied_raw` |
| `CellTransfer` (0x200E) | `CellTransferEventV1` | `source_cell`, `target_cell`, `bond_id: Option<u64>`, `substance: u8` (0–5 в версии 3, 6 в версии 4), `amount_raw: u64` |
| `TransmissionImpulse` (0x200F) | `TransmissionImpulseEventV1` | `source_cell`, `target_cell`, `bond_id`, `due_tick`, `amplitude_raw` (i64) |
| `TransmissionFire` (0x2010) | `TransmissionFireEventV1` | `cell_id`, `bond_id`, `potential_before_raw`, `threshold_raw`, `potential_after_raw` |
| `TransmissionPlasticity` (0x2011) | `TransmissionPlasticityEventV1` | `cell_id`, `bond_id`, `old_weight_raw`, `new_weight_raw`, `strengthened: bool`, `energy_spent_raw` |
| `SignalEmit` (0x2012) | `SignalEmitEventV1` | `cell_id`, `channel: u8`, `strength_raw: i32` (`EMIT` в поле, не neural bond) |

- `CellDied` (уже есть в v1) должен эмититься хостом с `cause_code`,
  соответствующим `DeathCause`, и `returned_matter_raw`/`age_ticks`; для
  ghost-позы UI использует последний отрисованный кадр (если его нет —
  только лог, без burst).
- Для `CellAttack` с `Digest` поля `energy_received_raw`/`biomass_raw`/
  `membrane_raw` — фактические перенесённые величины после резервов/ёмкостей;
  они же управляют обратным потоком пакетов.
- `CellDamage` с `damage_kind=Contact` не дублирует `CellAttack`: при наличии
  `CellAttack` UI берёт контактный урон из него; `CellDamage` покрывает
  неконтактные источники. Если оба пришли — коалесцировать по
  `(target, tick, kind)`.
- `SignalEmit` опционален для первой волны, если UI ещё не рисует поле
  сигналов; контракт поля фиксирован заранее.
- `CellTransfer.bond_id` может быть `None` только для деградированного
  клиента/восстановленного события; UI рисует поток по паре клеток, если
  текущий кадр содержит обе, иначе пропускает эффект (без выдуманной линии).

### 3.2. Лимиты и потери

- Лимит событий в батче — существующий `SIM_MAX_EVENT_BATCH`; при переполнении
  кольца capture события отбрасываются с явным счётчиком/событием потери
  (`TraceDropped`-семантика), а UI сбрасывает незавершённые эффекты на этом
  разрыве.
- Одно событие на факт: `TRANSFER` пишет один `CellTransfer`; `DIGEST` —
  один `CellAttack`; `TRANSFER` и `EMIT` не смешиваются.
- Визуальная коалесценция выполняется в render/UI и не меняет поток событий.

## 4. Визуальная спецификация

Финальные значения v1 зафиксированы константами `FX_*_MS` в
`crates/vitagene-render/src/fx.rs` (см. сводную таблицу §4.6); easing —
`ease-out` для расширения/полёта, `ease-in` для сжатия/растворения,
`ease-in-out` для тихого сжатия смерти, `linear` для импульса с реальной
задержкой.

### 4.1. Атака и удар

| Событие | Геометрия | Тайминг | Не-цветовой дубль |
| --- | --- | --- | --- |
| `PUNCTURE` | Тонкий клин/шип от обода атакующего к ободу цели по кратчайшему контактному вектору (учитывая toroidal wrap) + наконечник; у цели — кольцо удара и 3–4 короткие радиальные насечки со стороны контакта | Шип 70–90 мс, ударное кольцо 180–220 мс, fade до 260 мс | Острый клин + глиф `✦` + подпись `PUNCTURE`; лог/инспектор |
| `DIGEST` | Двойной/более широкий клин; у цели то же кольцо; от цели к атакующему идут 1–3 пакета `B`/`M`/`F` (только для ненулевых `biomass_raw`/`membrane_raw`/`energy_received_raw`) | Попадание 180–220 мс; пакеты стартуют через ~60 мс, идут 220–300 мс | Двойной контур + шевроны `цель → атакующий` + глифы `B/M/F` |
| `ruptured=true` | Ударное кольцо переходит в разрыв мембраны (см. 4.3), без отдельного второго burst | 350–450 мс | `×`/причина в логе |

- Атака без контакта/совместимости в ядре не создаёт `CellAttack` и не
  анимируется как удар; при необходимости — запись причины в логе.
- Один `CellAttack` с несколькими целями (если появится в будущем) — отдельные
  события по паре; текущий контактный удар — одна пара.

### 4.2. Получение урона

Двухслойная схема отражает цепочку защиты:

1. **Поглощение (`mitigated`)**: если суммарный `mitigated > 0`, на ободе цели
   появляется короткая внешняя дуга/сегмент (толщина/длина — по доле
   `mitigated`), которая гаснет за 150–200 мс. Это стенка/пигменты/
   `REINFORCE`, а не урон клетке.
2. **Прошедший урон (`applied`)**: если `applied > 0`, на мембране/внутри
   вспыхивает дуга или крест-насечка; интенсивность — 3 ступени по
   `applied_raw` (лёгкий/заметный/критический). Клетка не перекрашивается
   целиком. Длительность 160–220 мс, fade до 280 мс.

Различение источников формой и глифом:

| `damage_kind` | Дополнительная форма | Глиф/подпись |
| --- | --- | --- |
| `Toxin` | 2–3 маленькие «капли»/штриха, сходящиеся к мембране, или пунктирное кольцо | `☠`/`×` + `Toxin`; в инспекторе `requested/mitigated/applied` |
| `Photo` | Короткие радиальные лучи-насечки на мембране | `☀` + `Photo` |
| `Thermal` | Короткая волна/дуга по ободу | `≈`/`△` + `Thermal` |
| `Other`/`Environmental` | Нейтральное кольцо/крест | `?`/`×` + причина из события |

`REPAIR` (если добавлен в поток): обратная спокойная дуга/«сшивание» inward-
штрихами, 200–300 мс; не использовать цвет/форму урона. `REINFORCE`
(опционально): короткая защитная скоба/сегмент внешнего кольца, 200 мс.

### 4.3. Смерть

Ghost-запись создаётся из последнего отрисованного кадра клетки (позиция,
радиус, цвет/фенотип, форма) и причины `CellDied`; UI не считает ghost живой
клеткой (picking/follow/selection живых клеток не меняются). После анимации
ghost удаляется, кроме выбранной клетки.

| Причина | Анимация | Тайминг |
| --- | --- | --- |
| `MembraneRuptured` | 4–6 дуг/осколков расходятся по детерминированным направлениям; внешнее кольцо расширяется и гаснет; без screen shake | 350–450 мс ease-out |
| `DamageLimitExceeded`, `ToxinDamage` | Мембрана/кольцо сжимается и растворяется; внутри гаснет `×`/крест; для `ToxinDamage` допустимы 2–3 коротких штриха-«испарения» | 300–400 мс ease-in |
| `MaintenanceUnpaid`, `BiomassCollapsed` | Тихое сжатие радиуса/кольца и fade, без разлёта осколков | 350–450 мс ease-in-out |
| `Environmental`, `UserCommand` | Нейтральное dashed-кольцо + `×`/глиф причины и fade | 250–350 мс |

- **Выбранная клетка:** после burst (или сразу при reduced motion/паузе)
  остаётся статичное dashed-кольцо + `×` на последнем месте и подпись
  `DEAD / NOT IN CURRENT FRAME` + причина, пока пользователь не выберет
  другую клетку/не закроет контекст.
- **Невыбранные:** короткий burst/fade и удаление; при `Far` LOD — только
  короткое кольцо/точка.
- В логе/таймлайне: `CellDied { cell_id, cause, tick, age_ticks,
  returned_matter_raw }`; причина не кодируется только цветом.

### 4.4. `TRANSFER` по связи

В [профиле 11](adr/0053-circulation.md) прямая передача энергии `E`
показана жёлтой молнией `#FFF641`. Вблизи одновременные потоки разного
состава или направления разнесены поперёк связи. Одиночный поток идёт
по центру. У энергии единица поля `amount_raw` равна 1/256 u.

- Базовая линия `FrameBondV1` неподвижна; поток рисуется только поверх
  существующей связи/пары клеток и только при наличии `CellTransfer`.
- На торе связь идёт кратчайшим путём. На каждой пересечённой границе
  подсветка прерывается и продолжается с противоположного края. Даже если
  получились три отрезка, пакет проходит их за одно время полёта. Это правило
  действует и для пары без номера связи. Добыча при `DIGEST` возвращается
  через те же края, что и контакт.
- Вблизи камера может показывать только один край тора. Для видимых связей
  кадр сохраняет координаты второго конца за экраном. Это позволяет показать
  уход и прибытие пакета или импульса. Выбрать скрытую клетку при этом
  нельзя. Если в событии нет номера связи, по-прежнему нужны обе видимые клетки.
- 1–3 пакета/шеврона движутся от `source_cell` к `target_cell`; направление
  всегда геометрическое (наконечник/шеврон), не только цвет/градиент.
- Вещество кодируется формой+глифом (цвет вторичен):
  - `N` — точки/ромб, `F` — зигзаг/огонёк (энергоноситель), `B` — квадрат,
    `M` — дуга/кольцо, `D` — гранула, `X` — крест/треугольник.
- Интенсивность/число пакетов — по `amount_raw` в явных ступенях (например,
  1/2/3); точное значение raw и единицы — в инспекторе/тултипе. Скорость
  пакета — фиксированная UI-подсказка, не физическая латентность.
- Прибытие — короткая точка/кольцо у реципиента (150–200 мс), после чего
  поток исчезает. Длительность пакета 220–320 мс.
- Коалесценция: несколько `CellTransfer` с одинаковыми
  `(bond_id, substance, direction)` в пределах ~100 мс/тика суммируются в один
  поток с суммарным `amount_raw`; лимит активных потоков — см. §6.
- На обычном/отдалённом зуме поток рисуется **чисто стрелками/пакетами без
  текстовых подписей**; подписи/глифы веществ и точные raw/units появляются
  только при близком зуме (см. §5–6, `FX_LABEL_MIN_SCREEN_RADIUS_PX`).
- `DIGEST` использует обратный поток `цель → атакующий` с «добычной»
  формой/цветом и глифами `B/M/F`; это не `TRANSFER` и не требует bond.

### 4.5. Сигналы по связи

- Импульс пересекает границы тора по той же траектории, что и сама связь.
  При расстоянии ровно в половину периода обратный импульс проходит по
  уже нарисованной дуге в обратном направлении. В мире со стенами путь прямой.

- `TransmissionImpulse`: один дискретный импульс-точка/кольцо движется от
  `source_cell` к `target_cell` по `bond_id`; прогресс привязан к
  `(tick, due_tick)` симуляции: на паузе импульс замирает, при изменении
  скорости движется с реальным тиком. Если `due_tick` уже прошёл к моменту
  доставки — показать короткий маркер у цели без выдуманного пути.
- Знак `amplitude_raw`: возбуждение — заполненный шеврон/`+`; торможение —
  полый/`−`. Это отдельный канал от `N/F/B/M/D/X`.
- `TransmissionFire`: короткое кольцо/вспышка у `cell_id` (150–220 мс) +
  `+`/`−`; порог/потенциал — в инспекторе.
- `TransmissionPlasticity`: маленький глиф `↑`/`↓` у середины bond и
  обновление подписи веса/толщины в инспекторе; без постоянной пульсации.
- `SignalEmit` (broadcast): расходящееся кольцо/волна от эмиттера в поле
  сигналов, 300–450 мс; не рисуется как bond-поток. Как и `TRANSFER`,
  визуализируется чистыми кольцами/стрелками без текстовых подписей на
  обычном зуме; подписи/полярность `+`/`−` текстом — только при близком зуме
  (геометрия filled/hollow различает полярность всегда).
- Сигнал и поток массы не смешиваются: импульс — один дискретный маркер,
  поток — серия направленных шевронов/пакетов с формой вещества.

### 4.6. Финальные длительности, easing, палитра и глифы v1

Сводка действующих констант (`FX_PALETTE_VERSION = 1`,
`FX_DEFAULT_ACTIVE_BUDGET = 384`, `FX_MAX_FLASHES_PER_CELL_PER_SECOND = 3`):

| Эффект | Длительность (UI мс) | Easing |
| --- | --- | --- |
| `PUNCTURE` | шип 80, кольцо 200, общий fade до 260 | `ease-out` |
| `DIGEST` | удар 260–320 (пакеты стартуют через 60, летят 260) | `ease-out` |
| `CellAttack.ruptured` | не меньше 400 | `ease-out` |
| Урон: mitigated / applied / fade | 180 / 200 / 280 | `ease-out` |
| Смерть: rupture / damage-limit+toxin / starvation+biomass / environmental+user | 400 / 350 / 400 / 300 | `ease-out` / `ease-in` / `ease-in-out` / `ease-out` |
| `TRANSFER` пакет + прибытие | 280 + 180 = 460 | `ease-out` |
| `TransmissionImpulse` late/arrival маркер | 180 | `linear` (tick-bound) |
| `TransmissionFire` | 180 | `ease-out` |
| `TransmissionPlasticity` | 350 (hold 75%, затем fade) | `ease-out` |
| `SignalEmit` | 380 | `ease-out` |

Палитра v1 (`FxPalette::v1()`, версия входит в `fx_visual_hash`): attack
`#FF7A59`, digest `#FFB347`, damage contact `#FF7A59`, toxin `#9BE564`, photo
`#FFE066`, thermal `#FF9F43`, other `#B8C7D9`, mitigated `#6FA8FF`, death /
ghost `#C7D2DE`, signal excite `#4DE8FF`, inhibit `#FF5CD6`, emit `#9AF3FF`,
plasticity up `#2AE6B4`, down `#FF9F43`; transfer `N/F/B/M/D/X` —
`#4DE8FF/#FF9F43/#2AE6B4/#FF5CD6/#FFE08A/#B39DFF`. Все цвета палитры проходят
WCAG AA-контраст ≥ 4.5:1 на тёмном фоне вьюпорта `#0B0F14`
(`tests/fx_accessibility.rs`), но цвет вторичен — форма/глиф/подпись заданы
для каждого вида.

Не-цветовые глифы и формы v1:

| Вид | Глиф / подпись / форма |
| --- | --- |
| Атака | `PUNCTURE`: `✦` + острый клин; `DIGEST`: `◈` + двойной контур и обратные пакеты `B/M/F` |
| Урон | Contact `✦` крест, Toxin `☠` капли + dashed-дуга, Photo `☀` 6 лучей, Thermal `≈` волна, Other `?` нейтральное кольцо/крест |
| Смерть | MembraneRuptured `✸`, DamageLimitExceeded `×`, ToxinDamage `☠`, MaintenanceUnpaid `↓`, BiomassCollapsed `▽`, Environmental `?`, UserCommand `×`; выбранный ghost — `DEAD / NOT IN CURRENT FRAME` + причина |
| `TRANSFER` | `N` ромб/diamond, `F` зигзаг/zigzag (`F (fuel)`), `B` квадрат/square (`B (biomass)`), `M` дуга/arc (`M (membrane)`), `D` гранула/granule, `X` крест/cross |
| Сигналы | Impulse/Fire: `+` заполненный (excite) / `−` полый (inhibit) / `•` neutral; Plasticity: `↑`/`↓`; SignalEmit: `((•))` (кольца поля, не bond-поток) |

Каждый `FxInstance` несёт `glyph`, `label`, `short_description` и `aria_text`;
глифы и направления сохраняются в reduced motion и на Mid LOD (на Far
остаются только короткие кольца смерти/выбранного ghost либо запись в логе).

## 5. Время, пауза, разрывы и reduced motion

- **Источник времени:** `tick`/`due_tick`/`frame.tick` и UI-время кадров.
  Мгновенные burst-эффекты используют фиксированную UI-длительность; реальные
  задержки (`due_tick`) — тиковое время.
- **Скорость анимации следует скорости симуляции.** `VfxPlayer` масштабирует
  эффективное UI-время на отношение `speed_numerator / speed_denominator` из
  `BridgeStatus`: при `0.5×` все afterglow/fade-эффекты замедляются вдвое, при
  `2×` — ускоряются вдвое; `SetSpeed` меняет только wall-clock pacing, не
  влияет на тики/RNG/`state_hash`. `TransmissionImpulse` с `due_tick` уже
  привязан к тикам симуляции и замедляется/ускоряется естественно. Пауза
  замораживает эффективное время, а первый кадр после возобновления не
  списывает длительность паузы в анимацию.
- **Пауза:** transient-эффекты не проигрываются как живые: они замораживаются
  или схлопываются в статичный маркер; ghost выбранной клетки/лог доступны.
- **Replay/исторический просмотр:** без live-анимаций; только статичные
  маркеры и события, если не включён явный playback.
- **`FrameGap`/потеря событий/restore/fork/смена epoch/branch:** очистить
  активные эффекты, не склеивать через разрыв; показать существующий
  gap/resync баннер; после restore/fork не повторять старые события.
- **Reduced motion:** отключает движение, fade и пульсации; вместо них —
  статичные стрелки/клин/кольцо/`×`/глиф и запись в логе/инспекторе. Это
  обязательное поведение для всех эффектов §4.

## 6. LOD, лимиты и производительность

| LOD | Что рисуем |
| --- | --- |
| Near | Полная геометрия: клинья, дуги, пакеты, осколки, насечки; текст/подписи/glyph-подписи только при реально близком зуме (screen radius клетки ≥ 12 px) |
| Mid | Упрощённо: кольца, один шеврон/пакет, 3 осколка, без мелких насечек и без текстовых подписей; `TRANSFER`/сигналы — чисто стрелки/пакеты/кольца |
| Far | Без частиц/осколков и без потоков; только короткое кольцо/точка для смерти/выбранной клетки (или ничего, если выбрано скрывать) |

- **LOD следует пяти уровням зума `ViewFrame`:** `FxLodTier::from_lod_level`
  отображает `Lod0` (screen radius < 1.5 px) → `Far`, `Lod1/Lod2`
  (1.5–12 px) → `Mid`, `Lod3/Lod4` (≥ 12 px) → `Near` (пороговые значения
  `TARGET_LOD_THRESHOLDS_PX = [1.5, 4, 12, 32]`). На обычном/отдалённом зуме
  эффекты автоматически упрощаются до стрелок/колец; при отдалении до точек
  transient-эффекты подавляются.
- **Текстовые подписи только при близком зуме:** `prepare_fx_text` рисует
  текст/glyph-подписи только если screen radius вовлечённой клетки
  ≥ `FX_LABEL_MIN_SCREEN_RADIUS_PX = 12 px` (иначе `TRANSFER`/импульсы/
  fire/plasticity/signal — чисто стрелки/пакеты/кольца, а attack/damage/death
  — только геометрия). Точные raw/units и причины остаются в
  `short_description`/`aria_text`/инспекторе и появляются на canvas при
  приближении. В обычном режиме для обмена веществом и сигналов точные
  значения появляются при выборе клетки или наведении. В диагностике
  (`F3`) они доступны и у соседей при числе эффектов до 24 включительно.
  Для подписи нужен свободный участок размером с фактически набранную
  строку в пределах окна мира. Сначала размещаются подписи выбранной или
  наведённой клетки и маркер её гибели. При пересечении подпись с меньшим
  приоритетом пропускается. Стрелки, кольца и события сохраняются.

- **Финальный бюджет активных эффектов — 384 на кадр** (`FX_DEFAULT_ACTIVE_BUDGET`,
  в рекомендованном диапазоне 256–512); early cull по viewport до построения
  геометрии; offscreen-эффекты не создают `PathBuilder`/аллокаций
  (`FxFrameStats::culled_offscreen`); `Far` LOD подавляет transient-эффекты до
  геометрии (`suppressed_lod`). Детерминированное вытеснение — по
  `(protected, started_ms, event_id)`.
- **Лимит вспышек:** не более 3 flash-onsets/с на клетку
  (`FX_MAX_FLASHES_PER_CELL_PER_SECOND = 3`, скользящее окно 1000 мс,
  `FxConfig::max_flashes_per_cell_per_second`, `0` отключает для диагностики).
  Flash-события: удар `CellAttack` по цели, `CellDamage` по цели, смерть
  `CellDied`, `TransmissionFire`, `SignalEmit`; события в одном эффективном
  UI-мс считаются одним burst. Превышение не ломает dedup: событие остаётся в
  логе, получает `FxIngestStatus::SuppressedFlash` и учитывается в
  `FxFrameStats::flashes_suppressed` / `FxTimelineCounters::flashes_suppressed`.
  `TRANSFER`/импульсы/пластичность лимитируются бюджетом и коалесценцией.
  Полноэкранных вспышек нет.
- `PathBuilder`/GPUI-примитивы: избегать тысяч коротких путей; кап сегментов
  на эффект, повторное использование буферов `Vec`, батчинг по цвету/слою.
- Коалесценция: `(bond_id, substance, direction)` для `CellTransfer`;
  `(target, damage_kind)` для `CellDamage`; один `TransmissionImpulse` на
  `(bond_id, direction, due_tick)`; при переполнении — агрегировать или
  пропускать с сохранением записи в логе.
- `visual_flags` (`STRIKE`/`DAMAGED`/`TRANSFER`/`NEWBORN`) остаются fallback и
  не должны дублировать событийные эффекты одновременно.
- **Замер 10k (VIT-166, release, debuginfo off):**
  `cargo test --release -p vitagene-render --test fx_performance -- --nocapture`:
  пиковый поток 10 000 событий (attack/damage/transfer/fire/signal/impulse/
  plasticity) на 10 000 клетках — ingest 22.8 мс, update/descriptors для 384
  активных 0.29 мс, active=384/emitted=384, evicted=9616; steady-state 60
  кадров × 500 событий (30k событий) — 104.6 мс суммарно, active ≤ 384,
  max_emitted=384, total_emitted=23 040, flashes_suppressed=60; early cull
  384 offscreen — 0.04 мс (`culled_offscreen=384`, `emitted=0`), Far LOD —
  0.02 мс (`suppressed_lod=384`). Desktop `VfxPlayer` на 10k сцене с пиком
  2 000 событий: active=384, emitted=88, culled=384 (debug-тест
  `desktop_vfx_10k_peak_stream_budget_and_early_cull`). Абсолютные тайминги —
  информационные (не CI-порог); CI проверяет детерминированные счётчики,
  границы бюджета/раннего cull/LOD и отсутствие роста active между кадрами.
  Criterion `cargo bench -p vitagene-bench --bench vfx_fx` на той же машине:
  ingest 10k событий 11.7 мс, update 384 дескрипторов 305 мкс, steady-frame
  500 событий + update 1.69 мс. Повтор:
  `cargo test -p vitagene-render --test fx_performance -- --nocapture` или
  `cargo bench -p vitagene-bench --bench vfx_fx`.

## 7. Архитектурные точки интеграции

| Слой | Что добавляется |
| --- | --- |
| `vitagene-scheduler` | `CapturedTransfer`, `CapturedDamage` (с разбивкой защиты), расширение `CapturedDeath` позой/радиусом, `CapturedSignalEmit`; запись в `TickCapture` без влияния на аудит/хеш |
| `vitagene-protocol` | Новые `EventType` (0x200C..=0x2012), payload-кодек с новой версией схемы событий, лимиты/валидация, тесты canonical encode/decode и обратной совместимости v1/v2 |
| `vitagene-scheduler::host` | Эмиссия `CellDied`/`CellBorn` и VFX-событий в `SimEventBatchV1` на границе коммита тика; порядок по `sequence`; счётчики потерь |
| `vitagene-render::fx` | Нормализованные `FxEvent`/`FxInstance`, тайминги/easing, коалесценция, LOD/reduced-motion, детерминированные дескрипторы и golden-тесты |
| `apps/desktop` (`SimBridge`/`SchedulerBackend`/runtime) | Доставка событий в UI, `FxPlayer`, ghost-кэш, сброс на gap/pause/restore/fork, painter в `world_viewport.rs` |
| Документация | `docs/06` §6.12, README затронутых крейтов, при изменении протокола — `docs/protocol/` |

## 8. Тестирование и критерии готовности

- **Детерминизм:** одинаковые события + одинаковый прогресс → одинаковые
  `FxInstance`/пиксели; `state_hash`, RNG и аудит не меняются при включённых
  VFX (сравнение прогонов с/без подписки на события).
- **События:** protocol roundtrip/валидация/лимиты; capture-тесты
  `PUNCTURE`/`DIGEST`/токсин/`TRANSFER`/нейронный импульс/смерть; проверка
  отсутствия `CellTransfer` для несвязанных клеток.
- **Визуал:** golden-дескрипторы/кадры для `PUNCTURE`, `DIGEST`, урона
  (контакт/токсин/фото), 4 групп смерти, `TRANSFER` каждого вещества и
  сигнала; проверка направления, глифов, LOD, reduced motion.
- **Поведение:** пауза, `FrameGap`, restore/fork, смена epoch/branch, потеря
  событий — эффекты сбрасываются; ghost не ломает picking/follow; ID не
  переиспользуется.
- **Доступность:** reduced motion отключает движение/fade; не-цветовые
  глифы/подписи; отсутствие >3 вспышек/с; контраст на тёмном/светлом фоне.
- **Производительность:** замер на 10k клеток с пиковым потоком событий;
  лимит активных эффектов и отсутствие аллокаций у offscreen-эффектов;
  бюджет кадра не хуже согласованного в `docs/02`/ADR-0020.

## 9. Этапы реализации (статус)

1. **Core + protocol (VIT-161, VIT-162):** выполнено — capture-поля
   `CapturedTransfer`/`CapturedDamage`/`CapturedDeath` pose/`CapturedSignalEmit`,
   протокольные события `0x200C..=0x2012` schema v3, эмиссия хостом,
   golden-фикстуры старых v1/v2 байтов; `state_hash`, RNG, аудит, snapshot v2,
   replay log и кадры не изменены (`vfx_capture_tests`, `vfx_events_tests`,
   `vfx_event_extension`).
2. **Render FX (VIT-163):** выполнено — `vitagene_render::fx`, тайминги/LOD/
   reduced-motion, коалесценция, детерминированные дескрипторы
   (`fx_descriptors`).
3. **Desktop core (VIT-164):** выполнено — доставка событий, `VfxPlayer`,
   painter attack/damage/death, ghost-кэш, пауза/gap/loss/restore/fork reset.
4. **Desktop bonds (VIT-165):** выполнено — `TRANSFER` всех веществ и
   направлений, нейронные импульсы/порог/пластичность, broadcast-сигнал,
   коалесценция/бюджет.
5. **QA/polish (VIT-166):** выполнено — golden-манифест дескрипторов
   `tests/goldens/fx/manifest.txt` (PUNCTURE/DIGEST, двухслойный урон, 4 группы
   смерти + toxin, `TRANSFER` 6 веществ × направления/интенсивности, импульсы
   excite/inhibit/late/paused, fire, plasticity, signal, LOD и reduced motion),
   accessibility-тесты (reduced motion, глифы/aria, контраст, лимит 3 вспышки/с),
   10k-замер и Criterion-бенч `vfx_fx`, PHN1/default smoke, обновление доков и
   README. Golden перегенерируются намеренно:
   `UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens`.

Все открытые параметры этапа 2–4 закрыты: финальные длительности/easing — §4.6,
бюджет — 384, лимит вспышек — 3/с на клетку, форма/глифы и палитра v1 — §4.6.

## 10. Проверка, golden и известные ограничения

Команды (Rust 1.100.1, из корня репозитория):

```sh
cargo test -p vitagene-render -p vitagene-desktop --no-fail-fast
cargo test -p vitagene-render --test fx_goldens
cargo test -p vitagene-render --test fx_accessibility
cargo test -p vitagene-render --test fx_performance -- --nocapture
cargo test -p vitagene-render --test fx_phenotype_smoke
cargo test -p vitagene-desktop vfx_tests
cargo clippy -p vitagene-render -p vitagene-desktop --all-targets -- -D warnings
cargo fmt -p vitagene-render -p vitagene-desktop -- --check
dotnet run --file scripts/check-doc-links.cs
cargo bench -p vitagene-bench --bench vfx_fx
# Намеренная перегенерация golden (только после осознанного изменения визуала):
UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens
# Protocol golden старых v1/v2 байтов:
UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-protocol --test vfx_event_extension
```

Golden-артефакты:

- `crates/vitagene-render/tests/goldens/fx/manifest.txt` — канонические
  блоки дескрипторов (геометрия, глифы, тайминги, LOD, reduced motion,
  `short_description`/`aria_text`) и FNV-1a digest на кейс; повторный запуск
  без изменений байт-идентичен.
- `crates/vitagene-protocol/tests/fixtures/legacy_event_batch_v1.bin`,
  `legacy_event_batch_v2.bin` — побайтовые golden старых v1/v2 событий.

Известные ограничения v1:

- `REPAIR`/`REINFORCE`-события в потоке VFX пока не выделены отдельными
  `EventType` (описаны в §4.2 как возможное расширение); `visual_flags`
  остаются fallback без дублирования активных событийных эффектов.
- Пластичность показывает одноразовый штрих `↑`/`↓` и текст веса, но не
  переписывает `BondInstance`; толщина связи приходит из снапшота.
- В больших сценах (10k) полный текст `fx_detail_text` доступен для
  selected/hovered клеток; остальные эффекты ограничены глифами и компактными
  подписями (≤24 активных эффектов).
- Лимит вспышек считает flash-onsets по эффективному UI-времени и намеренно
  не подавляет направленные потоки `TRANSFER` и маркеры импульсов; они
  ограничены коалесценцией, LOD и общим бюджетом 384.
- PHN1-цвет/форма влияет на отрисовку клетки и ghost-цвета там, где цвет
  передан в событие/кэш; desktop `VfxPlayer` не перекрашивает живые клетки
  событием и не подменяет фенотип.

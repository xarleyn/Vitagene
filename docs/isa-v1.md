# ISA v1 — нормативная справка (GeneVM, 45 opcode)

Соответствует `ISA_VERSION = 1` и VGEN v1/v2 (VGEN v2 добавляет в конец
канонический блок mutator locus `MUT1` и не меняет ISA/opcode; см. §8 и
ADR-0018). Источник истины: кодирование и
opcode-номера — `crates/vitagene-genome/src/isa.rs`; дескрипторы —
`crates/vitagene-genome/src/descriptor.rs`; семантика —
`crates/vitagene-genevm/src/vm.rs`; стоимости — `config.rs`; проверка —
`crates/vitagene-genevm/src/conformance.rs`. Контекст: `docs/04-cell-and-genevm.md`,
ADR-0006, ADR-0007, ADR-0009.

## 1. Слово, состояние, единицы
Инструкция — little-endian 32-битное слово `[31:26] opcode(6) | [25:22] rd(4) |
[21:18] ra(4) | [17:14] rb(4) | [13:0] imm14(14)`. `opcode 0..=44` — ISA v1
(`Opcode::ALL`); `45..=63` — неизвестный opcode (faulting NOP `UnknownOpcode`,
стоимость `fault_cost` = 1u, слово сохраняется). `rd/ra/rb` — `R0..R15`; `imm14`
знаковый (`-8192..=8191`) у переходов, смещений RAM и `LOAD` mode 2, беззнаковый
(`0..=16383`) у пула констант, `EXPRESS`/`SILENCE`, `INTEGRATE`. Неиспользуемые
поля игнорируются, кроме `rb`-режима `LOAD` и `rb=0` у `STORE`; канонический
ассемблер пишет нули, сырые слова сохраняются.

Состояние: 16 регистров `i32` Q16.16 (`1.0=65536`); RAM 64 байта = 16 LE-слов
(`0..=15`); IP от начала гена; `active_gene` (`NO_GENE=u16::MAX`); флаги
`eq/lt/gt` (изначально `false`); `fuel: i32`; `faults: u32`; `last_fault:
Option<FaultKind>`; эпигеном; `tick` (0 → первый такт 1). Плавающей точки нет.
`1u=256 raw=1/256 E`, `1E=65536 raw=256u`; стоимости в `u` (`VmConfig::costs` в
raw, по умолчанию `default_opcode_cost_u(op)*256`, `opcode_cost_for`);
`expression_cost` — raw Q16.16 и прибавляется как есть; отрицательные стоимости
зажимаются в 0. Лимиты VGEN v1: 1..=256 генов, ≤4096 инструкций, ≤1024 констант,
≤4 условий промотора, `expression_cost >= 0`, имя 1..=32 байта.

## 2. Таблица инструкций
Категории: Ариф, Лог, Упр, Пам, Воспр, Движ, Метаб, Сигн, Кооп, Размн, Регул,
Защ, Атака, Ген. В «Кодировании» — используемые поля `rd, ra, rb, imm14`;
остальные игнорируются. `u` — стоимость по умолчанию; `sat` — насыщение `i32`;
`R[x]` — регистр.

| Кат | Опкод | № | Кодирование | Семантика | Флаги | Faults | u |
|---|---|---|---|---|---|---|---:|
| Ариф | `ADD` | 0 | `rd, ra, rb` | `rd = sat(ra + rb)` | — | — | 1 |
| Ариф | `SUB` | 1 | `rd, ra, rb` | `rd = sat(ra - rb)` | — | — | 1 |
| Ариф | `MUL` | 2 | `rd, ra, rb` | Q16.16 `rd = sat(round_nearest_ties_away(ra*rb))` | — | — | 2 |
| Ариф | `DIV` | 3 | `rd, ra, rb` | `rd = sat(trunc((ra<<16)/rb))`; при `rb==0` `rd=0` | — | `DivisionByZero` | 3 |
| Ариф | `MIN` | 4 | `rd, ra, rb` | `rd = min(ra, rb)` (знаковое сырое сравнение) | — | — | 1 |
| Ариф | `MAX` | 5 | `rd, ra, rb` | `rd = max(ra, rb)` | — | — | 1 |
| Лог | `CMP` | 6 | `ra, rb` | выставить `eq/lt/gt` по знаковому сравнению `ra` и `rb` | пишет | — | 1 |
| Лог | `AND` | 7 | `rd, ra, rb` | побитовое `rd = ra & rb` | — | — | 1 |
| Лог | `OR` | 8 | `rd, ra, rb` | побитовое `rd = ra \| rb` | — | — | 1 |
| Лог | `NOT` | 9 | `rd, ra` | побитовое `rd = !ra` | — | — | 1 |
| Упр | `JMP` | 10 | `signed imm14` | `pc = pc + 1 + imm14` | — | `InvalidJump` | 1 |
| Упр | `JEQ` | 11 | `signed imm14` | переход, если `flags.eq` | читает | `InvalidJump` | 1 |
| Упр | `JNE` | 12 | `signed imm14` | переход, если `flags.gt \|\| flags.lt` | читает | `InvalidJump` | 1 |
| Упр | `JLT` | 13 | `signed imm14` | переход, если `flags.lt` | читает | `InvalidJump` | 1 |
| Упр | `JGE` | 14 | `signed imm14` | переход, если `flags.gt \|\| flags.eq` | читает | `InvalidJump` | 1 |
| Упр | `SKIP` | 15 | — | `pc = min(pc + 2, gene_len)`; на последней инструкции завершает ген | — | — | 1 |
| Упр | `HALT` | 16 | — | остановить только текущий ген | — | — | 1 |
| Пам | `LOAD` | 17 | `rd, rb=режим, ra=база, imm14` | режимы 0/1/2, см. §3 | — | `InvalidAddress`, `InvalidOperand` | 2 |
| Пам | `STORE` | 18 | `rd=источник, ra=база, rb=0, imm14` | `RAM[addr] = rd` (LE); при `rb!=0` fault | — | `InvalidAddress`, `InvalidOperand` | 2 |
| Пам | `INC` | 19 | `rd, ra` | `rd = sat(ra + 65536)` (`+1.0`) | — | — | 1 |
| Пам | `DEC` | 20 | `rd, ra` | `rd = sat(ra - 65536)` (`-1.0`) | — | — | 1 |
| Воспр | `SENSE` | 21 | `rd, ra=канал` | `rd = inputs.channels[ra]` | — | — | 2 |
| Воспр | `SCAN` | 22 | `rd, ra=вид` | `rd = inputs.scan[ra]` (виды `0..15`, см. §2.1) | — | — | 4 |
| Воспр | `GRADIENT` | 23 | `rd, ra=канал` | `rd = inputs.gradients[ra]` | — | — | 3 |
| Движ | `MOVE` | 24 | `ra=heading, rb=distance` | намерение `Move { heading, distance }` | — | — | 2 |
| Движ | `ROTATE` | 25 | `ra=delta` | намерение `Rotate { delta }` | — | — | 2 |
| Движ | `THRUST` | 26 | `ra=force` | намерение `Thrust { force }` | — | — | 2 |
| Метаб | `ABSORB` | 27 | `ra=канал, rb=amount` | намерение `Absorb { channel: ra, amount: rb }` | — | — | 2 |
| Метаб | `SYNTHESIZE` | 28 | `ra=продукт, rb=amount` | намерение `Synthesize { product: ra, amount: rb }` | — | — | 2 |
| Метаб | `CONVERT` | 29 | `rd=amount, ra=from, rb=to` | намерение `Convert { from, to, amount: rd }` | — | — | 2 |
| Сигн | `EMIT` | 30 | `ra=канал, rb=strength` | намерение `Emit { channel: ra, strength: rb }` | — | — | 2 |
| Сигн | `RECEIVE` | 31 | `rd, ra=slot` | `rd = received_signals[ra]` + намерение `Receive { slot: ra }` | — | — | 2 |
| Кооп | `ATTACH` | 32 | `ra=target` | намерение `Attach { target }` | — | — | 2 |
| Кооп | `DETACH` | 33 | `ra=target` | намерение `Detach { target }` | — | — | 2 |
| Кооп | `TRANSFER` | 34 | `rd=amount, ra=target, rb=вещество` | намерение `Transfer { substance: rb, amount: rd, target: ra }` | — | — | 2 |
| Размн | `REPLICATE` | 35 | — | намерение `Replicate` | — | — | 2 |
| Размн | `DIVIDE` | 36 | — | намерение `Divide` | — | — | 2 |
| Регул | `EXPRESS` | 37 | `unsigned imm14=ген` | включить ген в эпигеноме + намерение `Express` | — | `InvalidOperand` | 2 |
| Регул | `SILENCE` | 38 | `unsigned imm14=ген` | выключить ген в эпигеноме + намерение `Silence` | — | `InvalidOperand` | 2 |
| Защ | `REPAIR` | 39 | `ra=amount` | намерение `Repair { amount }` | — | — | 2 |
| Защ | `REINFORCE` | 40 | `ra=amount` | намерение `Reinforce { amount }` | — | — | 2 |
| Атака | `DIGEST` | 41 | `ra=target, rb=amount` | намерение `Digest { target, amount }` | — | — | 3 |
| Атака | `PUNCTURE` | 42 | `ra=target` | намерение `Puncture { target }` | — | — | 3 |
| Ген | `EXCHANGE` | 43 | `ra=partner` | намерение `Exchange { partner }` | — | — | 3 |
| Ген | `INTEGRATE` | 44 | `unsigned imm14=locus` | намерение `Integrate { locus }` | — | — | 3 |

Намерения пишутся в `CellActions` (лимит по умолчанию 64 за такт); VM мир не меняет.

### 2.1. Каналы `SCAN`, kin-сенсоры и селектор партнёра

`SCAN KIND -> Rd` читает `inputs.scan[kind]`; допустимы именованные виды
`ScanChannel` (или числовой id `0..15`). Слоты `0..7` — исходные; `8..15`
добавлены аддитивно (VIT-156, ISA v1 без новых opcode/изменения бинарного
формата). Kin-величины — Q16.16-родство `r` клетки и соседа (VIT-157,
ADR-0026): если у обоих геномов есть валидная кассета `KIN1` — доля совпавших
аллелей `matched_loci * 65536 / 8` (`0/4/8` = `0/32768/65536`), иначе fallback
на Jaccard активных поверхностных маркеров. Порог родства
`mechanics.kin_relatedness_threshold_q16` (default `32768` = `0.5`).

| Слот | Имя | Значение (Q16.16) |
| --- | --- | --- |
| 0 | `NEIGHBORS` | число соседей в радиусе `3 * radius`, `count * 65536` |
| 1 | `KIN` | сходство `r` с ближайшим любым соседом в `surface_sensor_radius`; `0`, если соседей нет |
| 2 | `NEAREST_DIST` | расстояние между центрами. Ноль означает пустую область поиска или совпадение центров |
| 3 | `NEAREST_DIR` | направление на ближайшего любого соседа (16 направлений `DIVISION_DIRECTIONS`) |
| 4 | `SIGNAL` | локальный сэмпл поля `Signal` |
| 5 | `DANGER` | локальный сэмпл поля `Toxins` |
| 6 | `FOOD` | локальный сэмпл поля `Nutrients` |
| 7 | `EMPTY` | В правилах 7 возвращает 65536, пока рядом свободно место последнего погибшего соседа по связи. Иначе 0, включая правила 1–6. |
| 8 | `KIN_MAX` | максимальное `r` среди соседей в радиусе; `0`, если соседей нет |
| 9 | `KIN_COUNT` | число соседей с `r >= threshold`, `count * 65536` |
| 10 | `KIN_NEAREST_DIST` | расстояние до ближайшего kin; `0`, если kin нет |
| 11 | `KIN_NEAREST_DIR` | направление на ближайшего kin (как `NEAREST_DIR`; `0`, если нет) |
| 12 | `NONKIN_NEAREST_DIST` | расстояние до ближайшего non-kin (`r < threshold`); `0`, если нет |
| 13 | `NONKIN_NEAREST_DIR` | направление на ближайшего non-kin (как `NEAREST_DIR`; `0`, если нет) |
| 14 | `KIN_AVG` | среднее `r` по соседям (`sum / count`, целочисленно); `0`, если соседей нет |
| 15 | `KIN_STRANGER_MIN` | минимальное `r` среди соседей (`0..65536`); `65536` (`1.0`), если соседей нет |

#### Что видит клетка

В [правилах 7](adr/0042-living-membrane.md) слот 15 зарезервирован под
механорецептор. После оплаченного укуса или прокола `RECEIVE 15 -> R11`
читает 65536 до следующего исполнения GeneVM включительно, в том числе
при полном блоке. В остальное время значение равно нулю. Нервная передача
в этот слот запрещена. Реакцию на удар программирует геном. Например,
[G27](../genomes/reference/g27_mantle.asm) исполняет `EMIT 0, R0` и
`REINFORCE R0`. Уровень химического сигнала доступен соседям через
`SIGNAL`. Кодировка инструкций ISA v1 не изменилась.

В правилах мира 2 (`Ruleset::Ecology`) каналы `NEAREST_*`, `KIN` и
`8..15` используют `mechanics.surface_sensor_radius`. Это положительное
расстояние в единицах мира (`wu`), Q16.16. Одна единица равна `65536`
в регистре, стандартный радиус `6 wu` равен `393216`. Измерение между
центрами не зависит от размера ячейки поля и радиусов тел.

За один локальный обход пространственного индекса сенсор учитывает другие
живые клетки с `dx² + dy² <= surface_sensor_radius²`, включая границу круга. В замкнутом
стенами мире берётся прямое смещение. На торе по каждой оси выбирается
кратчайшее смещение через край. Побеждает минимум пары
`(dx² + dy², CellId)`. Сравнение предшествует округлению.
`NEAREST_DIST` получает целочисленный корень `isqrt(dx_raw² + dy_raw²)`
с округлением вниз. `NEAREST_DIR` получает абсолютный курс в долях оборота
из 16 направлений `DIVISION_DIRECTIONS`. При одинаковом скалярном
произведении берётся первый максимум. Нулевой курс направлен вдоль `+X`.

**Ноль допустим.** Если соседей в круге нет, расстояния и направления,
`KIN`, `KIN_MAX`, `KIN_COUNT`, `KIN_AVG` равны нулю, а
`KIN_STRANGER_MIN` равен `65536`. Если центры двух клеток совпали,
`NEAREST_DIST` и `NEAREST_DIR` также равны нулю. Обе ситуации обходятся
без ошибки GeneVM. При совпадении центров `NEIGHBORS` учитывает соседа.
У этого счётчика свой радиус `3 * radius` наблюдателя. Например, при
радиусе клетки `1 wu` и соседе в `5 wu` результатом будут
`NEIGHBORS = 0` и `NEAREST_DIST = 5.0` при стандартных настройках.

В правилах 1 (`Ruleset::Legacy`) слоты `1..3` и `8..15` всегда нулевые,
включая `KIN_STRANGER_MIN`. Номер правил мира независим от ISA v1.
Для проверки входов живой клетки используйте `Simulation::sense_inputs`.
Функция `build_field_inputs` для изолированного `World` считает геометрию
со стандартным радиусом и оставляет слоты родства нулевыми. Без профиля
сосед не классифицируется как чужой.

#### Селектор партнёра

Значение регистра `selector = (rank << 16) | flags` кодирует ранг
от 0 до 32767 в старших битах и режим в битах `[2:0]`. Биты `[15:3]`
зарезервированы и должны быть нулевыми.

| Режим | Выбор из списка кандидатов |
| --- | --- |
| `0 Any` | По рангу без фильтра родства |
| `1 KinOnly` | По рангу среди своих (`r >= threshold`) |
| `2 NonKinOnly` | По рангу среди чужих (`r < threshold`) |
| `3 ClosestKin` | Первый свой, как в режиме 1 с рангом 0 |
| `4 MostDifferent` | Минимум тройки `(r, distance_sq, CellId)` |

В момент разрешения намерения движок заново выбирает других живых клеток
в пределах `mechanics.partner_search_radius` (по умолчанию `4 wu`,
граница включена). Расстояние измеряется так же, как для `SCAN`.
Список упорядочен по `(distance_sq, CellId)`. Движок учитывает ограничения
по связям и родству до выбора ранга. Между наблюдением и действием
положение или состав соседей могут измениться.

| Инструкция | Где селектор и кто попадает в список | Условия после выбора |
| --- | --- | --- |
| `DIGEST Rtarget, Ramount`, `PUNCTURE Rtarget` | Первый операнд. Все кандидаты, включая связанных | Только правила 2. Нужен контакт, для `DIGEST` ещё и положительная доза. В правилах 1 оба намерения отклоняются как неподдерживаемые |
| `ATTACH Rtarget` | Первый операнд. В правилах 2 исключаются уже связанные с источником, в правилах 1 они участвуют в ранжировании | Для новой связи нужны встречные заявки в допустимом окне, допустимая дистанция, свободные места и ресурсы обеих клеток. Повторная связь не создаётся |
| `TRANSFER Ramount, Rtarget, SUBSTANCE` | Второй операнд. Только уже связанные с источником клетки в радиусе поиска | Положительное количество вещества, доступный запас донора, место у получателя и энергия на передачу. Новые связи оформляются после обработки намерений |
| `DETACH Rtarget` | Первый операнд. Только связанные в радиусе поиска | Существующая связь разрывается |
| `EXCHANGE Rtarget` | Первый операнд. Все кандидаты | Нужен контакт с живым донором |

Для `DIGEST`, `PUNCTURE` и `EXCHANGE` контакт означает
`distance <= mechanics.hgt_contact_factor * (radius_a + radius_b)`.
Множитель по умолчанию равен `78643 / 65536` (около `1,2`).
У `ATTACH` собственный предел `attach_max_distance_factor` с тем же
стандартным значением. При включённой проверке совместимости учитывается
и порог конкретного действия. Если выбранная цель не проходит проверку,
движок не перебирает остальных. Плата за инструкцию сохраняется.

В правилах 7 при наличии хотя бы одного контактирующего соседа по связи
кроме нападающего `REINFORCE` также защищает от изъятия ресурсов.
Сначала расходуется запас цели, затем запасы таких соседей в порядке
возрастания идентификатора. Для `DIGEST` энергия, F, B и M умножаются на
долю непоглощённого повреждения с округлением вниз. Для `PUNCTURE` меняется
только урон. После этого оставшийся удар проходит через стенку клетки.
Отклонённая атака не расходует чужого укрепления и не вызывает импульс.

Ранг начинается с нуля. При `flags = 0` команда `LOAD R1, #0` задаёт
первого кандидата, `LOAD R1, #1` — второго (`65536` в регистре). Идентификаторы клеток
в регистр передавать не нужно. Режимы 3 и 4 игнорируют ранг.
Отрицательное число, ненулевые резервные биты, режимы 5–7 и отсутствующий
ранг в режимах 0–2 приводят к отклонению действия без ошибки GeneVM.
Например, для ближайшего чужого нужны младшие биты `2`, то есть
`LOAD R4, 0.000030517578125`. Литерал `#2` выбрал бы третьего кандидата
без фильтра родства.

#### Бродить или кормиться

Самостоятельный пример для правил 2 повторяет выбор из гена `Track`
в [g10_stalker.asm](../genomes/reference/g10_stalker.asm). При нулевой
дистанции клетка продолжает движение по последнему курсу `R5` (изначально
ноль). Совпавшие центры она тоже обрабатывает этой веткой. При расстоянии
от `2,25 wu` клетка берёт курс на соседа, при меньшей положительной
дистанции пробует питаться. Порог `2,25` выбран геномом. Фактическую
доступность цели проверяет движок.

```asm
GENE RoamOrFeed
    LOAD R1, #0
    LOAD R2, 0.375
    LOAD R3, 2.25
    SCAN NEAREST_DIST -> R6
    CMP R6, R1
    JEQ Roam
    CMP R6, R3
    JLT Eat
    SCAN NEAREST_DIR -> R5
Roam:
    MOVE R5, R2
    HALT
Eat:
    LOAD R0, #1
    DIGEST R1, R0
    HALT
END
```

Вариант с фильтром родства пропускает нулевую дистанцию и запрашивает
ближайшего чужого.

```asm
GENE Hunt PRIORITY 30
    SCAN KIN -> R1                  ; nearest neighbor's relatedness
    SCAN KIN_MAX -> R2              ; maximum local relatedness
    SCAN NONKIN_NEAREST_DIST -> R3  ; nearest non-kin distance
    CMP R3, 0
    JEQ Exit                        ; skip a missing or coincident target
    ; selector = (0 << 16) | NonKinOnly(2) = raw 2
    LOAD R4, 0.000030517578125
    LOAD R5, #1                     ; full dose
    DIGEST R4, R5                   ; rank 0 among non-kin
    HALT
Exit:
    HALT
END
```

`ATTACH` с `flags = KinOnly (1)` запрашивает связь только со своими.
`EXCHANGE` с `flags = NonKinOnly (2)` ищет донора среди чужих.

## 3. Память, `LOAD`, переходы
**RAM.** `base = R[ra] >> 16` (целая часть Q16.16), `addr = sat(base + signed
imm14)`, допустимо `0..=15`. OOB — `InvalidAddress`: `LOAD` не меняет `rd`,
`STORE` не меняет память, исполнение продолжается. Слово 15 корректно; доступ
little-endian; байтового доступа нет.

**`LOAD`** (`rb`, приёмник `rd`): `0` — `rd = RAM[addr]` (`LOAD Rd, [Rbase+off]`);
`1` — `idx = unsigned imm14`, `rd = constants[idx]`, иначе `InvalidAddress` без
записи (`LOAD Rd, POOL[idx]`); `2` — `rd = signed imm14 << 16` (целое
`-8192..=8191` в Q16.16, `ra` игнорируется, `LOAD Rd, #imm`); `3` —
`InvalidOperand` без записи. **`STORE`**: `rd` — источник, `ra` — база, `rb`
обязан быть 0 (иначе `InvalidOperand`), адрес как в `LOAD` mode 0, при OOB —
`InvalidAddress`; немедленного значения нет.

**Переходы.** Только внутри текущего гена: `target = pc + 1 + signed imm14`,
`0 <= target < gene_len`. Некорректная цель у взятого перехода — `InvalidJump`,
переход не выполняется, исполнение идёт на `pc+1`; у невзятого условного цель
не проверяется. Метки ассемблера разрешаются в относительное смещение; числовая
цель — индекс инструкции гена.

## 4. Арифметика, флаги, fault-ы
`ADD/SUB/INC/DEC/MUL/DIV` насыщают `i32`; переполнение не fault (sticky overflow
— кандидат ISA v2, отложен с планом в
[ADR-0023](adr/0023-protocol-vm-v2-candidates-disposition.md) и
[isa-v2.md](isa-v2.md)). `MUL` — Q16.16, округление к ближайшему, ничья от нуля
(`Fx::saturating_mul`): `1 raw * 0.5 -> 1 raw`, `-3 raw * 0.5 -> -2 raw`,
`32767 raw * 0.5 -> 0`. `DIV` — Q16.16, усечение к нулю `(a << 16) / b` в `i64` с
насыщением `i32`; `b == 0` даёт `rd=0` и fault `DivisionByZero`, исполнение
продолжается. `MIN/MAX/CMP` сравнивают сырые `i32` знаково; `CMP` пишет
`eq/lt/gt`, `JEQ` читает `eq`, `JNE` — `gt||lt`, `JLT` — `lt`, `JGE` — `gt||eq`
(до первого `CMP` флаги `false`). `AND/OR/NOT` побитовые, флаги не меняют.

Fault-ы не фатальны: `faults += 1` (насыщающе), `last_fault` обновляется,
`TickReport::faults` считает fault-ы такта, trace получает `fault=true` и
`fault_kind`. Известный opcode платит обычную стоимость, неизвестный —
`fault_cost` (`1u`). `FaultKind`: `DivisionByZero`, `UnknownOpcode`,
`InvalidAddress`, `InvalidJump`, `InvalidOperand`; `faults` и `last_fault`
сохраняются между тактами.

## 5. VM-такт, бюджет, активация, `EXPRESS`/`SILENCE`
Новый такт (`run_tick` либо первый `step_instruction` после завершения предыдущего):

1. `tick += 1`, `halted=false`, `active_gene=NO_GENE`, `ip=0`; эпигеном
   дополняется до числа генов (новые активны, старые метки сохраняются);
   `CellActions` сбрасывается с лимитом `max_actions_per_tick` (64). Порядок
   генов фиксируется: `priority` по убыванию, при равенстве — индекс по
   возрастанию.
2. Бюджет — `instructions_per_tick` (32). Ген активируется, если активен его бит
   в эпигеноме и выполнен промотор (`is_satisfied` по `inputs.channels` и маске;
   пустой промотор истинен; `ALL` — все условия, `ANY` — хотя бы одно).
3. Активация стоит `gene.expression_cost` (raw Q16.16) + `gene_activation_base_cost`
   (`1u=256 raw`). Не хватило топлива — `OutOfFuel` без активации; иначе ген в
   `genes_activated`, `active_gene=idx`, `ip=0`.
4. Перед инструкцией: нет бюджета — `BudgetExhausted`; `fuel < cost` —
   `OutOfFuel` без списания и исполнения (в долг нельзя; при неотрицательном
   конфиге `fuel >= 0`); иначе списание стоимости, уменьшение бюджета, исполнение.
5. `HALT` завершает только текущий ген (индекс в `genes_halted`); следующие
   активные гены стартуют в том же такте, пока хватает бюджета/топлива.
   Естественный конец (`ip >= len`) выгружает ген без записи в `genes_halted`. В
   конце такта `active_gene=NO_GENE`, `ip=0`, `halted=true`; незавершённые гены
   между тактами не продолжаются (такт атомарен). Регистры, RAM, флаги,
   эпигеном, топливо, `faults`, `last_fault` сохраняются.
6. `StopReason`: `BudgetExhausted`, `OutOfFuel`, `AllGenesDone` (был хотя бы один
   активированный ген, порядок исчерпан), `NoActiveGenes` (нет подходящих),
   `Breakpoint` (пауза перед инструкцией: `halted=false`, контекст такта в
   памяти до `run_tick`/`step_instruction`). `TickReport`: `tick`, `stop_reason`,
   `executed_instructions`, `expression_fuel_spent`, `instruction_fuel_spent`,
   `total_fuel_spent`, `faults`, `actions_emitted`, `genes_activated`,
   `genes_halted`, `fuel_remaining`.

**Трасса/breakpoints.** `TraceBuffer` — кольцо на `trace_capacity` (256; 0
отключает хранение, но считает `dropped`); переполнение вытесняет старейшее.
`TraceEvent`: `tick, gene, ip, word, opcode, reg_write, fuel_delta, action, fault,
fault_kind`. `Breakpoint` (`gene`, `ip`, `BreakCondition::{RegisterEquals,
RegisterAtLeast, FuelBelow, FaultsAtLeast, Opcode}`) проверяется в `run_tick`
перед инструкцией и не меняет результат при снятии/возобновлении;
`step_instruction` игнорирует breakpoints.

**`EXPRESS`/`SILENCE`.** Немедленно меняют маску эпигенома: при `imm14_raw <
genes.len()` ставят/снимают бит и добавляют намерение `Express`/`Silence`; при
индексе вне генома — `InvalidOperand` без намерения. Порядок генов зафиксирован
на такт: изменение влияет на ещё не стартовавшие гены этого такта и будущие
такты, не прерывая текущий ген и не отменяя исполненное. Новые гены активны
(`prepare_for` сохраняет существующие метки и добавляет новые активными);
эпигеном сохраняется между тактами и по умолчанию (`Reset`) не наследуется при
делении. Режимы наследования `Reset`/`Symmetric`/`Asymmetric` и
ориентированное деление описаны в
[ADR-0019](adr/0019-heritable-epigenome-and-oriented-division.md); ISA v1
(opcode, кодирование, стоимость, порядок исполнения) ими не меняется.

## 6. Наследование при делении (v1)
| Данные | Наследуется |
| --- | --- |
| Код генома (инструкции), пул констант, промоторы, `priority`/`expression_cost` | да |
| Регистры, RAM, `ip`, `active_gene`, флаги, очередь `CellActions` | нет |
| Эпигеном (active/silenced) | по умолчанию (`Reset`) нет (ADR-0007); в `Symmetric`/`Asymmetric` — по ADR-0019 с оплатой меток в `heat_raw` |
| Полярность/курс (`headings`, Q16.16 обороты) | да (наследуется дочерью; влияет на `oriented_division`) |
| Повреждения (damage) | нет |
| Mutator locus VGEN v2 (fidelity, веса 9 unary-мутаций, crossover-hook) | да (часть канонического генома; v1-геномы получают неявный default-locus) |

Топливо/энергия делится правилами клетки и метаболизма, не полем `VmState`.
Доли энергии/свободных пулов и стоимость наследования эпигенома задаются
`DifferentiationConfig` (ADR-0019), legacy default сохраняет прежнее деление.

## 7. Ассемблер и дизассемблер
```text
; комментарий (также //)
CONST <q16.16>                 ; вне GENE, добавляет элемент пула
NONCODING <hex>                ; вне GENE, некодирующая область
NONCODING PHN1 [WARM <q16.16>] [COOL <q16.16>] [DARK <q16.16>]
    [SAT <q16.16>] [WALL <q16.16>] [WAVINESS <q16.16>]
    [SHAPE Round|Wavy|Lobed|Rod|Polygon|0..=4] [PARAM <u16>]
                               ; вне GENE, каноническая 23-байтная кассета PHN1
MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 × u16>
                               ; вне GENE, опциональный VGEN v2 mutator locus
GENE <Name> [PRIORITY <i16>] [COST <q16.16>] [WHEN [ALL|ANY] <cond> [AND|OR <cond>]*]
    <label>:
    <instruction>
    .word <u32>                ; сырое слово (0x... или decimal)
END
```

- Мнемоники, `R0..R15`, каналы и scan-виды регистронезависимы; метки
  регистрозависимы (`[A-Za-z_][A-Za-z0-9_]*`, до 64 символов, в пределах гена).
  `WHEN`: до 4 условий, источник `CHANNEL` или `ACTIVE:<gene index>`, операторы
  `< <= > >= == !=`, порог Q16.16; смешивать `AND`/`OR` нельзя. По умолчанию
  `PRIORITY=0`, `COST=0`, пустой промотор всегда истинен.
- Каналы и scan-виды принимаются по именам (`NUTRIENTS`, `ENERGY`, ..., `KIN`;
  scan `NEIGHBORS`, `KIN`, `NEAREST_DIST`, `NEAREST_DIR`, `SIGNAL`, `DANGER`,
  `FOOD`, `EMPTY`, `KIN_MAX`, `KIN_COUNT`, `KIN_NEAREST_DIST`,
  `KIN_NEAREST_DIR`, `NONKIN_NEAREST_DIST`, `NONKIN_NEAREST_DIR`, `KIN_AVG`,
  `KIN_STRANGER_MIN`) или числом `0..15`; полные списки — `Channel::ALL`/
  `ScanChannel::ALL` в `isa.rs`.
- Синтаксис следует таблице §2: `ADD Rd, Ra, Rb`; `CMP Ra, Rb`; `LOAD Rd,
  [Rbase + off]` / `POOL[idx]` / `#imm`; `STORE Rsrc, [Rbase + off]`; `SENSE
  CHANNEL -> Rd`; `GRADIENT CHANNEL -> Rd`; `SCAN KIND -> Rd`; `RECEIVE slot ->
  Rd`; `ABSORB CHANNEL, Ramount`; `CONVERT Ramount, FROM, TO`; `TRANSFER Ramount,
  Rtarget, SUBSTANCE`; `EXPRESS gene|index`; `SILENCE gene|index`; `INTEGRATE
  locus`; `JMP label|target`.
- Псевдоинструкции: где ожидается регистр, допустим Q16.16-литерал (`CMP R0,
  20`, `THRUST 0.8`, `ABSORB NUTRIENTS, 5`). Ассемблер выбирает свободный
  регистр (наименьший, не упомянутый в теле гена) и вставляет перед инструкцией
  `LOAD #imm` (целое в знаковых 14 битах) или `LOAD POOL[idx]` (константа
  добавляется/переиспользуется); `LOAD Rd, <literal>` разворачивается так же.
  Нехватка регистров — ошибка. `INC Rd`/`DEC Rd` с одним операндом означают
  `rd=ra`. `EXPRESS/SILENCE <имя>` требуют уникального имени гена.
- **Кассета `PHN1` (VIT-82/85).** `NONCODING PHN1 ...` — читаемая форма
  23-байтной кассеты фенотипа в начале `noncoding`; поля необязательны
  (по умолчанию `0`), порядок свободный. `WARM/COOL/DARK/SAT/WALL/WAVINESS`
  принимают Q16.16-литерал в `[0, 1]` и кодируются каноническим Q0.16-локусом
  (`0 → 0`, `1.0 → 65535`), `SHAPE` — именем или `0..=4`, `PARAM` — сырым
  `u16` (decimal/`0x...`). Директива не исполняется GeneVM и не влияет на
  ISA/исполнение; layout, `PhenotypeV1` и `phenotype_digest` определены в
  [04-cell-and-genevm.md](04-cell-and-genevm.md) §4.11 и
  [research/genome-visual-phenotype.md](research/genome-visual-phenotype.md).
  Дизассемблер печатает каноническую кассету как `NONCODING PHN1 ...` с
  точными Q16.16-значениями, а хвостовые байты после 23 байт — отдельной
  строкой `NONCODING <hex>`; невалидная/неканоническая кассета печатается
  hex-строкой целиком.
- **Кассета `KIN1` (VIT-157).** 22 байта в `noncoding`: `"KIN1"`, `version=1`,
  `flags=0`, `8 × u16 LE` нейтральных аллелей. Канонически размещается в
  offset `0`, либо сразу после 23-байтной `PHN1` (`PHN1 || KIN1 || tail`);
  невалидная/отсутствующая кассета не ошибка, а fallback на surface Jaccard.
  Читаемая форма `NONCODING KIN1 <a0> ... <a7>` не вводится: используется
  `NONCODING PHN1 ...` (при наличии) и/или raw `NONCODING <hex>`. Обычные
  мутации сохраняют `KIN1`; `mutate_kin1_locus` меняет один аллель; crossover
  смешивает аллели при `KIN1` у обоих родителей, а HGT (`EXCHANGE`) переносит
  кассету целиком реципиенту без `KIN1` или заменяет непрерывный блок аллелей
  (мозаика). `offspring.kin_mutation_probability_ppm` (default `5000`)
  перенаправляет часть вертикальных мутаций на `KIN1`. Snapshot v2 хранит
  `WorldConfigV2.kin` в аддитивном extension v11 (при не-дефолтном пороге или
  ppm); в `state_hash` — доменные блоки `0x4b`/`0x59` только при не-дефолте.
- Дизассемблер печатает канонический текст (цели переходов — метки `L<n>:`,
  неканонические/неизвестные слова — `.word 0x........`); для валидного генома
  `assemble(&disassemble(&g)) == g` и VGEN-байты совпадают.

## 8. Версионирование и известные расхождения
`ISA_VERSION = 1`, `VGEN` magic + `format_version = 1 или 2` +
`isa_version = 1`, `OPCODE_COUNT = 45`. ISA v2 (opcode `45..49`) — только
проект [isa-v2.md](isa-v2.md) и диспозиция
[ADR-0023](adr/0023-protocol-vm-v2-candidates-disposition.md); в v1 эти номера
остаются неизвестными (faulting NOP). VGEN v2 (ADR-0018) сохраняет тело v1 и
добавляет после генов блок `MUT1`: version u16, `fidelity_q16` u32,
`crossover_weight` u16, `weights[9]` u16. Каноническое кодирование: геном без
явного локуса (`mutator == None`) пишется как v1 с прежними байтами/хешами;
`Some(locus)` — как v2. `Genome::decode` читает обе версии; явная миграция —
`Genome::migrate_v1_to_v2` (v1→v2 с default-locus), strict v1-декодер —
`Genome::decode_v1`. Номера `0..44` стабильны и не переиспользуются; новые
opcode — только с номером `>= 45`, отдельным ADR, версией ISA и явной миграцией;
несовместимая версия в `Genome::decode` даёт явную ошибку. Неизвестные opcode
`45..63` сохраняются в геноме и исполняются как faulting NOP.

- **SpecGap (docs/13 §13.6 vs vm.rs).** Документ говорит, что `EXPRESS` уже
  активного и `SILENCE` уже silenced гена дают `InvalidOperand`; текущий `vm.rs`
  считает in-range операцию идемпотентной (без fault, намерение эмитится).
  Вопрос зафиксирован case-ом `express_silence_idempotent_policy`; до решения
  docs/13 или кода действует описание §2/§5.
- **Уточнение адресации.** В docs/04 и docs/13 адрес кратко описан как
  `base_reg + imm14`; нормативно в коде берётся целая часть Q16.16:
  `(R[ra] >> 16) + signed imm14` (§3).

## 9. Тест-векторы и conformance harness
Векторы `V01–V11` из `big_research.md` писались под отклонённую C1; адаптация
под 45-op ISA (`T01–T10`) закреплена в `crates/vitagene-genevm/tests/genevm_tests.rs`
и в `vitagene_genevm::conformance` (`cargo test -p vitagene-genevm --test conformance`):

| Вектор | Проверка | Conformance case |
| --- | --- | --- |
| T01 | Пул/малые иммедиаты и `ADD` Q16.16 | `constants_and_add_q16` |
| T02 | `CMP` + `JLT`/`JGE` (взято/не взято) | `cmp_jumps_lt_ge` |
| T03 | Равенство и `JEQ`/`JNE` (`JZ`→`JEQ`) | `cmp_jumps_eq_ne` |
| T04 | `DIV` на 0 → 0 + `DivisionByZero` | `div_by_zero_fault` |
| T05 | Последнее слово RAM (word 15, LE) | `last_ram_word_store_load` |
| T06 | OOB RAM без изменения состояния | `oob_load_store_no_change` |
| T07 | Нехватка топлива без долга | `low_fuel_stops_no_debt`, `zero_fuel_no_activation` |
| T08 | Бюджет 32 и перезапуск с IP 0 | `budget_32_loop_stop`, `jmp_back_loop` |
| T09 | Неизвестный opcode и неверный переход | `unknown_opcode_faulting_nop`, `invalid_jump_fault` |
| T10 | `SKIP` и `HALT` только текущего гена | `skip_semantics`, `halt_current_gene_only` |

Граничные случаи там же: `encoding_word_layout`/`encoding_load_store_words`
(кодирование, режимы `LOAD`); `mul_rounding_ties`, `mul_saturation`,
`div_truncation_negative`, `div_saturation`; `arithmetic_sub_min_max`,
`logic_and_or_not`; `invalid_load_store_operands`,
`express_silence_invalid_operand`, `express_silence_epigenome_timing`;
`fault_counter_and_last_fault_persist`; `activation_expression_cost`;
`trace_ring_buffer`, `breakpoint_pause_resume`; `action_intent_operand_mapping`,
`sense_scan_gradient_inputs`; `isa_descriptors_and_costs`. Ожидаемый итог:
`33 total, 32 pass, 0 fail, 1 spec_gap` (SpecGap печатается тестом; см. §8).

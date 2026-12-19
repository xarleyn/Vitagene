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
| 2 | `NEAREST_DIST` | расстояние до ближайшего любого соседа; `0` — валидный sentinel «соседей нет», не fault |
| 3 | `NEAREST_DIR` | направление на ближайшего любого соседа (16 направлений `DIVISION_DIRECTIONS`) |
| 4 | `SIGNAL` | локальный сэмпл поля `Signal` |
| 5 | `DANGER` | локальный сэмпл поля `Toxins` |
| 6 | `FOOD` | локальный сэмпл поля `Nutrients` |
| 7 | `EMPTY` | зарезервировано/читается как `0` |
| 8 | `KIN_MAX` | максимальное `r` среди соседей в радиусе; `0`, если соседей нет |
| 9 | `KIN_COUNT` | число соседей с `r >= threshold`, `count * 65536` |
| 10 | `KIN_NEAREST_DIST` | расстояние до ближайшего kin; `0`, если kin нет |
| 11 | `KIN_NEAREST_DIR` | направление на ближайшего kin (как `NEAREST_DIR`; `0`, если нет) |
| 12 | `NONKIN_NEAREST_DIST` | расстояние до ближайшего non-kin (`r < threshold`); `0`, если нет |
| 13 | `NONKIN_NEAREST_DIR` | направление на ближайшего non-kin (как `NEAREST_DIR`; `0`, если нет) |
| 14 | `KIN_AVG` | среднее `r` по соседям (`sum / count`, целочисленно); `0`, если соседей нет |
| 15 | `KIN_STRANGER_MIN` | минимальное `r` среди соседей (`0..65536`); `65536` (`1.0`), если соседей нет |

- Радиус kin-слотов и `NEAREST_*`/`KIN` — `mechanics.surface_sensor_radius`
  (default `6.0` wu). Один локальный проход по пространственному индексу на
  клетку, O(числа соседей), без глобального скана; tie-break по
  `(distance_sq, CellId)`.
- `KIN`/`NEAREST_*` и слоты `8..15` заполняются в `Ruleset::Ecology`; в
  `Ruleset::Legacy` поверхностные слоты читаются как `0` (включая
  `KIN_STRANGER_MIN`), как и раньше. При отсутствии таблицы маркеров `r = 0`
  для каждого соседа.
- Если в `surface_sensor_radius` нет соседей: `NEAREST_DIST = 0`,
  `KIN_NEAREST_DIST = 0`, `NONKIN_NEAREST_DIST = 0`, `KIN_MAX = 0`,
  `KIN_COUNT = 0`, `KIN_AVG = 0`, `KIN_STRANGER_MIN = 65536`. `0` у дистанций —
  валидный sentinel, а не fault.

**Селектор партнёра.** `DIGEST`, `PUNCTURE`, `ATTACH`, `DETACH`, `TRANSFER` и
`EXCHANGE` принимают Q16.16-селектор, кодирующий ранг и флаги:

```text
selector = (rank << 16) | flags          ; rank >= 0, flags в младших 16 битах
flags bits[2:0]:
  0 = Any          — текущее поведение (ранг по (distance_sq, CellId))
  1 = KinOnly      — только кандидаты с r >= threshold, rank по списку
  2 = NonKinOnly   — только кандидаты с r < threshold, rank по списку
  3 = ClosestKin   — ближайший kin (то же, что KinOnly с rank=0; rank игнорируется)
  4 = MostDifferent— минимальное r среди кандидатов; tie-break (distance, CellId)
bits[15:3] должны быть 0; неизвестный mode > 4 отклоняет действие.
```

Кандидаты — живые клетки в `mechanics.partner_search_radius`, упорядоченные
`(distance_sq, CellId)`; для `DETACH`/`TRANSFER` только связанные партнёры, для
`ATTACH` в Ecology — только ещё не связанные. Отрицательный селектор, ненулевые
резервные биты или неизвестный режим отклоняют действие без паники (как
невалидный/out-of-range селектор). `flags = 0` даёт байт-в-байт прежнее
поведение. Пример kin-aware хищника:

```asm
GENE Hunt PRIORITY 30
    SCAN KIN -> R1                  ; сходство с ближайшим соседом (0..1)
    SCAN KIN_MAX -> R2              ; максимальное родство рядом
    SCAN NONKIN_NEAREST_DIST -> R3  ; ближайший чужой
    CMP R3, 0
    JEQ Exit                        ; чужих рядом нет
    ; selector = (0 << 16) | NonKinOnly(2) = raw 2
    LOAD R4, 0.000030517578125
    LOAD R5, #1                     ; доза DIGEST
    DIGEST R4, R5                   ; rank 0 среди non-kin
    HALT
Exit:
    HALT
END
```

`ATTACH` с `flags = KinOnly (1)` строит связи только со своими,
`EXCHANGE NonKinOnly (2)` — HGT с чужими. Если подходящих кандидатов нет,
действие отклоняется как обычно.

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

# vitagene-genome

**Слой:** L1 · **Статус:** реализовано (этап 2)

Неизменяемые геномы, байткод ISA v1, интернирование и мутации.

## Ответственность

- Канонический бинарный формат генома `VGEN` v1 (format 1, ISA v1) с генами,
  промоторами, пулом констант и необязательным некодирующим регионом, а также
  аддитивный `VGEN` v2 (format 2) с блоком mutator locus `MUT1`
  (`fidelity_q16`, `crossover_weight`, девять весов мутаций). VGEN v1 читается
  без изменений; явная миграция — `Genome::migrate_v1_to_v2`; директива
  ассемблера — `MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 × u16>`.
- ISA v1: 32-битные инструкции, 16 регистров, 14-битное поле `imm14`
  (знаковое или беззнаковое в зависимости от opcode). В таблице
  [`docs/04-cell-and-genevm.md`](../../docs/04-cell-and-genevm.md) перечислены
  45 именованных инструкций; реализованы все 45.
- Content-addressed интернирование (`GenomeStore`) по BLAKE3 (256 бит),
  дедупликация, экспорт/импорт снапшотов с сохранением `GenomeId`.
- Ассемблер/дизассемблер с метками, комментариями (`;`, `//`), псевдоинструкциями
  (`THRUST 0.8`, `CMP R0, 20`, `ABSORB NUTRIENTS, 5`) и диагностикой с номерами
  строк. Для псевдоинструкций ассемблер выбирает свободный scratch-регистр,
  не упомянутый в гене, и разворачивает литерал в `LOAD` + регистровую форму.
- Безопасные мутации: point, substitution, insertion, deletion, duplication
  (gene/segment), inversion, translocation, regulatory, crossover, fragment
  exchange / HGT, genome duplication. Детерминированный RNG —
  `MutationRng`, `SplitMix64`, `FnRng`.

## Границы

- Геном неизменяем; мутация создаёт новый геном.
- Клетки не хранят копии генома — только `GenomeId`.
- Мутатор не паникует и возвращает валидный геном в допустимых пределах.
- Нет `unsafe` и плавающей точки в авторитетных данных.

Спецификация: [docs/04-cell-and-genevm.md](../../docs/04-cell-and-genevm.md),
[ADR-0003](../../docs/adr/0003-content-addressed-genomes-and-genevm.md).

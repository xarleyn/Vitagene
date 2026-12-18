# vitagene-genome

**Слой:** L1 · **Статус:** заглушка (этап 0)

Неизменяемые геномы, байткод и мутации.

## Ответственность

- Канонический бинарный формат генома и версия ISA.
- Content-addressed интернирование (BLAKE3) и выдача `GenomeId`.
- Ассемблер/дизассемблер, сборка/разбор генов и пула констант.
- Безопасные мутации всех типов (point, substitution, insertion, deletion,
  duplication, inversion, translocation, crossover, regulatory, HGT, genome duplication).

## Границы

- Геном неизменяем; мутация создаёт новый геном.
- Клетки не хранят копии генома — только `GenomeId`.
- Мутатор не паникует и возвращает валидный геном в допустимых пределах.

Спецификация: [docs/04-cell-and-genevm.md](../../docs/04-cell-and-genevm.md),
[ADR-0003](../../docs/adr/0003-content-addressed-genomes-and-genevm.md).

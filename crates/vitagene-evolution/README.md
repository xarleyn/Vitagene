# vitagene-evolution

**Слой:** L3 · **Статус:** минимальная реализация (вертикальный срез этапа 1)

Репликация, наследственность и отбор. В текущей волне крейт содержит
минимальный детерминированный помощник размножения для планировщика; полные
mutation profile, copy-fidelity/mutator locus (VGEN v2), HGT и crossover —
следующие этапы.

## Реализовано

- `OffspringConfig { mutation_enabled, mutation_rate_ppm }` (default: мутации
  выключены; `with_mutation(ppm)`, `no_mutation()`, `validate()`).
- `reproduce_genome(store, parent_id, config, rng: &mut Pcg32) -> Result<OffspringGenome, EvolutionError>`:
  - при выключенной мутации или `rate == 0` возвращает `GenomeId` родителя
    без изменения байтов и **не продвигает** RNG-поток;
  - иначе берёт `next_bounded_u32(1_000_000)` (при `rate == 1_000_000` — без
    вероятностного броска), выбирает вид из `MutationKind::ALL`, применяет
    `Genome::mutate` через `FnRng`-адаптер и интернирует результат
    `GenomeStore::intern_genome` (дедупликация по BLAKE3-digest);
  - родительский геном не изменяется; `OffspringGenome { genome_id, mutated,
    mutation_kind }` сообщает, изменился ли геном и какой вид мутации применён.
- `lineage_mutation_kind(MutationKind) -> vitagene_lineage::MutationKind` —
  отображение в словарь DAG-линии (`Duplication -> DuplicationSegment`).
- `EvolutionError`: `InvalidMutationRate`, `UnknownParentGenome`,
  `GenomeStore(StoreError)`.

## Границы

- Крейт не владеет состоянием: геномы живут в `GenomeStore` вызывающего
  (симуляция хранит один stateful `Pcg32`-поток мутаций в состоянии и хеше).
- Нет фитнес-функций «под вид» и прямой мутации мира.
- Селекция, HGT/crossover как события, стоимость точности репликации и
  наследуемые параметры мутационного аппарата — не реализованы в этой волне.

## Тесты

`cargo test -p vitagene-evolution` — детерминизм при одинаковом RNG-состоянии,
неизменность родителя, включение/выключение мутаций, typed-ошибки, покрытие
маппинга видов мутаций.

Спецификация: [docs/04-cell-and-genevm.md](../../docs/04-cell-and-genevm.md),
[docs/07-evolution-analytics.md](../../docs/07-evolution-analytics.md).

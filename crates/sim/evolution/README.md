# vitagene-evolution

**Слой:** L3 · **Статус:** VGEN v2 mutator locus / copy fidelity реализованы (VIT-111)

Репликация, наследственность и отбор. Крейт содержит детерминированный помощник
размножения для планировщика с наследуемым из генома спектром мутаций, copy
fidelity и crossover-hook.

## Реализовано

- `OffspringConfig { mutation_enabled, mutation_rate_ppm,
  fidelity_cost_per_full_raw }` (default: мутации выключены, стоимость точности
  `DEFAULT_FIDELITY_COST_PER_FULL_RAW = 32u`; `with_mutation(ppm)`,
  `no_mutation()`, `validate()`).
- Мутационный локус берётся из генома (`Genome::effective_mutator_locus`):
  девять весов `MutationKind::ALL` и `crossover_weight`; copy fidelity
  `fidelity_q16` масштабирует вероятность
  `floor(rate_ppm * (65536 - fidelity_q16) / 65536)` и даёт измеримую
  стоимость деления `fidelity_cost_raw` (в `OffspringGenome`).
- `reproduce_genome(store, parent_id, config, rng: &mut Pcg32) -> Result<OffspringGenome, EvolutionError>`:
  - при выключенной мутации, `rate == 0` или эффективной ставке `0`
    возвращает `GenomeId` родителя без изменения байтов и **не продвигает**
    RNG-поток;
  - иначе выполняет probability draw (`next_bounded_u32(1_000_000)`, при
    эффективной ставке `1_000_000` — без броска), один
    `next_bounded_u32(total)` для выбора вида по весам локуса, применяет
    `Genome::mutate` через `FnRng` и интернирует результат
    `GenomeStore::intern_genome`;
  - legacy VGEN v1 default-locus (`weights = [1;9]`, crossover `0`, fidelity
    `0`) воспроизводит прежнее равномерное поведение и RNG-поток байт-в-байт;
  - `OffspringGenome { genome_id, mutated, mutation_kind, crossover_used,
    fidelity_cost_raw }` + `lineage_kind()`.
- `reproduce_genome_with_crossover(store, parent_id, donor_id, config, rng)`
  включает вес crossover-hook; при срабатывании вызывает
  `Genome::mutate_crossover` и наследует локус первичного генома.
- `lineage_mutation_kind(MutationKind) -> vitagene_lineage::MutationKind` —
  отображение в словарь DAG-линии (`Duplication -> DuplicationSegment`,
  crossover -> `Crossover`).
- `EvolutionError`: `InvalidMutationRate`, `InvalidFidelityCost`,
  `UnknownParentGenome`, `UnknownDonorGenome`, `EmptyMutationSpectrum`,
  `GenomeStore(StoreError)`.

## Границы

- Крейт не владеет состоянием: геномы живут в `GenomeStore` вызывающего
  (симуляция хранит один stateful `Pcg32`-поток мутаций в состоянии и хеше).
- Нет фитнес-функций «под вид» и прямой мутации мира.
- Mutation exponent/несколько локусов и рекомбинация локуса в crossover — не
  реализованы; crossover/HGT наследуют локус первичного генома.

## Тесты

`cargo test -p vitagene-evolution` — детерминизм, legacy-совместимость,
различия частот/спектра по локусу и fidelity, точная карта весов, стоимость
точности, crossover-hook, наследование через поколения, typed-ошибки.

Спецификация: [docs/04-cell-and-genevm.md](../../../docs/04-cell-and-genevm.md),
[docs/07-evolution-analytics.md](../../../docs/07-evolution-analytics.md),
[ADR-0018](../../../docs/adr/0018-vgen-v2-mutator-locus.md).

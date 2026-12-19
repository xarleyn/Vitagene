# ADR-0017. Конъюгация и crossover через `EXCHANGE`/`INTEGRATE`, ремап HGT-пула и повторные события линии (VIT-112)

**Статус** — Accepted. 19 декабря 2026 года, VIT-112.

> Номер `0017` выбран потому, что `0016` уже занят принятым
> [ADR-0016](0016-detachable-genome-editor-window.md); нумерация не меняется.

## Контекст

- `vitagene-genome` уже содержит `mutate_crossover` и
  `mutate_fragment_exchange`, а VIT-111 добавил наследуемый mutator locus
  (`crossover_weight`) и `reproduce_genome_with_crossover`, но scheduler их не
  использовал в конъюгации.
- `handle_integrate`/`splice_hgt_genome` копировали ген донора без ремаппинга
  константного пула и gene-ссылок: `LOAD Rd, POOL[0]` донора после `INTEGRATE`
  читал `POOL[0]` реципиента или давал `InvalidAddress`.
- `LineageGraph::add_mutation` отклонял повторный `GenomeId`, а scheduler
  записывал вертикальную мутацию только при `!lineage.contains(genome_id)`,
  теряя отдельные `LineageEventId` при конвергенции и повторном HGT.
- ISA v1 (45 опкодов) и совместимость golden-хешей/снимков должны сохраняться.

## Решение

### A. Ремап одного донорского гена и события линии

1. **Ремап владеет `vitagene-genome`.** Публичные
   `integrate_donor_gene(recipient, donor, locus)` и
   `remap_donor_gene_at(recipient, donor, donor_gene_index, target_index, insert)`
   детерминированно выбирают донорский ген и слот вставки/замены, переносят
   константы `LOAD Rb=1` в пул реципиента (дедупликация/дозапись; при полном
   пуле без совпадения интеграция отвергается вместо подмены индекса),
   переназначают `EXPRESS`/`SILENCE` и промоторные `ACTIVE:` ссылки в
   пространство индексов результата, сдвигают ссылки существующих генов при
   вставке и валидируют итоговый геном. Входные `recipient`/`donor` не
   изменяются. Mutator locus наследуется от реципиента (локус донора не
   переносится); legacy v1 остаётся v1. Scheduler вызывает только эту функцию.
2. **Повторные события.** `LineageGraph::add_mutation` больше не отвергает
   существующий `GenomeId`: каждая запись получает уникальный
   `LineageEventId`; `record()` возвращает самое раннее вхождение, а
   `records_for_genome()` — все. `birth_depth` вычисляется как
   `max(depth вертикальных родителей) + 1`; HGT-рёбра (`HorizontalTransfer`)
   не вертикальны и глубину не увеличивают (HGT-трансфер с вертикальным
   реципиентом даёт `depth(recipient)+1`, глубина донора игнорируется).
   Scheduler пишет событие для каждого мутировавшего рождения и каждого
   `INTEGRATE`, даже если геном уже интернирован.
3. **Snapshot/state_hash.** Секция `LineageStateV2` уже кодирует
   `event_id`, `edges` и повторные `genome_id` (строгий порядок по `event_id`).
   `state_hash` дополнен domain-separated блоком `0x4c` только когда есть
   повторные вхождения `GenomeId` или `Crossover`-рёбра/события; legacy-хеши
   одиночных событий не меняются.

### B. Конъюгация/crossover без изменения ISA v1

- **Путь через существующие опкоды.** Новый опкод `>=45` не вводится: два
  родителя соединяются через `EXCHANGE` (выбор партнёра, контакт,
  surface-совместимость, стоимость обмена) и `INTEGRATE` (стоимость
  интегрирования). ISA v1 семантика и golden-тесты неизменны.
- **Additive конфигурация.** `SimConfig.conjugation: ConjugationConfig`
  (`enabled = false`, `crossover_cost_raw = 256` raw по умолчанию). При
  `enabled = false` поведение, счётчики, хеши и снимки байт-в-байт прежние.
- **Геномный gate.** Когда конфигурация включена и у обоих родителей
  эффективный VGEN v2 mutator locus имеет `crossover_weight > 0`, `INTEGRATE`
  выполняет облигатный crossover: `vitagene-evolution::
  recombine_genomes_with_crossover` вызывает примитив VIT-111
  `Genome::mutate_crossover(parent, donor, rng)` с тем же stateful
  `Pcg32`-потоком `STREAM_MUTATION` (без скрытого RNG и без вероятностного
  броска деления). Иначе сохраняется одиночная HGT-интеграция гена.
- **Стоимость и аудит.** `EXCHANGE`/`INTEGRATE` списывают свои стоимости через
  `spend_action_energy` в `heat_raw`; crossover дополнительно списывает
  `crossover_cost_raw` туда же. Audit остаётся `balanced` (нет бесплатной
  энергии).
- **Линия и наблюдаемость.** Потомок получает `MutationKind::Crossover` с двумя
  вертикальными рёбрами `EdgeKind::Crossover` к обоим родителям и
  `birth_depth = max(depth(recipient), depth(donor)) + 1`. Добавлены счётчики
  `conjugation_crossovers`, `conjugation_energy_spent_raw` и ephemeral
  `CapturedConjugation` в `TickCapture`.
- **Snapshot v2.** Аддитивные расширения: `WorldConfigV2.conjugation`
  (extension v7), `SchedulerStateV2.conjugation: Option<SchedulerConjugationV2>`
  (extension v6) и блок `0x58` в `state_hash` — только при не-default
  конфигурации/ненулевых счётчиках. Restore/continuation дают тот же
  `state_hash`.

## Последствия и границы

- Вирусы, иммунитет, вертикальный HGT и новые opcode не входят в задачу.
- `Genome::mutate_crossover` — существующий примитив VIT-111; при крайних
  точках разреза он может не взять гены из обоих родителей, поэтому тесты
  фиксируют детерминированный seed, дающий смешанного потомка; поведение
  разреза не менялось.
- Конъюгация расходует `STREAM_MUTATION`; состояние потока входит в snapshot и
  `state_hash`, поэтому restore/replay детерминированы.
- `state_hash`/snapshot по умолчанию (без нового конфига, повторных событий и
  Crossover-рёбер) остаются прежними.

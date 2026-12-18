# vitagene-lineage

**Слой:** L3 · **Статус:** реализовано (foundation + typed DAG, 18 тестов)

История происхождения и мутаций.

## Ответственность

- DAG происхождения с типизированными рёбрами `LineageEdge` / `EdgeKind`:
  вертикальные (`VerticalMutation`, `Replication`, `Crossover`) и
  невертикальные (`HorizontalTransfer`, `UserInjection`).
- Записи мутаций: `LineageEventId` (идентификатор вхождения, различает
  повторное независимое возникновение одного `GenomeId`), `genome_id`,
  вертикальные родители `parent_genome_ids`, полный список типизированных
  `edges`, тип мутации, тик, клетка/линия, `birth_depth`, судьба,
  опциональный digest.
- Глубина рождения: основатель/root/injection = 0; вертикальный потомок =
  `max(глубина вертикальных родителей) + 1`; HGT-фрагменты и
  `UserInjection`-рёбра глубину **не увеличивают**; HGT-only запись имеет
  глубину 0. `add_hgt_transfer` добавляет вертикального реципиента и
  HGT-доноров; `add_mutation` для `HorizontalTransfer` создаёт HGT-only
  запись (глубина 0).
- Запросы: вертикальные и все родители/дети/потомки, входящие рёбра и
  `LineageEventId`-выборки; канонический экспорт/импорт записей с рёбрами и
  валидацией рёбер, родителей, глубин, циклов и уникальности событий.
- Демографические метрики линий (`GenerationStats`): `median: Option<Fx>`
  для совместимости и точная удвоенная медиана `median_x2: Option<u64>`
  (`lower + upper` для чётного `n`, `2 * middle` для нечётного) без
  насыщения Q16.16; `p95`, `max`, `median_floor`.

## Границы

- Не влияет на симуляцию/отбор (кроме сохранённых milestone-детекторов).
- Классификация «видов» — аналитическая, в `vitagene-analytics`/UI, не здесь.
- Родители checkpoint-ов — отдельная сущность от линии происхождения клеток.
- DTO `LineageRecordV1`/протокольные схемы v2 — вне этого крейта (отдельный
  слой `vitagene-protocol`).

Спецификация: [docs/07-evolution-analytics.md](../../docs/07-evolution-analytics.md),
[docs/persistence-spec.md](../../docs/persistence-spec.md).

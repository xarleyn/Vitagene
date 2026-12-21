# vitagene-world

**Слой:** L1 · **Статус:** реализовано (foundation, 38 тестов)

Данные мира и пространственные структуры.

## Ответственность

- Границы и топология мира (тор/стены), чанки.
- Пространственный индекс (uniform grid / spatial hash), запрет O(N²).
- Хранение сеток полей и стабильных ID сущностей мира; сериализация через snapshot-адаптеры.
- Классификация каналов для материального аудита v1 (ADR-0009 и поправка
  VIT-113): `FieldChannel::is_matter()` / `is_non_matter()`,
  `MATTER_CHANNELS` (`Nutrients`, `Toxins`) и `NON_MATTER_CHANNELS` (`Light` —
  внешняя энергия, `Temperature` — физическое состояние, `Oxygen` /
  `CarbonDioxide` — резервные газовые состояния вне реестра Matter v1,
  `Signal` — информация; исключены из материального аудита политикой v1).
  `FieldStorage::totals_raw_for` / `total_raw_matter` и
  `FlowField::max_abs_component` дают детерминированные суммы и максимум
  компоненты течения для CFL-проверки химии.

## Границы

- Не содержит поведенческой логики видов/клеток.
- Не зависит от UI/GPUI и способа рендеринга.
- Производные индексы перестраиваются при restore и не сохраняются «как есть».

Спецификация: [docs/03-world-chemistry-metabolism.md](../../../docs/03-world-chemistry-metabolism.md).

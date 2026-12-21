# vitagene-chemistry

**Слой:** L2 · **Статус:** реализовано (foundation, 28 тестов)

Химические и физические поля мира.

## Ответственность

- Диффузия, адвекция, распад и реакции полей (свет, температура, nutrients,
  токсины, O₂/CO₂, сигналы, течения).
- Двойная буферизация чанков/тайлов, обновление на кратных частотах (по умолчанию 20 Гц).
- Аудит сохранения вещества в полях, источниках и стоках.
  `StepReport::matter_audits()` и `matter_is_conserved()` дают материальный
  срез v1 (только каналы `FieldChannel::is_matter()`: `Nutrients`, `Toxins`);
  `StepReport::audits` сохраняет полный отчёт по всем каналам, включая
  `Light`, `Temperature`, `Oxygen`, `CarbonDioxide`, `Signal`, которые не
  входят в материальный аудит (ADR-0009 и поправка VIT-113).
- Проверка устойчивости: `ChemistryConfig::validate()` проверяет диапазоны
  коэффициентов, а `ChemistryConfig::validate_with_flow` /
  `Chemistry::validate_for_world` — совместное CFL-условие
  `diffusion_rate(c) + 4 * advection_strength * max_abs_flow_component <= 1`
  для каждого канала (равенство допустимо). `update_fields` / `Chemistry::step`
  CFL не проверяют; для проверяемого шага есть `update_fields_checked` /
  `Chemistry::step_checked` (ошибка `ChemistryError::CflViolation` без мутации
  мира и стоков). Планировщик проверяет условие при настройке мира/течений.

## Границы

- Реакции задаются данными конфига, а не классами организмов.
- GPU-ускорение (`vitagene-gpu`) опционально; эталон — CPU.
- Не знает о UI и рендеринге.

Спецификация: [docs/03-world-chemistry-metabolism.md](../../../docs/03-world-chemistry-metabolism.md).

# vitagene-headless

**Приложение:** headless CLI · **Статус:** заглушка (этап 0)

Полноценный клиент ядра без UI и GPU-рендеринга: сценарии, пакетные эксперименты,
checkpoint-операции, replay и бенчмарки.

## Ответственность

- Запуск мира/сценария с `--seed`, `--ticks`, конфигом и сохранение результатов.
- Команды персистентности (появятся на этапах 4–8): `save`, `checkpoints list`,
  `restore --fork`, `export`/`import .vgs`, `verify`, `gc --dry-run`.
- Directed evolution, серии seed-ов, выгрузка метрик в Parquet.
- Не зависит от `gpui` и `apps/desktop`.

## Текущее состояние

`src/main.rs` печатает заглушку и `Tick(0)` из `vitagene-core`. Симуляция,
CLI-парсинг и персистентность появятся по дорожной карте
([docs/08-roadmap-and-quality.md](../../docs/08-roadmap-and-quality.md)).

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md) (раздел 12).

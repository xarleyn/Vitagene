# tests

Интеграционные и golden-тесты уровня репозитория (юнит-тесты живут в крейтах).
Появятся вместе с кодом.

Обязательные направления:

- **Детерминизм/replay:** один seed+конфиг → одинаковый state hash; разное число
  потоков не меняет результат в reference mode; save N → continue M → restore N →
  run M → тот же hash.
- **Баланс:** сохранение массы по материальным ресурсам и энергии; нет бесплатных действий.
- **GeneVM:** property/fuzz-тесты декодера и мутатора (любые байты безопасны).
- **Персистентность:** golden-фикстуры `.vgo`/`.vgs`, повреждённые входы, crash
  injection, retention/quota/pins, миграции и отказ downgrade.
- **UI:** GPUI smoke-тесты (`test-support`) и golden `ViewFrame`.

См. [docs/08-roadmap-and-quality.md](../docs/08-roadmap-and-quality.md) (раздел 8.3) и
[docs/protocol/save-format-v1.md](../docs/protocol/save-format-v1.md) (раздел 6).

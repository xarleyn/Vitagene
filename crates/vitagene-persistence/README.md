# vitagene-persistence

**Слой:** L5 · **Статус:** заглушка (этап 0; реализация P0–P4)

Долговременное хранение миров, checkpoint-ы и ветвление.

## Ответственность

- CAS-хранилище объектов `.vgo` (BLAKE3 digest, Zstd-фрейм на объект, staging, fsync, atomic publish).
- Транзакционный SQLite-каталог (WAL, synchronous FULL): worlds, branches,
  checkpoints, tags, checkpoint_objects, objects, leases.
- Манифесты checkpoint-ов, атомарный commit, list/restore/verify, retention и GC.
- Portable `.vgs` export/import (индекс `VGIX`, footer `VGSEND01`), квоты и leases.

## Границы

- Потребляет snapshot DTO из `vitagene-protocol`; не знает про ECS-память, указатели,
  GPU-буферы, Rust-enum дискриминанты и производные кэши.
- Никогда не аппроксимирует восстановленное состояние и не удаляет pins молча.
- Не зависит от GPUI и крейтов симуляции.

Спецификация: [docs/persistence-spec.md](../../docs/persistence-spec.md),
[docs/protocol/save-format-v1.md](../../docs/protocol/save-format-v1.md),
[ADR-0005](../../docs/adr/0005-persistence-cas-and-vgs.md).

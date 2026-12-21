# Determinism/replay: команды, файлы, фикстуры

Канонические документы:
[docs/02-architecture.md](../../../../docs/02-architecture.md) §2.7,
[docs/persistence-spec.md](../../../../docs/persistence-spec.md) §10,
[ADR-0002](../../../../docs/adr/0002-headless-deterministic-simulation.md),
[ADR-0006](../../../../docs/adr/0006-simulation-contract.md),
[ADR-0010](../../../../docs/adr/0010-distribution-ready-invariants.md).

## Headless CLI

```sh
cargo run -p vitagene-headless -- --seed 42 --ticks 120
cargo run -p vitagene-headless -- --seed 42 --ticks 10000 --scenario assets/scenarios/<file>.json
cargo run -p vitagene-headless -- --bench --cells 1000 --ticks 30 --seed 42
```

Флаги (`apps/headless/src/main.rs`): `--seed`, `--ticks`, `--cells`, `--width`,
`--height`, `--max-cells`, `--genome`, `--scenario`, `--summary-every`, `--bench`.
Defaults: seed 42, 120 тиков (30 для bench), 8 founder-клеток, геном
`assets/genomes/reference/g0_phototroph.asm`. Сводка содержит audit, счётчики и
`state_hash`.

## Код и тесты

| Что | Где |
| --- | --- |
| `Simulation::state_hash` / `state_hash_hex` | `crates/runtime/scheduler/src/hash.rs` |
| Детерминизм/аудит scheduler | `crates/runtime/scheduler/src/tests.rs` |
| Replay-совместимость, `FirstDivergence` | `crates/runtime/replay/src/compat.rs` |
| Журнал внешних входов (`ReplayLog`, `JournalSegment`) | `crates/runtime/replay/src/journal.rs`, `input.rs` |
| DTO состояния/снапшота | `crates/runtime/protocol/src/{manifest,snapshot,dto}.rs` |
| Протокол шлюза v1 | `crates/runtime/protocol/src/sim/` |

Ключевые символы `compat.rs`: `DeterminismProfile` (`reference_cpu`,
`is_snapshot_only`), `ReplayCompatibility::compare`, `ReplayMode`,
`HashCheckCadence` (`DEFAULT_HASH_CHECK_INTERVAL_TICKS = 1000`),
`StateHashCheck`, `compare_state_hashes`, `find_first_divergence` →
`FirstDivergence { tick, expected_hash, actual_hash, phase, cell_id, field_id }`.
Важно: это первая несовпавшая *проверка* из списка, не обязательно первый
расходящийся тик.

Тесты scheduler: `tick_zero_is_materialized_initial_state_and_hash_is_stable`,
`deterministic_rerun_same_hash_and_different_seed_differs`,
`first_division_of_g0_phototroph_within_120_ticks_and_audit_closes`,
`g0_eight_cells_default_world_divides_by_tick_100_and_stays_balanced`,
`library_is_deterministic_with_populated_pending_state_hashes`.

## Команды проверки

```sh
cargo test -p vitagene-scheduler --offline
cargo test -p vitagene-replay --offline
cargo test -p vitagene-protocol -p vitagene-persistence --offline
cargo test --workspace
```

- Replay-тесты (`compat.rs`): `default_cadence_checks_every_1000_ticks`,
  `state_hash_checks_compare_ticks_and_hashes`,
  `find_first_divergence_reports_tick_and_hash_mismatch`.
- Golden-фикстуры протокола: `crates/runtime/protocol/tests/fixtures/`
  (`scheduler_state_v1.bin`, `rng_state_v1.bin`, `cell_page_v1.bin`,
  `manifest_v1.bin`, `world_config_v1.bin`, `sim_*.bin`), тест
  `tests/golden_and_fuzz.rs`.
- Golden-фикстуры персистентности:
  `crates/runtime/persistence/tests/fixtures/` (`world_config_v1.vgo`,
  `fixture_checkpoint.vgs`, `fixture_checkpoint.id`), тесты `golden_fixtures.rs`,
  `repository.rs`, `vgs.rs`.

## VIT-32

```sh
cargo test --locked -p vitagene-scheduler -p vitagene-physics --lib -- execution_plan --nocapture
```

Для 16 клеток G6 с seed 42 тест воспроизводит один журнал до тика 18
на 1/2/4/8 потоках штатного планировщика и тестовых пулов Rayon. На тике 9
восстанавливается снимок v2. В варианте с двумя пространственными разделами
потоки меняются половинами мира. Сравниваются хеши после фаз, снимки на
границах тиков, порядок обработки соседей и результатов GeneVM. Отдельный
тест проверяет обратный обход контактных пар в физике. Оба теста локальные.
Подробности в [§2.7](../../../../docs/02-architecture.md).

## Чего ещё нет (не заявлять как проверенное)

- **VIT-35**: Virtual Cluster harness (виртуальный транспорт, отдельный тестовый
  RNG, диагностика первого расхождения) — будущий бэклог.
- **VIT-34**: `StateRootHash` v2 / полнота схемы состояния — будущий ADR.
- **VIT-36**: local-first Research Grid — будущий бэклог; сейчас seed sweep
  выполняется вручную через headless.
- `JournalSegmentV1` — только внешние входы; durable-история событий клеток
  отклонена. `SimFrameV1` не входит в `state_hash`.

# GeneVM v1: что можно показать и где это лежит

Канонические контракты:
[docs/13-debugger-contract.md](../../../../docs/13-debugger-contract.md),
[docs/protocol/sim-protocol-v1.md](../../../../docs/protocol/sim-protocol-v1.md),
[docs/04-cell-and-genevm.md](../../../../docs/04-cell-and-genevm.md),
[ADR-0007](../../../../docs/adr/0007-isa-v1-kept-and-semantics.md).

## Что v1 реально показывает

- **Live-трасса завершённого тика** через `SubscribeTrace`/`GetTrace`
  (`TracePageV1`): `TraceEntryV1` с реальными полями `sequence`, `tick`,
  `cell_id`, `genome`, `gene_index`, `ip_before`, `instruction_word`,
  `flags_before/after`, `fuel_before/after`, `energy_before/after_q16_16`,
  `register_deltas` (≤32), `memory_deltas` (≤64), `intent` (только `u16` id),
  `fault` (только `u16` id). Лимиты: ≤16 клеток, ≤128 генов, кольцо
  16 384/262 144, `GetTrace` страницами; переполнение — `TraceDropped`.
- **Breakpoints v1:** `BreakpointSpecKindV1` — `GeneEntry`, `Ip`, `Opcode`,
  `RegisterChange`, `Fault`, `IntentFormed`, `DivisionOrDeath`; событие
  `BreakpointHit` (`breakpoint_id`, `cell_id`, `gene_index`, `ip`, `hit_tick`);
  останов только на границе завершённого базового тика.
- **Клетка (`GetCell` → `CellDetailsV1`):** `snapshot`, `cell_id`, `genome`
  (`GenomeRefV1`), `x/y/vx/vy/orientation/radius_q16_16`, `energy_q16_16`,
  `integrity_q16_16`, `phenotype_q16_16`, `age_ticks`, `birth_depth`,
  `bond_ids`. `GetCells` — пагинация/`bounds`.
- **Геном:** `GetGenome` (`GenomeResultV1`, проверка digest) и
  `DisassembleGenome` (`DisassemblyResultV1`); исходник ISA — 45 инструкций,
  VGEN v1, digest `BLAKE3("VGEG1" || isa_version || bytes)`.
- **События сессии:** `CellBorn`, `CellDied`, `BreakpointHit`,
  `TraceDropped`, `SimulationError`, `StateChanged` и др. (наблюдательный поток,
  не durable-история).

## Чего в v1 нет (показывать `Unavailable`, не 0 и не реконструировать)

- Запроса `GetCellVm` и VM-состояния в `CellDetailsV1`: регистры, память, флаги,
  IP, активный ген, `fuel`, faults, состояния генов/регуляции.
- Запросов `Sensors`/`SenseInputs` (Observer и Cell Perspective), `ActionResolution`
  (результат/причина/резервы намерения), `GetOrganism`, `GetLineage`,
  `GetAnalytics`, `GetMilestones`, `GetField`.
- В `TraceEntryV1`: `ip_after`, `budget_before/after`, полный `ActionIntent` и
  его payload, причина отказа промотора, hit count.
- Sandbox-команд, `SingleStep`/intra-instruction stepping, `Next VM Cycle`;
  `CapabilitiesV1::v1().supports_intra_instruction_step == false`.
- Условных breakpoints, watchpoints, genome-scope, hit-count лимитов.

## Файлы-ориентиры

| Что | Где |
| --- | --- |
| ISA v1 (45 op), лимиты VGEN | `crates/vitagene-genome/src/isa.rs`, `genome.rs`, `asm.rs` |
| VM, состояние, трасса, входы | `crates/vitagene-genevm/src/vm.rs`, `state.rs`, `trace.rs`, `config.rs`, `inputs.rs` |
| Trace/breakpoint DTO и лимиты | `crates/vitagene-protocol/src/sim/reply.rs`, `request.rs`, `registry.rs` |
| Тесты GeneVM | `crates/vitagene-genevm/tests/genevm_tests.rs` |
| Тесты протокола | `crates/vitagene-protocol/tests/sim_protocol.rs` |

## Тесты и команды

- `cargo test -p vitagene-genevm` — `tick_boundaries_reset_gene_and_ip_atomically`,
  `last_word_store_load_and_oob_access_do_not_modify_state`,
  `invalid_opcodes_and_operands_are_safe_faults`,
  `breakpoints_pause_resume_and_do_not_change_results`,
  `trace_ring_buffer_is_bounded_and_optional`,
  `single_step_walks_program_like_run_tick`, `determinism_identical_runs_match`,
  proptest произвольного байткода.
- `cargo test -p vitagene-protocol sim_protocol --offline` —
  `trace_filter_and_subscription_validation`, `all_breakpoint_specs_roundtrip`,
  `all_queries_roundtrip`, `all_events_and_batches_roundtrip`,
  `frame_validation_limits_and_full_only`.
- Headless для воспроизведения: `cargo run -p vitagene-headless -- --seed 42 --ticks 120`.
- Связанный skill: [vitagene-determinism](../../vitagene-determinism/SKILL.md).

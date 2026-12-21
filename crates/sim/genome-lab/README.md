# vitagene-genome-lab

Ядро Genome Lab: детерминированные черновики генома, официальные
assemble/validate/compare API и изолированная VM-only песочница.

Крейт headless: не зависит от `gpui`, окон, GPU, симуляции мира, планировщика,
персистентности, файловой системы и сети. Он использует только
`vitagene-genome`, `vitagene-genevm`, `blake3` и `thiserror` из workspace.
Код и имена — на английском, документация — на русском. В крейте нет `unsafe`,
`f32`/`f64`, магии и внешних зависимостей; все значения целочисленные или
Q16.16. Изменения черновика и шаги песочницы **не** являются интервенцией и не
затрагивают живой мир, его `state_hash`, RNG или очереди.

Нормативная основа: [`docs/13-debugger-contract.md`](../../../docs/13-debugger-contract.md)
(§13.10–13.13), [`docs/isa-v1.md`](../../../docs/isa-v1.md),
[`docs/04-cell-and-genevm.md`](../../../docs/04-cell-and-genevm.md).

## Модули

| Модуль | Назначение |
| --- | --- |
| `assemble` | Обёртки официального `vitagene-genome::assemble`/`disassemble`, канонические VGEN v1 байты и доменный digest `BLAKE3("VGEG1" \|\| isa_version_le_u32 \|\| bytes)`. |
| `validate` | Структурные/семантические диагностики VGEN v1: формат, декодирование, лимиты, операнды, переходы, промотор. Структурные ошибки отделены от предупреждений о runtime-риске и от `FaultKind`. |
| `draft` | `GenomeLab`: in-memory сессия черновиков с FSM, стабильным `DraftId`, монотонным `DraftRevision`, неизменяемыми снапшотами ревизий и apply gate. |
| `compare` | Детерминированный позиционный diff геномов и ревизий: гены, инструкции/слова, промоторы, стоимость, приоритет, пул констант, non-coding, `FeatureDistance` и сводка. |
| `sandbox` | `Sandbox`: изолированный VM-only раннер вокруг `GeneVm::step_instruction` с бюджетом шагов/топлива/ошибок, трассой, логом намерений и снапшотами. |
| `unavailable` | `Unavailable { reason }` — честная заглушка для данных, которых нет в публичном API. |

## Черновик и FSM

```text
Editing --validate(valid)--> Valid --edit--> Editing
Editing --validate(errors)--> Invalid --edit--> Editing
```

- `DraftId` выдаётся сессией монотонно с `1`; `DraftRevision` начинается с `1` и
  растёт при каждом редактировании. Старые ревизии остаются в истории сессии
  как неизменяемые `DraftSnapshot`.
- `DraftSource` — `Assembly(String)`, `Genome(Genome)` или канонические
  `Bytes(Vec<u8>)`. Исходный геном не мутирует: `edit_draft` создаёт новую
  ревизию из нового источника и требует актуальный `expected_revision`
  (оптимистичная блокировка, иначе `LabError::StaleRevision`).
- `validate_draft` возвращает `DraftValidation { draft_id, revision, report }`.
  Ответ валидации для старой ревизии отклоняется apply gate с
  `LabError::StaleRevision`; ответ чужого черновика — `LabError::DraftMismatch`;
  подменённый ответ — `LabError::ValidationMismatch`.
- `ApplyGate::Available` возможен только для текущей ревизии в состоянии
  `Valid` с digest. В `Editing`/`Invalid` возвращается
  `ApplyGate::Unavailable`.
- `GenomeLab::compare_revisions` компилирует две ревизии и строит
  `CompareReport`.

Важно: **применение черновика к миру не реализовано** этим крейтом. `ApplyGate`
— только проверка предусловий; неизменяемый workflow apply (checkpoint, ветка,
`UserIntervention`, precondition по состоянию мира) и персистентность черновиков
остаются задачами верхнего уровня/бэклога.

## Валидация

`validate_source`, `validate_genome`, `validate_bytes`,
`validate_draft_source` возвращают `ValidationReport`:

- `errors` — структурные ошибки (`ValidationSeverity::Error`): синтаксис
  ассемблера, декодирование VGEN, лимиты (256 генов, 4096 инструкций, 1024
  константы, 4096 байт non-coding, имя гена 1..32 ASCII, ≤4 условий
  промотора, `expression_cost >= 0`).
- `warnings` — семантические/runtime-risk предупреждения, не делающие черновик
  структурно невалидным: неизвестный opcode (сохраняется как raw-слово и будет
  faulting NOP), статический переход вне гена, недопустимый режим `LOAD`,
  `STORE` с `rb != 0`, индекс константы вне пула, цель `EXPRESS`/`SILENCE` вне
  генома, `ACTIVE:<gene>` в промоторе вне генома.
- `digest` и `stats` присутствуют, когда источник успешно скомпилирован.

`FaultKind` (`DivisionByZero`, `UnknownOpcode`, `InvalidAddress`, `InvalidJump`,
`InvalidOperand`) — это runtime-факты GeneVM; валидация их не выдумывает и не
смешивает со структурными ошибками. Увидеть их можно в песочнице после
исполнения инструкции.

## Сравнение

`compare(&left, &right)` и `compare_bytes(left, right)` возвращают
`CompareReport`:

- `AlignmentBasis::AssumedByPosition`: в VGEN v1 нет стабильных gene ID и имена
  генов не уникальны, поэтому выравнивание по позиции — **предположение**, а не
  доказанное родство. Явная запись мутации/происхождения в v1 отсутствует;
  вариант `ConfirmedByProvenance` предусмотрен для будущего источника.
- `genes`: `Added` / `Removed` / `Modified` с `name_changed`,
  `promoter_changed`, `priority_changed`, `expression_cost_changed`,
  `instruction_count_*` и `WordDiff` (`Replaced` / `Inserted` / `Removed`,
  raw-слова и opcode, включая `None` для неизвестных opcode).
- `constants` и `noncoding` (`differing_bytes`, `bytes_added`,
  `bytes_removed`).
- `FeatureDistance`: целочисленные счётчики структурных изменений и
  `total_feature_changes()`. Это не функция приспособленности: отчёт не
  утверждает, что один геном «лучше», «хуже» или приспособленнее другого без
  измерений и `SelectionOrigin`.

## Sandbox (VM-only)

`Sandbox` владеет приватным `GeneVm`, неизменяемым геномом, копией
`SenseInputs` и ограниченным буфером `CellActions`. Он не имеет ссылки на мир,
планировщик, RNG, очередь или хранилище.

- Вход: `Sandbox::new(Genome, SandboxConfig)`, `from_assembly`, `from_bytes`
  (только канонические VGEN v1 байты) или `from_source(&DraftSource, config)`.
- Шаг: `step_instruction()` (алиас `step()`) вызывает ровно один
  `GeneVm::step_instruction`; возвращает `SandboxStep { outcome, stop_reason,
  steps_taken, total_actions }`.
- `SandboxSnapshot`: digest, шаги/лимит, `stop_reason`, полный `VmState`,
  регистры, память, флаги, `fuel_raw`, trace-события с `trace_dropped` и
  `trace_capacity`, все намерения за запуск, буфер текущего тика и
  `SandboxUnavailable`.
- `SandboxUnavailable` честно помечает `world_state`, `action_resolution` и
  `live_sensors` как `Unavailable`: VM-only песочница не знает живого мира,
  не разрешает намерения в эффекты и использует входы, переданные вызывающим
  кодом, а не живую перцепцию.
- `reset()` создаёт свежий VM с начальным топливом, очищает трассу, действия,
  счётчик шагов и причину остановки; геном, конфигурация и текущие входы
  сохраняются.

Причины остановки (`SandboxStopReason`):

- `Halted` — тик VM завершился, все подходящие гены завершили работу
  (`HALT` или конец тела гена);
- `BudgetExhausted` — исчерпан бюджет инструкций на тик (`VmConfig`);
- `OutOfFuel` — не хватило топлива на активацию гена или инструкцию;
- `NoActiveGenes` — ни один ген не прошёл промотор/эпигеном;
- `FaultLimitReached` — суммарное число fault-ов достигло `fault_limit`
  (fault-ы в GeneVM не фатальны, лимит — политика песочницы);
- `StepLimitReached` — достигнут `max_steps` песочницы;
- `Breakpoint` — зарезервировано; текущий раннер использует
  `step_instruction` и игнорирует breakpoints.

Приоритет остановки на шаге: `fault_limit`, затем причина завершения тика VM,
затем `max_steps`. После остановки следующий `step_instruction` возвращает
`SandboxError::Stopped(reason)` до `reset()`.

Конфигурация по умолчанию: `VmConfig::default()`, стартовое топливо
`DEFAULT_SANDBOX_FUEL_RAW` (`4E`, `1E = RAW_PER_ENERGY = 65536 raw`), лимит
шагов `DEFAULT_SANDBOX_MAX_STEPS` (`32 × 32 = 1024`), без лимита fault-ов.
Отрицательное топливо, `max_steps = 0` и `fault_limit = Some(0)` отклоняются
типизированными ошибками. Все исполнения детерминированы: одинаковые геном,
конфигурация и входы дают одинаковые шаги и снапшоты.

## Честные границы

- Это библиотечное ядро, а не wire-интеграция: в `vitagene-protocol` v1 нет
  sandbox/editor/compare-команд и DTO, и крейт не добавляет их и не меняет
  45-op ISA.
- `GetCellVm`, `Sensors`, `ActionResolution` и прочие отсутствующие данные v1
  не восстанавливаются догадками; для этого есть `Unavailable`.
- Apply workflow, персистентность черновиков, выбор `SelectionOrigin`
  (`Evolved`, `UserDirected`, `ScenarioDirected`, `Mixed`, `Unassessed`) и
  команды `InjectGenome`/`EditGenome`/`EditEnvironment`/`ReplaceGenome`
  остаются будущими/бэклоговыми задачами и здесь не заявляются реализованными.
- Режимы `Recorded`, `Isolated Cell`, `Snapshot`, `Paired` не реализованы:
  доступен только `VM-only`.

## Проверка

```sh
cargo fmt -p vitagene-genome-lab -- --check
cargo check -p vitagene-genome-lab -p vitagene-genome -p vitagene-genevm
cargo test -p vitagene-genome-lab
cargo clippy -p vitagene-genome-lab --all-targets -- -D warnings
```

Интеграционные тесты (`tests/genome_lab_tests.rs`) покрывают digest и
roundtrip, FSM черновика и отклонение устаревших валидаций, неизменяемость
ревизий, структурные ошибки против предупреждений, compare/distance, шаги
песочницы, детерминизм, ограничение трассы, HALT/бюджет/топливо/fault/лимит
шагов, reset и типизированные ошибки конфигурации.

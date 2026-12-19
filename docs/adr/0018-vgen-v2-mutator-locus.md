# ADR-0018. VGEN v2: наследуемый mutator locus, спектр мутаций и стоимость точности копирования

**Статус** — Accepted. 19 декабря 2026 года, VIT-111.

## Контекст

VGEN v1 (format 1, ISA v1) хранит гены, промоторы, пул констант и
некодирующую область, но не несёт параметров мутационного аппарата.
`OffspringConfig` задаёт только глобальные `mutation_enabled` и
`mutation_rate_ppm`, а `reproduce_genome` равномерно выбирает один из девяти
`MutationKind::ALL`. Из-за этого частота и спектр мутаций не наследуются,
точность копирования бесплатна, а требование docs/04 §4.7 и docs/12 §12.4 п.8
(«мутационный аппарат кодируется геномом», «fidelity cost») не выполнено.

Нужно добавить genome-encoded mutator locus и copy-fidelity, не меняя ISA v1,
не ломая чтение VGEN v1, его канонические байты/хеши и golden-фикстуры и
сохраняя детерминизм/replay/checkpoint-контракт.

## Решение

### 1. Формат VGEN v2 и правило канонического кодирования

VGEN v2 сохраняет заголовок и тело VGEN v1 байт-в-байт, меняя только
`format_version = 2` (offset 4..6) и добавляя в конец канонический блок
mutator locus:

```text
после последнего гена (только format_version == 2):
  magic                4 байта  = b"MUT1"
  block_version        u16      = 1
  fidelity_q16         u32      = 0..=65_536 (Q16.16)
  crossover_weight     u16
  weights[9]           9 × u16  = point, substitution, insertion, deletion,
                                  duplication, inversion, translocation,
                                  regulatory, genome_duplication
```

Все числа little-endian, padding отсутствует. Валидация: `fidelity_q16 <=
65_536`, `weights` не все нулевые, сумма весов помещается в `u32`, неизвестная
магическая метка/версия блока, усечение и trailing bytes отвергаются typed
ошибками. Блок детерминирован: одинаковый `MutatorLocus` даёт одинаковые байты.

Правило канонического кодирования:

- `Genome.mutator == None` — legacy-модель VGEN v1; `Genome::encode()` пишет
  format 1 без блока. Байты, digest и `state_hash` существующих миров не
  меняются.
- `Genome.mutator == Some(locus)` — VGEN v2; `Genome::encode()` пишет format 2
  с блоком `MUT1`. Default-locus, заданный явно, — тоже валидный VGEN v2
  (отдельный digest от v1-эквивалента).
- `Genome::decode()` читает обе версии; v1 даёт `mutator == None`.
- Явная миграция: `Genome::decode_v1()` (strict v1), `Genome::to_v2()` и
  `Genome::migrate_v1_to_v2(bytes)` — v1-байты декодируются без изменений и
  перекодируются в v2 с явным `Some(default locus)`. Миграция не запускается
  автоматически и не переписывает v1-байты на месте; повторный вызов на v2
  возвращает `NotV1Genome { actual: 2 }`.

Ассемблер/дизассемблер: директива вне `GENE`
`MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 × u16>`; дизассемблер
печатает её канонически, `assemble(disassemble(g)) == g` и байты совпадают.
`descriptor.rs` экспортирует `GenomeFormatDescriptor` и имена видов мутаций.
ISA v1 (45 opcode, `ISA_VERSION = 1`) не изменяется.

### 2. Семантика mutator locus

- **Спектр.** Девять unary весов задают относительные вероятности видов
  `MutationKind::ALL`; `crossover_weight` — вес crossover-hook при наличии
  донора. Выбор делается одним `Pcg32::next_bounded_u32(total)` с отображением
  через границы весов; для default-locus (`weights = [1;9]`,
  `crossover_weight = 0`) это ровно прежний `next_bounded_u32(9)`.
- **Copy fidelity.** `fidelity_q16` — сила «коррекции»:
  `effective_rate_ppm = floor(mutation_rate_ppm * (65536 - fidelity) / 65536)`.
  Выше fidelity — монотонно ниже частота; `1.0` даёт ровно ноль и не
  продвигает probability-RNG. `OffspringConfig.mutation_enabled` и
  `mutation_rate_ppm` остаются глобальным базовым переключателем/шкалой.
- **Стоимость точности.** При каждом успешном делении родитель платит
  `ceil(fidelity_q16 * fidelity_cost_per_full_raw / 65536)` raw энергии
  (по умолчанию `fidelity_cost_per_full_raw = 32u = 8192 raw`, настраивается
  в `OffspringConfig`). Сумма списывается с энергии родителя, целиком попадает
  в `heat_raw` и в новый счётчик `fidelity_energy_spent_raw`; баланс
  `energy_residual_raw == 0` и `matter_residual_raw == 0` сохраняется.
  Предпроверка деления резервирует `division_cost + 2 * (min_daughter +
  fidelity_cost)`, чтобы обе дочери остались жизнеспособны.
- **Наследование.** Локус — часть канонического генома, поэтому наследуется
  дочерней клеткой при делении, копируется при мутациях/дупликации и
  сохраняется в `GenomeId`/снапшоте. Crossover и HGT (`mutate_crossover`,
  `mutate_fragment_exchange`, `splice_hgt_genome`) наследуют локус первичного
  (recipient) генома.
- **Crossover hook.** `reproduce_genome_with_crossover(store, parent, donor,
  config, rng)` включает `crossover_weight` в тот же выбор; при выборе
  crossover вызывается `Genome::mutate_crossover(parent, donor, rng)`, событие
  помечается `crossover_used` и мапится в линию как `MutationKind::Crossover`.
  `reproduce_genome` без донора использует только unary-веса.

### 3. Детерминизм, RNG, lineage и наблюдаемость

- Единственный stateful RNG мутаций — существующий `rng_mutation: Pcg32`
  (`STREAM_MUTATION`); скрытых источников случайности нет. Он уже входит в
  `state_hash`, snapshot v2 RNG state, checkpoint и replay; новые выборы
  (probability draw при nonzero fidelity, weighted choice draw, crossover)
  используют только его.
- `vitagene-lineage` не меняет словарь: crossover мапится в существующий
  `MutationKind::Crossover`, unary — как раньше (`Duplication ->
  DuplicationSegment`).
- `SimCounters` получает `mutation_kind_counts[9]`, `crossover_mutations` и
  `fidelity_energy_spent_raw`. Они пишутся в additive snapshot v2 секции
  `SchedulerMutationV2` (extension v5 scheduler) и включаются в
  `state_hash` только для VGEN v2 domain (наличие v2-генома или нестандартной
  `fidelity_cost_per_full_raw`). Миры на legacy VGEN v1 сохраняют прежние
  `state_hash` и golden-хеши.

### 4. Snapshot v2 / persistence

- В `WorldConfigV2` добавлено additive поле
  `offspring.fidelity_cost_per_full_raw: Option<i64>`; при `Some` конфиг
  кодируется extension v6 (флаги существующих опциональных секций + значение),
  при `None` байты legacy-конфига не меняются. Негативные значения отвергаются.
- В `SchedulerStateV2` добавлено `mutation: Option<SchedulerMutationV2>`;
  `Some` кодируется additive extension v5, `None` оставляет прежние байты.
- Секция `Genome` v2 хранит канонические байты генома как opaque bytes; VGEN v2
  блок автоматически сохраняется и проверяется через `GenomeStore`/`decode`.
  Persistence/VGS не меняют контейнерные версии: старые v1/v2 снимки и golden
  фикстуры читаются без изменений, v1→v2 миграция снимков переносит байты
  геномов без изменений (v1 остаётся валидным VGEN v1).

## Последствия

- Появляется наблюдаемая и наследуемая эволюция частоты/спектра мутаций:
  точность копирования имеет измеримую цену, а разные локусы при одном seed
  дают воспроизводимо разные частоты и спектры.
- Existing VGEN v1, ISA v1, golden-фикстуры, headless golden-хеши и
  legacy-миры без v2-геномов остаются совместимыми по байтам и `state_hash`.
- Ограничения: это не полный mutation profile с mutation exponent/несколькими
  локусами и не ISA v2; HGT/crossover не пересобирают локус как отдельный
  рекомбинируемый сегмент (наследуется локус первичного генома); калибровка
  цены fidelity (32u при 1.0) — tuning default, а не биологическая константа.
- Проверки: `crates/vitagene-genome/tests/vgen_v2.rs`,
  `crates/vitagene-evolution/tests/unit/lib.rs`,
  `crates/vitagene-scheduler/tests/unit/mutation_v2_tests.rs`,
  `crates/vitagene-protocol/tests/unit/snapshot_v2.rs` и общий
  property/fuzz-прогон мутаций.

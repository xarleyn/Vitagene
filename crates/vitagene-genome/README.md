# vitagene-genome

**Слой:** L1 · **Статус:** реализовано (этап 2)

Неизменяемые геномы, байткод ISA v1, интернирование и мутации.

## Ответственность

- Канонический бинарный формат генома `VGEN` v1 (format 1, ISA v1) с генами,
  промоторами, пулом констант и необязательным некодирующим регионом, а также
  аддитивный `VGEN` v2 (format 2) с блоком mutator locus `MUT1`
  (`fidelity_q16`, `crossover_weight`, девять весов мутаций). VGEN v1 читается
  без изменений; явная миграция — `Genome::migrate_v1_to_v2`; директива
  ассемблера — `MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 × u16>`.
- ISA v1: 32-битные инструкции, 16 регистров, 14-битное поле `imm14`
  (знаковое или беззнаковое в зависимости от opcode). В таблице
  [`docs/04-cell-and-genevm.md`](../../docs/04-cell-and-genevm.md) перечислены
  45 именованных инструкций; реализованы все 45.
- Content-addressed интернирование (`GenomeStore`) по BLAKE3 (256 бит),
  дедупликация, экспорт/импорт снапшотов с сохранением `GenomeId`.
- Ассемблер/дизассемблер с метками, комментариями (`;`, `//`), псевдоинструкциями
  (`THRUST 0.8`, `CMP R0, 20`, `ABSORB NUTRIENTS, 5`) и диагностикой с номерами
  строк. Для псевдоинструкций ассемблер выбирает свободный scratch-регистр,
  не упомянутый в гене, и разворачивает литерал в `LOAD` + регистровую форму.
- Безопасные мутации: point, substitution, insertion, deletion, duplication
  (gene/segment), inversion, translocation, regulatory, crossover, fragment
  exchange / HGT, genome duplication. Детерминированный RNG —
  `MutationRng`, `SplitMix64`, `FnRng`.
- Детерминированный визуальный фенотип `PhenotypeV1` из кассеты `PHN1` в
  начале `noncoding` (см. ниже), `phenotype_digest` и опциональные мутации
  кассеты (`point` / `inversion` / `locus`).

## Фенотип `PHN1` (VIT-82)

Кассета — фиксированные 23 байта в начале `Genome::noncoding` (всё после них
фенотипом игнорируется, но сохраняется в байтах генома). Multi-byte поля —
little-endian:

| Смещение | Размер | Поле |
| --- | --- | --- |
| 0 | 4 | magic `"PHN1"` |
| 4 | 1 | `version = 1` |
| 5 | 1 | `flags = 0` (reserved) |
| 6 | 2 | `pigment_warm` u16 Q0.16 |
| 8 | 2 | `pigment_cool` u16 Q0.16 |
| 10 | 2 | `pigment_dark` u16 Q0.16 |
| 12 | 2 | `pigment_sat` u16 Q0.16 |
| 14 | 2 | `wall_thickness` u16 Q0.16 |
| 16 | 2 | `wall_waviness` u16 Q0.16 |
| 18 | 1 | `shape_class` u8 (`0..=4`: Round, Wavy, Lobed, Rod, Polygon) |
| 19 | 2 | `shape_param` u16 |
| 21 | 2 | `reserved = 0` |

Публичный API:

- `PhenotypeV1 { pigment_warm, pigment_cool, pigment_dark, pigment_sat,
  wall_thickness, wall_waviness, shape_class, shape_param }` — все поля
  фиксированные целые/Q0.16 (`u16`, `shape_class: u8`); `Default` — все нули
  (нейтральный Round-фенотип, нулевые функциональные локусы).
- Константы: `PHN1_MAGIC`, `PHN1_VERSION`, `PHN1_FLAGS_V1`, `PHN1_CASSETTE_LEN`,
  `PHN1_RESERVED_V1`, `SHAPE_CLASS_MAX`, `SHAPE_CLASS_NAMES`,
  `PHENOTYPE_PALETTE_VERSION = 1`, `PHENOTYPE_DIGEST_DOMAIN` (`"VPHN1"`),
  `PHENOTYPE_DECODED_FIELDS_LEN`, `PHENOTYPE_MUTATION_PPM_SCALE = 1_000_000`.
- `PhenotypeV1::decode_cassette(&[u8]) -> Option<PhenotypeV1>` (строгий декодер:
  `None` при отсутствии/усечении/битом заголовке/нулевых flags-reserved или
  `noncoding > MAX_NONCODING_BYTES`), `PhenotypeV1::from_noncoding(&[u8]) ->
  PhenotypeV1` (fallback на `default`, без паник), `encode_cassette() ->
  [u8; 23]` (канонический заголовок, reserved = 0, `shape_class` клампится в
  `0..=4`), `clamped()`, `to_fields_le() -> [u8; 15]`.
- `Genome::phenotype() -> PhenotypeV1`, `Genome::phenotype_digest() -> [u8; 32]`,
  `Genome::phenotype_digest_with_palette(u16) -> [u8; 32]`.
- `phenotype_digest(&PhenotypeV1, palette_version: u16) -> [u8; 32]`:
  `blake3("VPHN1" || palette_version_(u16 le) || decoded_fields_le)`.
  `decoded_fields_le` (15 байт) — 8 клампленных полей в порядке объявления:
  6 × u16 le (пигменты, `wall_thickness`, `wall_waviness`), `shape_class` u8,
  `shape_param` u16 le. `palette_version` входит в digest, но не в
  `state_hash`; сам фенотип — производная визуальная величина и не меняет
  формат VGEN/state hash.
- `q0_16_to_q16(u16) -> i32` — канонический перевод Q0.16 → Q16.16 по ADR-0013
  (`floor(v * 65_536 / 65_535)`).

Мутации кассеты (не входят в `MutationKind::ALL`/`MUT1`, чтобы не менять
канонические байты VGEN v2, 9 весов VIT-111, RNG-потоки и golden-векторы):

- `PhenotypeMutationKind::{Point, Inversion, Locus}` и
  `Genome::mutate_phenotype(kind, rng)` — безусловная мутация кассеты; всегда
  меняет декодированный фенотип. Point меняет бит одного u16-локуса (или
  переключает `shape_class`), Locus заменяет локус новым значением, Inversion
  разворачивает сегмент payload (при вырожденной инверсии — детерминированный
  fallback). При отсутствии кассета создаётся из `default`, битый ведущий
  `PHN1`-префикс чинится на месте; хвостовые байты после кассеты сохраняются.
- `Genome::mutate_phenotype_with_probability(kind, probability_ppm, rng)` —
  вероятность в ppm (`0..=1_000_000`); при промахе возвращается точная копия
  без расхода RNG.
- `PhenotypeMutationConfig { probability_ppm, kind }` (по умолчанию disabled,
  `probability_ppm = 0`) + `Genome::mutate_with_phenotype_config(kind, config,
  rng)` и `Genome::mutate_random_with_phenotype_config(config, rng)`: с
  вероятностью из конфига событие перенацеливается на кассету, иначе
  выполняется прежняя мутация. При `probability_ppm = 0` не делается
  дополнительных RNG-выборов — поведение `mutate`/`mutate_random` байт-в-байт
  совпадает с VIT-111. Решение по распределению: новый `MutationKind` не
  добавлялся, существующие 9 видов и их веса не изменены.
- Crossover/HGT наследуют кассету целиком вместе с `noncoding`:
  `mutate_fragment_exchange`, `integrate_donor_gene`, `remap_donor_gene_at`
  сохраняют `noncoding` реципиента; `mutate_crossover` выбирает `noncoding`
  одного из родителей целиком. Обычные мутации генов кассету не трогают.

## Границы

- Геном неизменяем; мутация создаёт новый геном.
- Клетки не хранят копии генома — только `GenomeId`.
- Мутатор не паникует и возвращает валидный геном в допустимых пределах.
- Нет `unsafe` и плавающей точки в авторитетных данных.

Спецификация: [docs/04-cell-and-genevm.md](../../docs/04-cell-and-genevm.md),
[ADR-0003](../../docs/adr/0003-content-addressed-genomes-and-genevm.md).

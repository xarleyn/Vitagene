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
  [`docs/04-cell-and-genevm.md`](../../../docs/04-cell-and-genevm.md) перечислены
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

## Фенотип `PHN1` (VIT-82, VIT-85)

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

### Ассемблерная запись `NONCODING PHN1` (VIT-85)

Кассету можно задавать не только hex-байтами (`NONCODING <hex>`), но и
читаемой директивой (поля необязательны, по умолчанию нули; порядок полей
свободный, ключи/имена форм регистронезависимы):

```text
NONCODING PHN1 [WARM <q16.16>] [COOL <q16.16>] [DARK <q16.16>]
    [SAT <q16.16>] [WALL <q16.16>] [WAVINESS <q16.16>]
    [SHAPE Round|Wavy|Lobed|Rod|Polygon|0..=4] [PARAM <u16>]
```

- `WARM`/`COOL`/`DARK`/`SAT`/`WALL`/`WAVINESS` принимают Q16.16-литерал в
  диапазоне `[0, 1]` и преобразуются в канонический Q0.16-локус округлением
  вверх к сетке `PHN1` (`0 -> 0`, `1.0 -> 65535`); `SHAPE` — имя класса или
  индекс `0..=4`; `PARAM` — сырой `u16` (decimal или `0x...`).
  Директива кодирует 23 канонических байта через
  `PhenotypeV1::encode_cassette()` (magic `PHN1`, version 1, flags 0,
  reserved 0).
- Дизассемблер для канонической кассеты печатает `NONCODING PHN1 ...` в
  фиксированном порядке полей (значения Q0.16 выводятся как точные
  Q16.16-десятичные через `q0_16_to_q16`/`format_q16`); хвостовые байты после
  23 байт печатаются отдельной строкой `NONCODING <hex>`. Невалидная или
  неканоническая кассета (например, `shape_class > 4`, битый заголовок)
  печатается hex-строкой целиком, чтобы сохранить байты при roundtrip.
- Для любого валидного генома `assemble(&disassemble(&g))` даёт
  байт-идентичный канонический VGEN.

Эталонные геномы `assets/genomes/reference/*.asm` несут демонстрационные кассеты
(VIT-85; визуальное различие линий, не правило геймплея; `noncoding` не
исполняется GeneVM и в косметическом контракте VIT-82/85 не меняет
поведение):

| Геном | `NONCODING PHN1 ...` | `phenotype_digest` |
| --- | --- | --- |
| `g0_phototroph` | `WARM 0.5 COOL 0.75 DARK 0 SAT 0.75 WALL 0.25 WAVINESS 0 SHAPE Round PARAM 0` | `67651cb6fe27f3dfae856a351df0cffc599db79d5facc9a27e72fda41990408a` |
| `g1_dark_response` | `WARM 0 COOL 0.625 DARK 0.5 SAT 0.875 WALL 0.0625 WAVINESS 0 SHAPE Rod PARAM 32768` | `ceab9b9028f0a7fb6a3a08aca1940abcedbd80a13c8489522556a2d1a1dd297e` |
| `g2_detritivore` | `WARM 0.75 COOL 0.25 DARK 0.25 SAT 0.875 WALL 0.125 WAVINESS 0.5 SHAPE Wavy PARAM 16384` | `661d14d0a0f097ecf48d4d7c2912013287e8b4081f250d47ee740aaa523bdc77` |
| `g3_sunseed` | `WARM 1 COOL 0.375 DARK 0.3125 SAT 1 WALL 0.125 WAVINESS 0 SHAPE Round PARAM 0` | `b9d9a0c6253bec5eec7f5bbc2f5c213f16bf05d0ccd6eb11b9a7a6ba062b396a` |
| `g4_drifter` | `WARM 0.625 COOL 0.8125 DARK 0.4375 SAT 1 WALL 0.125 WAVINESS 0.5 SHAPE Wavy PARAM 16384` | `235e61d741feffcdf68cc3ab248121b432ad9d43b6dafb5558c89bad252249f7` |
| `g5_skittish` | `WARM 0.625 COOL 0.8125 DARK 0.625 SAT 1 WALL 0.0625 WAVINESS 0 SHAPE Rod PARAM 49152` | `c3c54d7daa67c8db729756fde8f64f7e3fbb8a4eb6aaef085abb2ebcd82915c3` |
| `g6_filament` | `WARM 0 COOL 1 DARK 0.4375 SAT 1 WALL 0.1875 WAVINESS 0 SHAPE Rod PARAM 16384` | `3f00089e05049989941b7d51fae6248d3931e0949fb416fcd7c3ff0887cb1580` |
| `g7_rosette` | `WARM 0.125 COOL 0.8125 DARK 0.625 SAT 1 WALL 0.25 WAVINESS 0.5 SHAPE Lobed PARAM 16384` | `1d70f8a2e1fccff701fa0c2d87c628449205970d10d3ad00784eed452509b17b` |
| `g8_recycler` | `WARM 0.6 COOL 0.6 DARK 0.625 SAT 0.9 WALL 0.15625 WAVINESS 0.75 SHAPE Wavy PARAM 32768` | `4893650a8bb949c6a0dc0f4ee3a9272446d8aa4b5599ef4d2a42417a184c29dd` |
| `g9_reservoir` | `WARM 0.625 COOL 0.3125 DARK 0.625 SAT 0.6875 WALL 0.3125 WAVINESS 0 SHAPE Round PARAM 0` | `80bb1ca9c6bed89bf428b28ef5039ac35167ea194aa4064f02806e47fb964a10` |
| `g10_stalker` | `WARM 0.6875 COOL 0.0625 DARK 0.625 SAT 1 WALL 0.4375 WAVINESS 0 SHAPE Rod PARAM 32768` | `5bbeabb5ffab328533928b57e9e709269193c4598a3983d9dd2c6ccbc832072f` |
| `g11_ambush` | `WARM 0.875 COOL 0 DARK 0.625 SAT 1 WALL 0.5 WAVINESS 0.125 SHAPE Lobed PARAM 16384` | `dc00cb7d15b1434957154405b1d3507acbe2793c133c05609a0cd94f7801cae0` |
| `g12_lancer` | `WARM 0.375 COOL 0.5625 DARK 0.75 SAT 1 WALL 0.375 WAVINESS 0 SHAPE Polygon PARAM 0` | `f638433e6dad4114b59fa1e6311bd215c0f4d91703aa85a6b8afb1b55bc08057` |
| `g13_reef` | `WARM 0.125 COOL 0.875 DARK 0.5 SAT 0.9375 WALL 0.4375 WAVINESS 0.75 SHAPE Lobed PARAM 32768` | `7c14f46ebfe17c6ef81c20b51610cb212090c8e1f95aef0f9e574c858736ee80` |
| `g14_tide` | `WARM 1 COOL 0 DARK 0.4375 SAT 1 WALL 0.25 WAVINESS 0.25 SHAPE Wavy PARAM 8192` | `a82262db353c1ba49b7c6203bc48dd076d980db41a56738cd6fa7d005f330e95` |
| `g15_siphon` | `WARM 0.5 COOL 0.875 DARK 0.4375 SAT 1 WALL 0.1875 WAVINESS 0.5 SHAPE Wavy PARAM 16384` | `f658b991ad317077eb79de9138377e333f6f9eb20f90a8d030fc570987f818ba` |

## Границы

- Геном неизменяем; мутация создаёт новый геном.
- Клетки не хранят копии генома — только `GenomeId`.
- Мутатор не паникует и возвращает валидный геном в допустимых пределах.
- Нет `unsafe` и плавающей точки в авторитетных данных.

Спецификация: [docs/04-cell-and-genevm.md](../../../docs/04-cell-and-genevm.md),
[ADR-0003](../../../docs/adr/0003-content-addressed-genomes-and-genevm.md).

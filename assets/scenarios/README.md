# scenarios

Сценарии миров для headless-CLI (`vitagene-headless --scenario <json>`):
конфигурация поверх `SimConfig::default()`. Явные аргументы CLI (`--seed`,
`--ticks`, `--cells`, `--width`, `--height`, `--max-cells`, `--genome`,
`--summary-every`) перекрывают поля сценария.

## Формат JSON (v1 и v2)

Все поля необязательны; неизвестные поля отклоняются (`deny_unknown_fields`).
Числа — целые/raw Q16.16 (никаких float в конфиге). `schema_version`:
`1` (по умолчанию при отсутствии поля) или `2`; старые файлы v1 и
`founder_roster`/`ruleset_version` (VIT-121) остаются совместимыми. В v2
добавлены смешанные основатели и абиотические поля.

| Поле | Тип | Смысл |
| --- | --- | --- |
| `schema_version` | u32? | `1` или `2`; отсутствие = v1-совместимый файл |
| `name` | string | имя сценария для вывода |
| `description` | string | необязательное описание (метаданные, в `SimConfig` не входят) |
| `seeds_planned` | array u64 | необязательный список планируемых seed серии (метаданные для Run Manifest) |
| `ruleset_version` | u32? | `1` — Legacy, `2` — Ecology по умолчанию, `3` — экспериментальный профиль с [геометрией деления](../../docs/adr/0029-division-geometry-and-attachment-pairs.md), [переносом генов и меток](../../docs/adr/0030-transfer-gene-references-and-marks.md) и [физикой 2](../../docs/adr/0031-periodic-coordinates-and-contact-grid.md). `4` наследует профиль 3 и включает [круговорот газов](../../docs/adr/0034-breathing-lagoon.md). Версия правил выбирается независимо от версии JSON |
| `founders` | array object? | **v2**: упорядоченный список `{genome, count?}`; `count` (>=1, по умолчанию 1) задаёт число слотов-основателей; сумма слотов = `initial_cells` (если `initial_cells` не задан — выводится из суммы); повторы меняют только численность, не поведение |
| `founder_positions_q16` | array? | **v2**: явные детерминированные позиции в порядке слотов (`{x_q16, y_q16}` или `[x_q16, y_q16]`); длина = числу слотов; нормируются границей мира и входят в genesis digest/манифест |
| `founder_layout` | string? | **v2**. По умолчанию `lattice` размещает одну решётку. `four_shoals` делит список между четырьмя решётками. Обе раскладки исключают явные позиции. Для `explicit` нужны `founders` и `founder_positions_q16`. |
| `genome` | string | путь к `.asm`; относительный — от каталога файла сценария (v1-совместимо; взаимоисключим с `founder_roster`/`founders`) |
| `founder_roster` | строка, массив путей или объект | `"lagoon"` выбирает список «Лагуны», `"open_lagoon"` — «Большой Лагуны». Массив из 1…`initial_cells` путей повторяется по порядку. В схеме 2 объект `{"varied_v1": [...]}` с таким же списком даёт [наследуемые варианты внешности](../../docs/adr/0066-founder-phenotypes.md) для геномов с PHN1. |
| `seed` | u64 | мастер-seed RNG |
| `ticks` | u64 | число базовых тиков (60 Гц) |
| `initial_cells` | u32 | стартовые клетки (детерминированная решётка) |
| `max_cells` | u32 | лимит живых клеток (деления сверх лимита отклоняются) |
| `world_width_cells`, `world_height_cells` | u32 | размер сетки полей мира |
| `cell_size_q16` | i32 | размер поле-ячейки в world units (Q16.16; 65536 = 1.0) |
| `chunk_size` | u32 | размер чанка в поле-ячейках |
| `founder_spacing_q16` | i32 | шаг решётки основателей (Q16.16) |
| `light_q16` | i32 | равномерный свет поля `Light` (`0..=65536`, 1.0 = полный) |
| `light_gradient_q16` | i32 | прибавка света на поле-ячейку по X (raw, клампится в `[0,1]`) |
| `light_gradient` | object | линейный градиент `{min_q16, max_q16, axis}`; `axis` = `"x"` или `"y"`; концы точные, промежуточные ячейки — целочисленная интерполяция по `dimension-1`; взаимоисключим с `light_gradient_q16 != 0` и `light_cycle` |
| `light_cycle` | object | периодический свет `{period_ticks, on_ticks, on_level_q16, off_level_q16}`; фаза = `tick % period_ticks`, тики `< on_ticks` яркие; поле `Light` переустанавливается равномерно каждый базовый тик; взаимоисключим с градиентами |
| `nutrients_q16` | i32 | равномерные нутриенты поля `Nutrients` (Q16.16 `q` на поле-ячейку; 65536 = 1q) |
| `nutrient_patches` | object | детерминированные пятна `{seed?, count, radius, inside_q16, outside_q16}`; центры — `Pcg32(seed, NUTRIENT_PATCH_STREAM)`, `x=next_bounded_u32(width)`, `y=next_bounded_u32(height)`; диск `dx²+dy² <= radius²` в поле-ячейках без заворачивания; `seed` по умолчанию = `seed` сценария; переопределяет равномерное поле нутриентов |
| `toxins_q16` | i32 | равномерные токсины поля `Toxins` (Q16.16 `q` на поле-ячейку) |
| `toxin_patches` | object? | **v2**: пятна токсинов `{seed?, count, radius, inside_q16, outside_q16}`; PCG-поток `TOXIN_PATCH_STREAM`, переопределяет `toxins_q16` |
| `temperature_q16` | i32 | равномерная температура (вне материального аудита) |
| `temperature_patches` | object? | **v2**: пятна температуры `{seed?, count, radius, inside_q16, outside_q16}` (значения могут быть отрицательными); поток `TEMPERATURE_PATCH_STREAM`; взаимоисключимо с `temperature_cycle` |
| `temperature_cycle` | object? | **v2**: цикл `{period_ticks, high_ticks, high_level_q16, low_level_q16}`; фаза `tick % period_ticks < high_ticks`; поле `Temperature` переустанавливается каждый базовый тик; взаимоисключимо с `temperature_patches` |
| `oxygen_q16`, `carbon_dioxide_q16` | i32? | Начальные равномерные уровни газов в Q16.16. В правилах 1–3 клеточные реакции их не меняют. Правила 4 учитывают газовые эквиваленты отдельно от массы |
| `oxygen_patches`, `carbon_dioxide_patches` | объект | Правила 4. Вместо равномерного уровня можно задать `seed`, `count` от 1 до 64, положительный `radius` и неотрицательные `inside_q16`, `outside_q16` |
| `oxygen_diffusion_q16`, `carbon_dioxide_diffusion_q16` | i32? | Правила 4. Коэффициент обмена по соседним ячейкам от 0 до 65536. Ноль изолирует ячейки |
| `decomposition_rate_q16` | i32? | **v2**: доля локального детрита `D`, разлагаемая в `N` за environment-шаг (Q16.16 `[0,1]`); `0` по умолчанию выключает процесс; в ruleset 2 ledger закрыт |
| `temperature_response` | object? | **v2**: переопределения `{reference_q16?, safe_min_q16?, safe_max_q16?, reaction_min_factor_q16?, maintenance_slope_q16?, thermal_damage_per_span_raw?}` (дефолты нейтральны при `temperature = 0`) |
| `initial_fuel_raw`, `initial_detritus_raw` | i64 | стартовые локальные `F`/`D` на поле-ячейку (raw Q16.16 `q`) |
| `mutation_enabled` | bool | включить мутации при делении |
| `mutation_rate_ppm` | u32 | вероятность мутации на деление, ppm (`0..=1_000_000`) |
| `surface_compatibility_enabled` | bool? | Фильтр контактов после выбора партнёра. В Ecology и «Лагуне» по умолчанию выключен |
| `attach_min_surface_similarity_q16` | i32? | Минимальное сходство для образования связи `ATTACH` |
| `exchange_min_surface_similarity_q16` | i32? | Минимальное сходство для обмена `EXCHANGE` |
| `puncture_min_surface_similarity_q16` | i32? | Минимальное сходство для прокола `PUNCTURE` |
| `digest_min_surface_similarity_q16` | i32? | Минимальное сходство для питания `DIGEST` |
| `kin_relatedness_threshold_q16` | i32? | **v2**: порог kin-распознавания `r >= threshold` (`0..=65536`, Q16.16; дефолт `32768` = 0.5); маппится в `SimConfig.mechanics.kin_relatedness_threshold_q16`; влияет на `KIN`/`SCAN`/kin-флаги селектора (`NonKinOnly`, `KinOnly`, `ClosestKin`, `MostDifferent`) |
| `kin_mutation_probability_ppm` | u32? | **v2**: вероятность перенаправления вертикальной мутации на локусы `KIN1` при делении, ppm (`0..=1_000_000`; дефолт `5000` = 0.5%); маппится в `SimConfig.offspring.kin_mutation_probability_ppm`; действует только при включённых мутациях (`mutation_enabled`) |
| `summary_every` | u64 | период печати summary в тиках (0 — только финал) |

Каждый порог контакта задаётся целым числом от `0` до `65536` в Q16.16.
По умолчанию каждый равен `32768` (0,5). Задание порога само по себе
не включает фильтр. Чтобы ограничить связи и обмен, сохранив охоту g10 и g16
на g0, в объекте сценария нужны `"surface_compatibility_enabled": true`,
`"puncture_min_surface_similarity_q16": 0` и `"digest_min_surface_similarity_q16": 0`.
Порог выбора родственников задаётся отдельно.
[Решение для «Лагуны», KIN1 и проверка на эталонных геномах](../../docs/research/surface-compatibility-living.md).

Химия полей в JSON не переопределяется (используются значения
`SimConfig::default`: диффузия света 1/16, нутриентов 1/8, токсинов 1/16,
сигнала 1/4; распад сигнала 1/4; распад материальных каналов запрещён).
Распад `Nutrients`/`Toxins` в `SimConfig::validate` отклоняется, чтобы
материальный аудит закрывался точно.

Импульсы во времени (изменения среды/инъекции во время прогона) сценарием не
задаются: они идут только через журналируемые host v2/VIT-65/81 интервенции с
`SelectionOrigin`. Манифест содержит все founder-геномы в порядке ростера,
`genesis_digest`, `world.founder_positions_q16` и сводку `world.abiotic`;
`replay.total_records = 1` у чистого сценарного прогона без вмешательств.

### Сокращённые фикстуры S4–S8 (VIT-113, schema v2)

Короткие воспроизводимые миры (32×32, 12–16 основателей, 180–600 тиков,
`seeds_planned = 4000..4031 / ... / 8000..8031`) для проверки валидации и
smoke-прогонов без скрытых дотаций; полные длинные серии — отдельный
исследовательский прогон.

| Файл | Смешанные основатели | Средовые поля |
| --- | --- | --- |
| `s4_predation_detritus.json` | G0×6 + G2×4 + G10×2, явные `founder_positions_q16` (12) | свет 1.0, N 24q, `decomposition_rate_q16=512`, O2/CO2 1q |
| `s5_parasitism_transfer.json` | G0×8 + G13×4 | свет 1.0, N 24q, `decomposition_rate_q16=512` |
| `s6_mutualism_crossfeeding.json` | G0×8 + G8×4 | свет 1.0, N 24q, `decomposition_rate_q16=1024` |
| `s7_toxin_inhibition.json` | G0×8 + G5×4 | `toxin_patches` 3 пятна r=3 (1q внутри), свет 1.0 |
| `s8_seasonal_closed_cycle.json` | G0×8 + G2×4 + G8×4 | `light_cycle` 600 (480/120) + `temperature_cycle` 600 (±0.5), N 24q, `decomposition_rate_q16=1024` |

```sh
for f in s4_predation_detritus s5_parasitism_transfer s6_mutualism_crossfeeding s7_toxin_inhibition s8_seasonal_closed_cycle; do
  cargo run -q -p vitagene-headless -- --scenario "assets/scenarios/$f.json" --summary-every 0
done
```

### Сокращённые kin-фикстуры S9–S11 (VIT-190, schema v2)

Короткие воспроизводимые миры kin-распознавания (32×32, 10–12 основателей,
120 тиков, `seeds_planned = 9000..9031 / 10000..10031 / 11000..11031`) на
референсных геномах `g16_family_hunter` (KIN1 семья A, `NonKinOnly`),
`g17_swarm` (KIN1 семья S, `KinOnly`) и `g18_mimic` (KIN1 семья A,
`Any`-селектор). Смешанные основатели и явные позиции задаются штатными
полями v2 `founders`/`founder_layout`/`founder_positions_q16`; kin-поля
сценариев опциональны, при отсутствии действуют дефолты `32768`/`5000`.
В Run Manifest (`--report-json`) эффективная секция `world.kin`
(`relatedness_threshold_q16`, `mutation_probability_ppm`) печатается только
при не-дефолтном значении, поэтому манифесты дефолтных сценариев не меняются.

| Файл | Смешанные основатели | kin-поля | Назначение |
| --- | --- | --- | --- |
| `s9_family_predation.json` | G16×4 (семья A) + G0×4 + G1×2, явные `founder_positions_q16` (10) | дефолты `32768`/`5000` | хищник `g16` атакует non-kin `g0`/`g1` и не трогает kin семьи A |
| `s10_swarm_cohesion.json` | G17×6 (семья S) + G0×4 + G1×2, явные позиции (12) | дефолты `32768`/`5000` | кохезия/`ATTACH` только к kin `g17`, чужаки игнорируются |
| `s11_green_beard.json` | G16×4 + G18×4 (семья A) + G0×3 + G1×1, явные позиции (12) | дефолты `32768`/`5000` | green-beard: мимик `g18` с общей меткой A эксплуатирует доверие `g16`, non-kin страдает от обоих |

Примеры запуска (короткий smoke и вариант с не-дефолтным порогом/мутацией):

```sh
for f in s9_family_predation s10_swarm_cohesion s11_green_beard; do
  cargo run -q -p vitagene-headless -- --scenario "assets/scenarios/$f.json" --summary-every 0
done
# Для варианта с порогом 49152 и вероятностью мутаций 10% в копии S9 заданы
# "kin_relatedness_threshold_q16": 49152, "mutation_enabled": true,
# "mutation_rate_ppm": 100000, "kin_mutation_probability_ppm": 100000.
# cargo run -q -p vitagene-headless -- --scenario <temp>.json --report-json - --no-timing
```

Ограничения: `g17_swarm` на дефолтной экономике энергетически не размножается
(смерть от `maintenance_unpaid` без рождений), поэтому S10/S12-выводы о
выживаемости роя не делаются; `g16`/`g18` делят KIN1 семью A, `g17` — семью S,
отдельных референсных геномов с другими KIN1-семьями (B и т.п.) нет.
Полноценный S12 (разнообразие маркеров/kin selection) остаётся
исследовательским дизайном из
`docs/research/kin-recognition-scenarios.md` §6.2–6.3.

## Сценарии

### `genesis_phototroph.json`

Базовый световой мир: 32×32 поле-ячеек (1 wu), 8 основателей G0 на шаге
4 wu, свет 1.0, нутриенты 24q на поле-ячейку, 120 тиков (2 с), seed 42,
мутации выключены. Все восемь клеток делятся на тике 104. К концу живы
16 клеток, 8 рождений, 0 смертей. Баланс массы и энергии сходится на каждом тике.

```sh
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/genesis_phototroph.json
```

Ожидаемые строки: `scenario=genesis_phototroph`, `final: tick=120 live_cells=16
births=8 deaths=0 ... genomes=1 lineage_nodes=1`, `audit: ... balanced=true`.

### `living_straits.json`

**«Живые проливы»** открываются при запуске настольного приложения
и по флагу `--living-straits`. Правила 8, зерно 43, 128 клеток, девять
программ на четырёх отмелях с шагом 4. Сторона поля 768 единиц.
Стрелки над водой показывают [течения](../../docs/research/local-currents.md).
За сезон сдвигаются [кормовые участки](../../docs/research/migrating-resources.md).
Кнопка «Питание и сигналы» в инспекторе помогает найти их и наблюдать
за [Следопытом и Попутчиком](../genomes/navigation/README.md).

В «Живых проливах» при стандартном составе
каждая из девяти программ стартует с восемью вариантами внешности.
На каждой отмели встречаются все пять форм оболочки. Оттенки и контур
передаются потомкам. Смесь пигментов влияет на расход энергии, сбор света
и защиту. Для прежнего старта вместо объекта `founder_roster` подходит массив
из его поля `varied_v1`. При запуске с `--genome` все основатели получают
указанный геном без изменений.

```sh
cargo run --locked --release -p vitagene-desktop -- --living-straits --start-paused
cargo run --locked --release -p vitagene-headless -- --scenario assets/scenarios/living_straits.json --ticks 14400 --no-timing
```

### `toxin_bloom.json`

**Токсинотрофы в проливах** используют ту же карту, что и «Живые проливы».
В [правилах 12](../../docs/adr/0064-toxin-respiration.md) окисление токсина
может обеспечивать клетку энергией. [Программа очистки](../genomes/defense/toxin_bloom.asm)
использует также свет и детрит. В чистой воде клетка может перейти в покой.
В [парном опыте](../../docs/research/toxin-bloom.md) сравниваются продолжения
одного мира с подселением очистителей и без него.

```sh
cargo run --release --locked -p vitagene-desktop -- --toxin-bloom --start-paused
```

### `tidal_archipelago.json`

**«Приливный архипелаг»** открывается через `--tidal-archipelago` и из мастера.
Правила 6, зерно 43, семь программ в четырёх группах по 32 клетки.
Карта 768 × 768, сетка среды 96 × 96. За 4 800 тактов проходят четыре
сезона. Два пятна света перемещаются по карте, в Помутнение местный
распад останков даёт яд. На старте у каждого участка 24 q питания,
6 q кислорода и 32 q углекислого газа. Во время игры пополнений извне нет.
Предел 16 384 клетки защищает от переполнения. [Проверка влияния запасов
и предела](../../docs/research/tidal-archipelago.md).

```sh
cargo run --locked --release -p vitagene-desktop -- --start-paused
cargo run --locked --release -p vitagene-headless -- --scenario assets/scenarios/tidal_archipelago.json --ticks 19200 --no-timing
```

### `open_lagoon.json`

**«Большая Лагуна»** открывается через `--open-lagoon` или мастер. На карте 512×512
стартуют четыре группы по 32 клетки с шагом 4. В каждой повторяется один
список из 14 разных программ, в том числе по одному экземпляру G19, G20 и G22.
Свет горит 480 тиков и гаснет на 120. Вероятность мутации при делении
составляет 2 %, предел популяции — 2048 клеток. В начале детрита нет.

Раскладка `four_shoals` берёт последовательные части списка слева направо
и сверху вниз. Если число основателей не делится на четыре, первые группы
получают по одной дополнительной клетке. Центры решёток смещены от середины
на 5/32 длины каждой оси (здесь ±80). При нехватке места смещение ограничено
размером группы и свободным местом до края. Если клетки пересекутся даже
при таком размещении, загрузчик отклонит сценарий. Случайные числа при
расстановке не расходуются.

«Синяя игла» и «Искра» включают охоту при нехватке энергии и берегут
родню по общей метке. «Парусник» образует связи в движении. После гибели
клетки остатки органики попадают в детрит в её ячейке. «Сборщик» подбирает
его по пути и переваривает даже ночью. Уже съеденная часть добычи
повторно в поле не попадает. В режиме «Активность» кнопка «Падаль»
переключает наблюдение между недавними переработчиками любого происхождения.

[Геномы и пороги голода](../genomes/reference/README.md#родство-и-большая-лагуна) ·
[Сравнение двух миров за 36 000 тиков](../../qa/benchmarks/lagoon-2026-12-20.md)

```sh
cargo run --locked --release -p vitagene-headless -- --scenario assets/scenarios/open_lagoon.json --ticks 36000 --no-timing
cargo test --locked -p vitagene-headless --test scenario_launch_parity
cargo test --locked -p vitagene-scheduler --test nearest_partner_behavior -- scavenger
```

### `guarded_lagoon.json`

«Чернильная Лагуна» повторяет стартовые места, правила и распорядок
«Большой Лагуны». На четырёх отмелях начинают 12 Парусников в паре,
12 Чернильных Парусников и 4 Вёртких Сборщика. Остальные 100 мест
не менялись, в том числе четыре Иглы и четыре Искры. После старта
никто не подселяет исчезнувшие линии.

```sh
cargo run --locked --release -p vitagene-desktop -- --guarded-lagoon --start-paused
cargo run --locked --release -p vitagene-headless -- --scenario assets/scenarios/guarded_lagoon.json --ticks 3600 --no-timing
```

В режиме «Активность» на восьмом тике кнопка «Выброс» показывает
первые манёвры. «Защита» показывает всех, кто усилил
оболочку, в том числе на всякий случай до укуса. Участок выброса
можно найти по полю токсинов. Ближайший чужак может оказаться мирным.
Первую тревогу можно потратить впустую.

[Три программы, цена ошибки и сравнение с контролем](../../docs/research/guarded-lagoon-results.md)

### `filter_bay.json`

В «Лазурной Бухте» два косяка стартуют в ядовитых пятнах, ещё два
в чистой воде. В каждом косяке четыре Чистильщика, три Стража, три
Ковра, два фототрофа G0, два Чернильных Парусника, Сборщик и Синяя
игла. Мир занимает 192×192 единицы, поле содержит 32×32 ячейки. В начале
в двух пятнах по 49 ячеек с 4q X. На свету растения выделяют кислород.
Пока Чистильщик несёт яд, его гибель может загрязнить новый участок.

```sh
cargo run --locked --release -p vitagene-desktop -- --filter-bay --start-paused
cargo run --locked --release -p vitagene-headless -- --scenario assets/scenarios/filter_bay.json --ticks 3600 --summary-every 60 --gas-region 11,11
```

На восьмом тике в «Активности» кнопки «Сбор X», «Очистка» и «Защита»
выбирают исполнителя, даже если его геном изменился.
На слое «Токсины» можно сравнить центры пятен в ячейках (11, 11) и (21, 21)
с водой у других косяков. В лаборатории доступны обе новые программы.

[Стоимость защиты и сравнение с отключённой очисткой](../../docs/research/filter-bay-results.md)

### `breathing_lagoon.json`

Четыре отмели, 64 основателя, чередование 240 тиков света и 60 тиков
темноты. При запуске с числом 42 в бухте на востоке карты меньше O₂.
В отчётах описаны [первые сутки](../../docs/research/breathing-lagoon-genomes.md)
и [шесть миров к концу 60-х суток](../../docs/research/breathing-lagoon-results.md).
Для контроля без мутаций в копии сценария используется `"mutation_enabled": false`.

```sh
cargo run --release -p vitagene-desktop -- --breathing-lagoon --start-paused
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/breathing_lagoon.json --ticks 300 --summary-every 60 --gas-region 61,37
```

### `pulse_corona.json`

**Пульс короны** использует [правила 11](../../docs/adr/0053-circulation.md)
и [геном G29](../genomes/reference/g29_pulse.asm). По живым связям могут
идти четыре независимых потока. Ночью выручает запас топлива. Во время
роста и после повреждения клетки запрашивают доступную энергию, биомассу
и материал мембраны. Донором может стать любая клетка с избытком.

```sh
cargo run --release -p vitagene-desktop -- --pulse-demo
cargo run --release -p vitagene-desktop -- --pulse-corona --start-paused
```

Первый запуск открывает на паузе [сохранение](pulse_corona_120.vgs) сразу
после потери трёх клеток на нижней стороне. В режиме «Активность»
при увеличении хорошо видны потоки к ране на тике 150.
На тике 210 все три места занимают новые клетки,
связанные с тканью. Второй запуск начинает с неповреждённой короны.
Обычная симуляция не содержит запрограммированных потерь.

В другом опыте на тике 120 удаляем центральный квадрат 3×3. Считаем
только новых клеток той же семьи, покрывших место потери и связанных
с исходной тканью. Каждая засчитывается один раз. В контрольных вариантах
G29 заменяем отдельные команды открытия каналов на загрузку в рабочий
регистр той же стоимости. Длина программы и канал топлива сохраняются.

| Какие каналы G29 работают помимо топлива | Первое полное закрытие | Занято на тике 720 |
|---|---:|---:|
| Энергия и оба стройматериала | 426 | 9 из 9 |
| Только стройматериалы | 600 | 9 из 9 |
| Только энергия | 696 | 9 из 9 |
| Ни один | Не закрылось | 7 из 9 |

У G28 при тех же потерях первое закрытие происходит на тике 506.
При обычном старте G29 с зерном 42 ткань может распадаться при смене
поколений. На тике 3600 крупнейшая часть содержит 20 клеток, на тике
3900 все 44 клетки снова связаны. Через 60 смен дня и ночи (тик 18 000)
из 42 живых клеток 40 входят в одну группу.

Для проверки дальней доставки отдельный опыт собирает цепочку из 17
клеток. По запросу последней клетки порция биомассы
проходит 16 связей с тика 34 по тик 64. В каждом переходе участвуют
геномы обеих сторон.

```sh
cargo test -p vitagene-scheduler --lib circulation_tests -- --nocapture
cargo test -p vitagene-headless --test solar_corona pulse_ -- --nocapture
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/pulse_corona.json --ticks 18000 --no-timing
```

Если задана `VITAGENE_PULSE_DEMO_DIR`, проверка переносимости сохранит
в этом каталоге файл `pulse-corona-120.vgs`. Существующий файл
не перезаписывается.

### `mending_corona.json`

**Регенерация короны** — 25 клеток с [геномом G28](../genomes/reference/g28_suture.asm)
и [правилами 9](../../docs/adr/0051-wound-closure.md). Клетки на краю раны
подтягиваются к свободным местам. Соседи передают им биомассу и материал
мембраны по связям. Дочерние клетки получают оставшиеся следы разрыва
и продолжают заживление в глубину.

Для наблюдения есть два старта. Первый открывает на паузе
[снимок на тике 120](mending_corona_120.vgs) сразу после одновременной потери
центрального квадрата 3×3. Второй начинает с целой ткани на тике 0.
В обычном сценарии принудительного удаления нет.

```sh
cargo run --release -p vitagene-desktop -- --mending-demo
cargo run --release -p vitagene-desktop -- --mending-corona --start-paused
```

В режиме «Активность» кнопка «У разрыва» показывает край раны.
На тиках 228–230 появляются
первые четыре дочери по углам раны. К тику 414 заняты ещё четыре места.
На тике 504 рождается клетка в центре, на 506 она присоединяется к ткани.
На тике 720 все девять исходных точек по-прежнему перекрыты разными
новыми клетками из той же связной группы. Это проверка по координатам
и связям. Между круглыми клетками могут оставаться небольшие просветы.

Контрольный опыт на том же квадрате с отключённым стягиванием даёт первое
полное закрытие на тике 602, с отключённой доставкой — на 698. Без обеих
функций к тику 720 закрыты восемь мест. Срок и устойчивость результата
зависят от геометрии и порядка потерь. При удалении центральной клетки
последней на том же тике все девять мест заняты на тике 524, а к тику 720
после смещения ткани остаются занятыми восемь.

```sh
cargo test -p vitagene-headless --test solar_corona -- --nocapture
```

Каталог повторной выгрузки снимка задаёт переменная `VITAGENE_WOUND_DEMO_DIR`
при запуске теста `multi_wound_queue_round_trips_and_replays_every_tick`.
Тест создаст в указанном каталоге `mending-corona-120.vgs` после проверки
всех состояний с тика 120 по 720. Существующий файл он не перезаписывает.

### `living_corona.json`

**Живая корона** использует [правила 7](../../docs/adr/0042-living-membrane.md).
В центре стартуют 25 клеток с [геномом G27](../genomes/reference/g27_mantle.asm).
Рядом два охотника G10 и два солнцееда G3. Укрепление соседей по связи
расходуется при укусе или проколе. На первых 120 тиках клетки №3 и №11
подают тревогу. В режиме «Активность» можно найти отправителей сигнала
и клетки, потратившие энергию на защиту.

При исходных настройках и зерне 42 на тике 2676 у старой клетки №12
заканчивается энергия на содержание. На тике 2782 клетка №58 делится,
дочь №64 перекрывает место потери и к тику 2784 устанавливает связь.
Мутации в этом опыте отключены. Зарождение замены зависит от света,
свободного места и накопленных веществ. Несколько разрывов могут разделить
Корону на части.

На тике 2780 слева от центра видна выемка между клетками с жёлтыми кольцами.
Через два тика в ней появляется маленькая клетка с оранжевым кольцом,
ещё через два — тонкая линия новой связи. Восстановление можно
проверить через сохранение на тике 2676. При повторе исходного опыта
контрольные суммы должны совпадать на каждом из 109 состояний с тика 2676
по 2784 включительно.

```sh
cargo run --release -p vitagene-desktop -- --living-corona --start-paused
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/living_corona.json --ticks 2784 --no-timing
cargo test -p vitagene-headless --test solar_corona -- --nocapture
```

### `solar_corona.json`

**Солнечная корона** показывает, как из одного генома получаются разные
участки ткани. Квадрат из 25 клеток G26 окружён четырьмя G3. Шаг между
центрами равен 2,0625 единицы мира. Поле состоит из 5 × 5 ячеек со стороной
5 единиц. На таком масштабе охотник и соседний сборщик могут достать пищу
из одной ячейки воды. Начальные запасы детрита и топлива в воде равны нулю.
Мутации в этом опыте отключены.

В режиме «Активность» видна крупнейшая группа. При исходном числе 42
на тике 20 все 25 клеток уже связаны. В первой половине дня центральная
клетка № 13 заполняет запас до 16 q топлива. С тика 240 темнеет, и центр
начинает раздавать запас. К концу первых суток в нём остаётся 5 q.
За ночь через центральную клетку проходит и новое топливо от соседей.
На тике 1800 все 32 живые клетки образуют один организм с 74 связями.
Позднее колония может разделиться при старении основателей.

Запуск с исходной расстановкой и [проверка обмена](../../apps/headless/tests/solar_corona.rs)

```sh
cargo run --release -p vitagene-desktop -- --solar-corona --start-paused
cargo run --release -p vitagene-headless -- --scenario assets/scenarios/solar_corona.json --ticks 1800 --summary-every 60 --no-timing
cargo test --release -p vitagene-headless --test solar_corona -- --nocapture
```

В стандартном мире тот же геном начинает рост с одной клетки.
Начальная геометрия «Короны» здесь не задаётся.

```sh
cargo run --release -p vitagene-headless -- --genome assets/genomes/reference/g26_corona.asm --cells 1 --ticks 1800 --summary-every 300
```

### `desktop_living.json`

**«Лагуна»** сохранена в мастере запуска. На сетке 256×256 размещены 64
основателя с шагом 4 единицы мира. В каждой ячейке поля по 24 q
нутриентов. При `seed = 42` и правилах версии 2 свет горит 480 тиков
и гаснет на 120. Вероятность мутации при делении составляет 2 %
(20 000 ppm), предел популяции — 1024 живые клетки.

Параметр `"founder_roster": "lagoon"` задаёт два повтора
[списка из 32 позиций](../../crates/runtime/scheduler/src/host.rs).
В нём 15 разных [программ из библиотеки G0–G15](../genomes/reference/README.md).
G2 в стартовую популяцию не входит. G8 перерабатывает детрит, G6, G7 и G13
образуют связи, G10 охотится на соседей. Миксотрофы G11, G12, G14 и G15
сочетают рост на свету с контактным питанием. Повторы задают начальную
численность. Дальнейшее поведение определяют программы клеток и условия мира.

Тест `scenario_launch_parity` сверяет параметры JSON с
`desktop_living_config()`, проверяет геном каждой из 64 клеток и сравнивает
результат запуска через CLI на тиках 0 и 6. Отдельная проверка в
планировщике следит за выживанием, рождениями и событиями мутаций за 700 тиков.

```sh
cargo test --locked -p vitagene-headless --test scenario_launch_parity
cargo test --locked -p vitagene-scheduler --lib -- desktop_living_scenario
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/desktop_living.json --ticks 6000 --summary-every 1000
```

### `dark_starvation.json`

Темнота и голод: свет 0, нутриенты 0, 8 клеток G0, seed 7, 140 тиков.
Фотосинтез невозможен (аккумулятор света 0); клетки тратят стартовые 512u на
поддержку и VM и погибают от `MaintenanceUnpaid` (8 смертей), возвращая
`B/M/F/D` в локальный детрит; энергия уходит в тепло/потенциал, аудит
закрыт.

```sh
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/dark_starvation.json
```

Ожидаемые строки: `final: tick=140 live_cells=0 births=0 deaths=8 ...`,
`balanced=true`, `matter_residual_raw=0 energy_residual_raw=0`.

### `s1_light_gradient.json` и `s1_light_gradient_g1.json` (S1)

Планируемый мир S1: 512×512 поле-ячеек (1 wu), 256 основателей, seed 1000
(серия `seeds_planned = 1000..1031`), 36000 тиков, световой градиент
`0.1..1.0` по X (`min_q16 = 6554`, `max_q16 = 65536`), нутриенты 24q
равномерно. `s1_light_gradient.json` использует G0, а
`s1_light_gradient_g1.json` — G1 отдельной контрольной группой (CLI грузит
один геном; смешанная популяция G0+G1 в одном мире — следующий шаг, пока
не реализована). Мутации выключены.

```sh
# Короткий прогон для проверки (полный мир и 36000 тиков — вне unit-тестов)
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/s1_light_gradient.json \
  --width 32 --height 32 --cells 8 --ticks 30 --summary-every 0
# Быстрый прогон на полном 512×512 (инициализация мира заметна в debug)
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/s1_light_gradient.json \
  --ticks 4 --summary-every 0
```

### `s2_patchy_nutrients.json` и `s2_uniform_control.json` (S2)

Планируемый мир S2: 512×512, 256 основателей, seed 2000 (серия
`2000..2031`), 36000 тиков, свет 1.0, 32 детерминированных пятна радиуса
8 поле-ячеек: 64q внутри (`4194304` raw), 2q снаружи (`131072` raw),
`nutrient_patches.seed = 2000`. `s2_uniform_control.json` — равномерный
контроль с той же суммарной массой нутриентов: `218709` raw на поле-ячейку
(точное целое: `218709 * 512² = 5654 * 64q + 256490 * 2q`; подтверждено
тестом `s2_uniform_control_scenario_has_equal_total_nutrient_mass` и
headless-прогоном на тике 0: `matter_total_raw = 57534578688` совпадает у
обоих сценариев).

```sh
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/s2_patchy_nutrients.json \
  --width 32 --height 32 --cells 8 --ticks 60 --summary-every 0
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/s2_uniform_control.json \
  --width 32 --height 32 --cells 8 --ticks 60 --summary-every 0
```

### `s3_periodic_stress.json` (S3)

Планируемый мир S3: 512×512, 256 основателей, seed 3000 (серия
`3000..3031`), 36000 тиков (10 циклов по 600), световой цикл 600 тиков:
480 ярких на 1.0 (`65536`) + 120 тёмных на 0.0 (`0`), нутриенты 24q
равномерно, G0. Тёмная фаза начинается на тике 480 (фаза
`tick % 600`); на тике 600 снова светлая фаза.

```sh
cargo run -q -p vitagene-headless -- --scenario assets/scenarios/s3_periodic_stress.json \
  --width 32 --height 32 --cells 8 --ticks 600 --summary-every 0
```

### Прямые CLI-запуски (без сценария)

```sh
# Восемь клеток G0 дают восемь потомков к тику 104
cargo run -q -p vitagene-headless -- --seed 42 --ticks 104 --cells 8

# Другой seed и мир
cargo run -q -p vitagene-headless -- --seed 7 --ticks 60 --cells 4 --width 24 --height 24

# Бенчмарк пропускной способности (release)
cargo build --release -p vitagene-headless
./target/release/vitagene-headless --bench --cells 1000 --ticks 30
./target/release/vitagene-headless --bench --cells 10000 --ticks 30
```

## Будущее (этапы 4+)

Полные сценарии S1–S3 на 512×512 и 36000 тиков требуют release-прогона и
отдельного бенчмарка; unit/интеграционные тесты используют короткие тики и
(для S1–S3) CLI-перекрытия `--width/--height/--cells/--ticks`. Смешанные
популяции (`founders` v2), явные позиции, токсичные/температурные пятна,
температурный цикл, абиотическое разложение и политика O2/CO2 реализованы в
VIT-113; длинные серии S4–S8, источники/стоки и импульсы через host v2,
острова для видообразования и полный `ruleset_hash`-отчёт остаются
следующими шагами. См.
[docs/03-world-chemistry-metabolism.md](../../docs/03-world-chemistry-metabolism.md)
и [docs/adr/0009-economy-v1.md](../../docs/adr/0009-economy-v1.md).

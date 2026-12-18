# scenarios

Сценарии миров для headless-CLI (`vitagene-headless --scenario <json>`):
конфигурация поверх `SimConfig::default()`. Явные аргументы CLI (`--seed`,
`--ticks`, `--cells`, `--width`, `--height`, `--max-cells`, `--genome`,
`--summary-every`) перекрывают поля сценария.

## Формат JSON (v1, вертикальный срез)

Все поля необязательны; неизвестные поля отклоняются (`deny_unknown_fields`).
Числа — целые/raw Q16.16 (никаких float в конфиге):

| Поле | Тип | Смысл |
| --- | --- | --- |
| `name` | string | имя сценария для вывода |
| `genome` | string | путь к `.asm`; относительный — от каталога файла сценария |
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
| `nutrients_q16` | i32 | равномерные нутриенты поля `Nutrients` (Q16.16 `q` на поле-ячейку; 65536 = 1q) |
| `toxins_q16` | i32 | равномерные токсины поля `Toxins` (Q16.16 `q` на поле-ячейку) |
| `temperature_q16` | i32 | равномерная температура (вне материального аудита) |
| `initial_fuel_raw`, `initial_detritus_raw` | i64 | стартовые локальные `F`/`D` на поле-ячейку (raw Q16.16 `q`) |
| `mutation_enabled` | bool | включить мутации при делении |
| `mutation_rate_ppm` | u32 | вероятность мутации на деление, ppm (`0..=1_000_000`) |
| `summary_every` | u64 | период печати summary в тиках (0 — только финал) |

Химия полей в JSON-схеме v1 не переопределяется (используются значения
`SimConfig::default`: диффузия света 1/16, нутриентов 1/8, токсинов 1/16,
сигнала 1/4; распад сигнала 1/4; распад материальных каналов запрещён).
Распад `Nutrients`/`Toxins` в `SimConfig::validate` отклоняется, чтобы
материальный аудит закрывался точно.

## Сценарии

### `genesis_phototroph.json`

Базовый световой мир: 32×32 поле-ячеек (1 wu), 8 основателей G0 на шаге
4 wu, свет 1.0, нутриенты 24q на поле-ячейку, 120 тиков (2 с), seed 42,
мутации выключены. Каждая клетка делится на тике 100 → 16 живых клеток,
8 рождений, 0 смертей; аудит массы/энергии закрыт на каждом тике.

```sh
cargo run -q -p vitagene-headless -- --scenario scenarios/genesis_phototroph.json
```

Ожидаемые строки: `scenario=genesis_phototroph`, `final: tick=120 live_cells=16
births=8 deaths=0 ... genomes=1 lineage_nodes=1`, `audit: ... balanced=true`.

### `dark_starvation.json`

Темнота и голод: свет 0, нутриенты 0, 8 клеток G0, seed 7, 140 тиков.
Фотосинтез невозможен (аккумулятор света 0); клетки тратят стартовые 512u на
поддержку и VM и погибают от `MaintenanceUnpaid` (8 смертей), возвращая
`B/M/F/D` в локальный детрит; энергия уходит в тепло/потенциал, аудит
закрыт.

```sh
cargo run -q -p vitagene-headless -- --scenario scenarios/dark_starvation.json
```

Ожидаемые строки: `final: tick=140 live_cells=0 births=0 deaths=8 ...`,
`balanced=true`, `matter_residual_raw=0 energy_residual_raw=0`.

### Прямые CLI-запуски (без сценария)

```sh
# 8 клеток G0, 100 тиков: 8 делений, 16 клеток
cargo run -q -p vitagene-headless -- --seed 42 --ticks 100 --cells 8

# Другой seed и мир
cargo run -q -p vitagene-headless -- --seed 7 --ticks 60 --cells 4 --width 24 --height 24

# Бенчмарк пропускной способности (release)
cargo build --release -p vitagene-headless
./target/release/vitagene-headless --bench --cells 1000 --ticks 30
./target/release/vitagene-headless --bench --cells 10000 --ticks 30
```

## Будущее (этапы 4+)

День/ночь, сезоны, источники/стоки, токсичные зоны, острова для
видообразования, стрессовые условия для checkpoint-триггеров и `ruleset_hash`
появятся вместе с персистентностью и эволюционными сценариями. См.
[docs/03-world-chemistry-metabolism.md](../docs/03-world-chemistry-metabolism.md).

//! Observational summaries only. No rounded value feeds back into the world.
use super::{Checkpoint, Design, Q_RAW};

type Worlds = Vec<[Checkpoint; 3]>;
const FIRST: usize = 0;
const MIDDLE: usize = 1;
const LAST: usize = 2;

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values = values.collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    (values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.0
}

fn quantity(raw: i64) -> f64 {
    raw as f64 / Q_RAW as f64
}

fn coexist(row: &Checkpoint) -> bool {
    row.descendants.iter().all(|n| *n > 0)
}

fn paired(rows: &[Worlds], a: usize, b: usize, at: usize) {
    let mut wins = [0; 2];
    let mut ties = [0; 2];
    let mut both = 0;
    let mut discordant = [0; 2];
    for trial in rows {
        let left = &trial[a][at];
        let right = &trial[b][at];
        for i in 0..2 {
            wins[i] += usize::from(left.descendants[i] > right.descendants[i]);
            ties[i] += usize::from(left.descendants[i] == right.descendants[i]);
        }
        both += usize::from((0..2).all(|i| left.descendants[i] > right.descendants[i]));
        match (coexist(left), coexist(right)) {
            (true, false) => discordant[0] += 1,
            (false, true) => discordant[1] += 1,
            _ => {}
        }
    }
    let names = Design::variants().map(Design::name).collect::<Vec<_>>();
    println!(
        "CONTRAST {} {} {} wins={wins:?} ties={ties:?} both={both} discordant={discordant:?}",
        names[a], names[b], rows[0][a][at].tick
    );
    if (a, b, at) == (0, 1, LAST) {
        // Exact paired test conditional on the number of discordant starts.
        let n = discordant[0] + discordant[1];
        let mut coefficient = 1_u64;
        let mut tail = 1_u64;
        for i in 1..=discordant[0].min(discordant[1]) {
            coefficient = coefficient * (n - i + 1) / i;
            tail += coefficient;
        }
        let p = (2.0 * tail as f64 / (1_u64 << n) as f64).min(1.0);
        println!(
            "PRIMARY n={} discordant={n} two_sided_p={p:.9e}",
            rows.len()
        );
    }
}

fn describe(rows: &[Worlds], variant: usize, at: usize, design: Design) {
    let trials = rows
        .iter()
        .map(|seed| &seed[variant][at])
        .collect::<Vec<_>>();
    let mid = |read: fn(&Checkpoint) -> f64| median(trials.iter().copied().map(read));
    let name = design.name();
    let tick = trials[0].tick;
    let with_both = trials.iter().filter(|row| coexist(row)).count();
    let extinct = trials
        .iter()
        .filter(|row| row.hunters == 0 && row.live_founders == [0, 0] && row.descendants == [0, 0])
        .count();
    let mat = mid(|r| r.descendants[0] as f64);
    let fil = mid(|r| r.descendants[1] as f64);
    let from_mat = mid(|r| r.live_founders[0] as f64);
    let from_fil = mid(|r| r.live_founders[1] as f64);
    let hunters = mid(|r| r.hunters as f64);
    let alive_pairs = mid(|r| r.surviving_pairs as f64);
    let uptake = mid(|r| quantity(r.window.uptake_raw));
    let converted = mid(|r| quantity(r.window.converted_raw));
    let stock = mid(|r| quantity(r.body_raw));
    let water = mid(|r| quantity(r.water_raw));
    let mat_damage = mid(|r| quantity(r.window.founder_x_damage_raw[0]));
    let fil_damage = mid(|r| quantity(r.window.founder_x_damage_raw[1]));
    let bites = mid(|r| r.window.bites as f64);
    println!(
        "SUMMARY {name} {tick} M/F={mat}/{fil} founders={from_mat}/{from_fil} pairs={alive_pairs} both={with_both} empty={extinct} H={hunters} bites={bites} uptake={uptake:.2} converted={converted} stock={stock:.3} water={water:.3} dmg={mat_damage:.2}/{fil_damage:.2}"
    );
    for day in [true, false] {
        let phases = trials
            .iter()
            .map(|row| {
                if day {
                    row.window.day
                } else {
                    row.window.night
                }
            })
            .collect::<Vec<_>>();
        let x = median(
            phases
                .iter()
                .map(|s| quantity(s.local_x_raw) / s.samples as f64),
        );
        let o2 = median(
            phases
                .iter()
                .map(|s| quantity(s.local_o2_raw) / s.samples as f64),
        );
        let refusals = phases
            .iter()
            .filter(|s| s.gas_attempts > 0)
            .map(|s| 100.0 * s.gas_refusals as f64 / s.gas_attempts as f64)
            .collect::<Vec<_>>();
        let n = refusals.len();
        let pct = if n == 0 {
            String::from("n/a")
        } else {
            format!("{:.3}", median(refusals.into_iter()))
        };
        let oxygen = median(phases.iter().map(|s| s.o2_refusals as f64));
        let rinse_denied = median(phases.iter().map(|s| s.rinse_o2_refusals as f64));
        let rinse_done = median(phases.iter().map(|s| s.rinse_successes as f64));
        let photos = median(phases.iter().map(|s| s.mat_photos as f64));
        let breath_m = median(phases.iter().map(|s| s.mat_breaths as f64));
        let breath_f = median(phases.iter().map(|s| s.filter_breaths as f64));
        let phase = if day { "day" } else { "night" };
        println!(
            "PHASE {name} {tick} {phase} X={x:.4} O2={o2:.3} refusals%={pct} n={n} oxygen={oxygen} rinse_ok/noO2={rinse_done}/{rinse_denied} photos={photos} breath={breath_m}/{breath_f}"
        );
    }
}

pub(super) fn screen() {
    let rows = (22400..22432)
        .map(|seed| {
            let series = Design::variants()
                .map(|d| super::run(seed, d))
                .collect::<Worlds>();
            let outcomes = series
                .iter()
                .map(|samples| {
                    let [m, f] = samples[LAST].descendants;
                    format!("{m}/{f}")
                })
                .collect::<Vec<_>>()
                .join(" | ");
            println!("SEED | {seed} | {outcomes} |");
            series
        })
        .collect::<Vec<_>>();
    for at in [FIRST, MIDDLE, LAST] {
        for (i, d) in Design::variants().enumerate() {
            describe(&rows, i, at, d);
        }
        if at != FIRST {
            for (a, b) in [(0, 1), (0, 2), (1, 3), (4, 5), (4, 6), (5, 7)] {
                paired(&rows, a, b, at);
            }
        }
    }
}

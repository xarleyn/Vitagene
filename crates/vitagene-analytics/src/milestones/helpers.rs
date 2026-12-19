use std::collections::VecDeque;

use vitagene_core::{Fx, Tick};

pub(super) fn median_population(samples: &VecDeque<(Tick, u32)>) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let mut values: Vec<u32> = samples.iter().map(|(_, population)| *population).collect();
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(
            u32::try_from((u64::from(values[mid - 1]) + u64::from(values[mid])) / 2)
                .unwrap_or(u32::MAX),
        )
    }
}

pub(super) fn initial_next_threshold(
    high_water_x2: Option<u64>,
    high_water: Option<Fx>,
    step: u32,
) -> u32 {
    if step == 0 {
        return 0;
    }
    let whole = if let Some(x2) = high_water_x2 {
        x2 / 2
    } else if let Some(value) = high_water {
        u64::try_from(value.floor().max(0)).unwrap_or(0)
    } else {
        0
    };
    let level = whole / u64::from(step);
    let next = level.saturating_add(1).saturating_mul(u64::from(step));
    u32::try_from(next).unwrap_or(u32::MAX)
}

pub(super) fn advance_thresholds(mut next: u32, median_x2: u64, step: u32) -> (Option<u32>, u32) {
    if step == 0 {
        return (None, next);
    }
    if next == 0 {
        next = step;
    }
    let mut highest: Option<u32> = None;
    loop {
        let threshold_x2 = u64::from(next).saturating_mul(2);
        if median_x2 < threshold_x2 {
            break;
        }
        highest = Some(next);
        match next.checked_add(step) {
            Some(value) => next = value,
            None => {
                next = u32::MAX;
                break;
            }
        }
    }
    (highest, next)
}

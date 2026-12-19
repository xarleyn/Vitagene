use vitagene_core::Fx;

use crate::inputs::{ActionIntent, CellActions};
use crate::state::VmState;

pub(super) fn write_reg(
    state: &mut VmState,
    reg: u8,
    value: i32,
    reg_write: &mut Option<(u8, i32)>,
) {
    let index = (reg as usize) & 0xF;
    state.registers[index] = value;
    *reg_write = Some((index as u8, value));
}

pub(super) fn push_action(
    actions: &mut CellActions,
    intent: ActionIntent,
    recorded: &mut Option<ActionIntent>,
) {
    let _ = actions.push(intent);
    *recorded = Some(intent);
}

/// Valid memory word address (`0..16`), or `None` when out of bounds.
pub(super) fn memory_address(address: i32) -> Option<usize> {
    let word_count = vitagene_genome::MEMORY_BYTES / 4;
    if address < 0 || (address as usize) >= word_count {
        None
    } else {
        Some(address as usize)
    }
}

/// Saturating Q16.16 multiply using canonical core [`Fx`] semantics
/// (round to nearest, ties away from zero, then clamp to `i32`).
pub(super) fn q_mul(a: i32, b: i32) -> i32 {
    Fx::from_raw(a).saturating_mul(Fx::from_raw(b)).raw()
}

/// Saturating Q16.16 divide (`(a << 16) / b`, truncated toward zero, then
/// clamped to `i32`). Caller checks `b != 0`.
pub(super) fn q_div(a: i32, b: i32) -> i32 {
    Fx::from_raw(a).saturating_div(Fx::from_raw(b)).raw()
}

use super::*;
use crate::config::{DORMANCY_WORD, DORMANT_UPKEEP_DIVISOR};

/// A request is sampled after execution, so waking up and acting in the same
/// pass is possible. No separate latch needs to be restored.
pub(super) fn asleep(rules: crate::Ruleset, state: &VmState) -> bool {
    rules.uses_toxin_respiration() && state.memory_word(DORMANCY_WORD) == Fx::ONE_RAW as u32
}

pub(super) fn upkeep(cost: i64) -> i64 {
    cost / DORMANT_UPKEEP_DIVISOR + i64::from(cost % DORMANT_UPKEEP_DIVISOR != 0)
}

impl Simulation {
    /// Whether a live cell is currently requesting metabolic dormancy.
    pub fn is_dormant(&self, id: CellId) -> bool {
        self.config.ruleset.uses_toxin_respiration()
            && self
                .vm_states
                .get(&id)
                .is_some_and(|s| asleep(self.config.ruleset, s))
    }
}

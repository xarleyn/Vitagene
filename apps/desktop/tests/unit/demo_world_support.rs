use super::*;

/// Cell-count presets used by the synthetic-source tests.
pub(crate) const DENSITY_PRESETS: [usize; 3] = [2_500, 5_000, 10_000];

impl DemoWorld {
    pub(crate) fn cell_count(&self) -> usize {
        self.cell_count
    }

    pub(crate) fn bond_count(&self) -> usize {
        self.bonds.len()
    }
}

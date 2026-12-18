//! Honest placeholder for data that is not exposed by a public API.

use std::fmt;

/// Marks a value that cannot be provided because the public API does not
/// expose it. Carries a deterministic static reason instead of a guessed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Unavailable {
    /// Static reason why the value is unavailable; keeps snapshots deterministic.
    pub reason: &'static str,
}

impl Unavailable {
    /// Create an unavailable marker with a stable static reason.
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Unavailable({})", self.reason)
    }
}

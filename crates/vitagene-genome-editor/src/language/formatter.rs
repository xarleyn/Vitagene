//! Assembly formatter scaffold (VIT-124).

use std::fmt;

/// Error returned by the formatter scaffold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
    /// Deterministic human-readable message.
    pub message: String,
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FormatError {}

/// Formatter placeholder.
///
/// VIT-124 implements canonical assembly formatting using the shared
/// assembler syntax; the scaffold currently returns the input unchanged.
#[derive(Debug, Clone, Copy, Default)]
pub struct Formatter;

impl Formatter {
    /// Create a formatter.
    pub const fn new() -> Self {
        Self
    }

    /// Format assembly source.
    pub fn format(&self, source: &str) -> Result<String, FormatError> {
        Ok(source.to_string())
    }
}

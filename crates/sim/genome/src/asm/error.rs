use crate::genome::GenomeError;

/// Diagnostic error returned by the assembler.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsmError {
    /// General syntax error with source line number.
    #[error("line {line}: {message}")]
    Syntax {
        /// 1-based source line.
        line: usize,
        /// Human-readable message.
        message: String,
    },
    /// Mnemonic is not an ISA v1 opcode.
    #[error("line {line}: unknown mnemonic `{mnemonic}`")]
    UnknownMnemonic {
        /// 1-based source line.
        line: usize,
        /// Offending mnemonic.
        mnemonic: String,
    },
    /// Register token is not `R0..R15`.
    #[error("line {line}: invalid register `{text}`")]
    InvalidRegister {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
    },
    /// Numeric literal could not be parsed as Q16.16.
    #[error("line {line}: invalid literal `{text}`: {reason}")]
    InvalidLiteral {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
        /// Parse failure reason.
        reason: String,
    },
    /// Channel name or id was not recognized.
    #[error("line {line}: unknown channel `{text}`")]
    UnknownChannel {
        /// 1-based source line.
        line: usize,
        /// Offending token.
        text: String,
    },
    /// Jump target label was never defined in the gene.
    #[error("line {line}: undefined label `{label}`")]
    UndefinedLabel {
        /// 1-based source line.
        line: usize,
        /// Label name.
        label: String,
    },
    /// Label was defined more than once in the same gene.
    #[error("line {line}: duplicate label `{label}`")]
    DuplicateLabel {
        /// 1-based source line.
        line: usize,
        /// Label name.
        label: String,
    },
    /// `EXPRESS`/`SILENCE` referenced an unknown gene name.
    #[error("line {line}: unknown gene `{name}`")]
    UnknownGene {
        /// 1-based source line.
        line: usize,
        /// Gene name.
        name: String,
    },
    /// Assemble-time limit was exceeded.
    #[error("line {line}: {message}")]
    Limit {
        /// 1-based source line.
        line: usize,
        /// Limit description.
        message: String,
    },
    /// Final genome validation failed.
    #[error("genome validation failed: {0}")]
    Genome(#[from] GenomeError),
}

impl AsmError {
    pub(super) fn syntax(line: usize, message: impl Into<String>) -> Self {
        AsmError::Syntax {
            line,
            message: message.into(),
        }
    }

    pub(super) fn limit(line: usize, message: impl Into<String>) -> Self {
        AsmError::Limit {
            line,
            message: message.into(),
        }
    }
}

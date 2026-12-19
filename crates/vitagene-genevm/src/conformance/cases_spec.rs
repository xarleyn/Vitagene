use super::types::ConformanceStatus;

// ---------------------------------------------------------------------------
// Documented specification gap
// ---------------------------------------------------------------------------

pub(super) fn case_express_silence_idempotent_policy() -> ConformanceStatus {
    ConformanceStatus::spec_gap(
        "docs/13-debugger-contract.md §13.6 states that EXPRESS on an already-active gene and \
         SILENCE on an already-silenced gene raise InvalidOperand, while \
         crates/vitagene-genevm/src/vm.rs treats in-range EXPRESS/SILENCE as idempotent \
         operations that emit an action without faulting. Which policy is normative for ISA v1?",
    )
}

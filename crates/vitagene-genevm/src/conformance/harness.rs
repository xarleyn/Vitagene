use std::fmt;

use vitagene_genome::{Gene, Genome, Instruction, assemble};

use super::types::ConformanceStatus;

pub(super) fn finish(result: Result<(), ConformanceStatus>) -> ConformanceStatus {
    match result {
        Ok(()) => ConformanceStatus::Pass,
        Err(status) => status,
    }
}

macro_rules! case_fn {
    ($name:ident, $body:block) => {
        pub(super) fn $name() -> ConformanceStatus {
            fn inner() -> Result<(), ConformanceStatus> $body
            finish(inner())
        }
    };
}

pub(super) fn check<T: PartialEq + fmt::Debug>(
    label: &str,
    expected: T,
    actual: T,
) -> Result<(), ConformanceStatus> {
    if expected == actual {
        Ok(())
    } else {
        Err(ConformanceStatus::fail(
            format!("{label}: {expected:?}"),
            format!("{label}: {actual:?}"),
        ))
    }
}

macro_rules! ensure {
    ($label:expr, $expected:expr, $actual:expr) => {
        check($label, $expected, $actual)?
    };
}

pub(super) fn assemble_ok(source: &str) -> Result<Genome, ConformanceStatus> {
    assemble(source).map_err(|err| {
        ConformanceStatus::fail(
            format!("valid fixture assembly ({source:?})"),
            format!("AsmError: {err}"),
        )
    })
}

pub(super) fn raw_gene(name: &str, instructions: Vec<Instruction>) -> Genome {
    Genome::new(vec![Gene::new(name, instructions)])
}

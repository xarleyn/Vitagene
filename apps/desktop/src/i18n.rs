//! Deterministic string catalog for the Vitagene desktop UI.
//!
//! Rules (`docs/06-interface-gpui.md` §6.9):
//! - EN is the default language, RU is the second catalog;
//! - ISA mnemonics, stable IDs and units (`u`, `E`, `Q16.16`, `raw`, `Hz`)
//!   are never translated;
//! - an unknown key returns an explicit `⟦missing:key⟧` marker instead of
//!   silently falling back to raw key text;
//! - a key present in EN but missing from RU falls back to EN with an explicit
//!   `⟦EN fallback:key⟧` marker so catalog drift is visible in tests/UI;
//! - user-provided strings are sanitized before display.

mod en_1;
mod en_2;
mod en_3;
mod en_4;
mod en_5;
mod en_6;
mod en_7;
mod en_8;
mod nexus;
mod ru_1;
mod ru_2;
mod ru_3;
mod ru_4;
mod ru_5;
mod ru_6;
mod ru_7;
mod ru_8;
use en_1::EN_1;
#[allow(unused_imports)]
use en_1::*;
use en_2::EN_2;
#[allow(unused_imports)]
use en_2::*;
use en_3::EN_3;
#[allow(unused_imports)]
use en_3::*;
use en_4::EN_4;
#[allow(unused_imports)]
use en_4::*;
use en_5::EN_5;
#[allow(unused_imports)]
use en_5::*;
use en_6::EN_6;
#[allow(unused_imports)]
use en_6::*;
use en_7::EN_7;
#[allow(unused_imports)]
use en_7::*;
use en_8::EN_8;
#[allow(unused_imports)]
use en_8::*;
use nexus::{NEXUS_EN, NEXUS_RU};
use ru_1::RU_1;
#[allow(unused_imports)]
use ru_1::*;
use ru_2::RU_2;
#[allow(unused_imports)]
use ru_2::*;
use ru_3::RU_3;
#[allow(unused_imports)]
use ru_3::*;
use ru_4::RU_4;
#[allow(unused_imports)]
use ru_4::*;
use ru_5::RU_5;
#[allow(unused_imports)]
use ru_5::*;
use ru_6::RU_6;
#[allow(unused_imports)]
use ru_6::*;
use ru_7::RU_7;
#[allow(unused_imports)]
use ru_7::*;
use ru_8::RU_8;
#[allow(unused_imports)]
use ru_8::*;
/// UI language. Kept UI-local; never sent to the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Language {
    #[default]
    En,
    Ru,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Ru];

    /// Stable language code (also used by local session serialization).
    pub const fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Ru => "ru",
        }
    }

    /// Endonym shown in the language picker (not translated).
    pub const fn endonym(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Ru => "Русский",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Language::En),
            "ru" => Some(Language::Ru),
            _ => None,
        }
    }
}

/// Canonical ISA v1 mnemonics in opcode order (`docs/isa-v1.md` §2). These
/// tokens are deliberately untranslated in every language.
pub const ISA_V1_MNEMONICS: [&str; 45] = [
    "ADD",
    "SUB",
    "MUL",
    "DIV",
    "MIN",
    "MAX",
    "CMP",
    "AND",
    "OR",
    "NOT",
    "JMP",
    "JEQ",
    "JNE",
    "JLT",
    "JGE",
    "SKIP",
    "HALT",
    "LOAD",
    "STORE",
    "INC",
    "DEC",
    "SENSE",
    "SCAN",
    "GRADIENT",
    "MOVE",
    "ROTATE",
    "THRUST",
    "ABSORB",
    "SYNTHESIZE",
    "CONVERT",
    "EMIT",
    "RECEIVE",
    "ATTACH",
    "DETACH",
    "TRANSFER",
    "REPLICATE",
    "DIVIDE",
    "EXPRESS",
    "SILENCE",
    "REPAIR",
    "REINFORCE",
    "DIGEST",
    "PUNCTURE",
    "EXCHANGE",
    "INTEGRATE",
];

/// Sanitizes UI/user strings before display: control characters are replaced
/// with a visible middle dot so terminal/UI chrome cannot be spoofed.
pub fn sanitize_display(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{202e}' | '\u{2066}' | '\u{2069}') {
                '·'
            } else {
                ch
            }
        })
        .collect()
}

/// Concatenates catalog sections into one static slice (preserves order).
macro_rules! concat_catalogs {
    ($($name:ident),+ $(,)?) => {{
        const TOTAL: usize = 0 $(+ $name.len())+;
        const OUT: [(&'static str, &'static str); TOTAL] = {
            let mut out = [("", ""); TOTAL];
            let mut offset = 0;
            $(
                let section = $name;
                let mut i = 0;
                while i < section.len() {
                    out[offset + i] = section[i];
                    i += 1;
                }
                offset += section.len();
            )+
            let _ = offset;
            out
        };
        &OUT
    }};
}

pub const CATALOG_EN: &[(&str, &str)] =
    concat_catalogs!(EN_1, EN_2, EN_3, EN_4, EN_5, EN_6, EN_7, EN_8, NEXUS_EN);
pub const CATALOG_RU: &[(&str, &str)] =
    concat_catalogs!(RU_1, RU_2, RU_3, RU_4, RU_5, RU_6, RU_7, RU_8, NEXUS_RU);

/// Deterministic linear lookup in one catalog (catalogs are small and kept in
/// source order; no hash-map iteration is involved).
fn find_in(catalog: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    catalog
        .iter()
        .find_map(|(candidate, value)| (*candidate == key).then_some(*value))
}

/// Resolves a key against explicit catalogs. Missing RU entries fall back to
/// EN with an explicit marker; unknown keys return an explicit missing marker.
pub fn resolve_from(
    en: &'static [(&'static str, &'static str)],
    ru: &'static [(&'static str, &'static str)],
    lang: Language,
    key: &str,
) -> String {
    let primary = match lang {
        Language::En => en,
        Language::Ru => ru,
    };
    if let Some(value) = find_in(primary, key) {
        return value.to_string();
    }
    if lang == Language::Ru
        && let Some(value) = find_in(en, key)
    {
        return format!("⟦EN fallback:{key}⟧ {value}");
    }
    format!("⟦missing:{key}⟧")
}

/// Translates a catalog key for the active UI language.
pub fn tr(lang: Language, key: &str) -> String {
    resolve_from(CATALOG_EN, CATALOG_RU, lang, key)
}

/// Fills `{}` placeholders in a localized catalog string from left to right.
pub fn tr_fmt(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

#[cfg(test)]
#[path = "../tests/unit/i18n_coverage_tests.rs"]
mod i18n_coverage_tests;

/// Returns true when both catalogs contain exactly the same key set and no
/// duplicate keys. Kept public for headless catalog-integrity tests and UI
/// diagnostics.
pub fn catalog_parity_report() -> Result<(), String> {
    let mut en_keys: Vec<&str> = CATALOG_EN.iter().map(|(key, _)| *key).collect();
    let mut ru_keys: Vec<&str> = CATALOG_RU.iter().map(|(key, _)| *key).collect();
    en_keys.sort_unstable();
    ru_keys.sort_unstable();
    if let Some(pair) = en_keys.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate EN key: {}", pair[0]));
    }
    if let Some(pair) = ru_keys.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate RU key: {}", pair[0]));
    }
    if let Some(key) = en_keys.iter().find(|key| !ru_keys.contains(key)) {
        return Err(format!("key missing from RU catalog: {key}"));
    }
    if let Some(key) = ru_keys.iter().find(|key| !en_keys.contains(key)) {
        return Err(format!("key missing from EN catalog: {key}"));
    }
    Ok(())
}

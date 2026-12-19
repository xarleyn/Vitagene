//! Snippet parsing, tab stops and built-in completion templates (VIT-127).
//!
//! Snippet syntax supports `$1`, `${1:placeholder}`, `$0` and backslash
//! escaping (`\$`, `\\`, `\}`). Expansion is deterministic and purely
//! textual: it never mutates a document or touches any editor state.

use crate::syntax::SourceSpan;

/// One tab stop in an expanded snippet.
///
/// `span` is a byte range relative to the start of the expanded text (the
/// range of the placeholder text, or an empty range for `$1`/`$0`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TabStop {
    /// Snippet tab-stop index (`0` is the final cursor).
    pub index: u32,
    /// Byte range in the expanded snippet text.
    pub span: SourceSpan,
    /// Placeholder text (`${1:name}`) when present.
    pub placeholder: Option<String>,
}

/// Result of expanding one snippet template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedSnippet {
    /// Ready-to-insert text with snippet markers removed.
    pub text: String,
    /// Tab stops in order of occurrence in `text`.
    pub tab_stops: Vec<TabStop>,
}

/// Expand a snippet template into plain text and tab stops.
///
/// Escapes are resolved (`\$` -> `$`, `\\` -> `\`, `\}` -> `}`). Unsupported
/// or malformed constructs are preserved as literal text.
pub fn expand_snippet(template: &str) -> ExpandedSnippet {
    let mut text = String::with_capacity(template.len());
    let mut tab_stops = Vec::new();
    let mut cursor = 0usize;
    while cursor < template.len() {
        let Some(ch) = template[cursor..].chars().next() else {
            break;
        };
        match ch {
            '\\' => {
                let next_start = cursor + ch.len_utf8();
                if next_start < template.len()
                    && let Some(next) = template[next_start..].chars().next()
                {
                    text.push(next);
                    cursor = next_start + next.len_utf8();
                } else {
                    text.push('\\');
                    cursor = next_start;
                }
            }
            '$' => {
                if let Some((end, stop)) = parse_tab_stop(template, cursor, &mut text) {
                    tab_stops.push(stop);
                    cursor = end;
                } else {
                    text.push('$');
                    cursor += 1;
                }
            }
            _ => {
                text.push(ch);
                cursor += ch.len_utf8();
            }
        }
    }
    ExpandedSnippet { text, tab_stops }
}

/// Parse a `$N`, `${N}`, `${N:placeholder}` construct at `start`.
///
/// Returns `(next_cursor, tab_stop)` or `None` when the construct is
/// malformed and the caller should emit `$` literally.
fn parse_tab_stop(template: &str, start: usize, text: &mut String) -> Option<(usize, TabStop)> {
    let after_dollar = start + 1;
    if after_dollar >= template.len() {
        return None;
    }
    let next = template[after_dollar..].chars().next()?;
    if next.is_ascii_digit() {
        let end = scan_digits(template, after_dollar);
        let index = template[after_dollar..end].parse::<u32>().ok()?;
        let pos = text.len();
        return Some((
            end,
            TabStop {
                index,
                span: SourceSpan::new(pos, pos),
                placeholder: None,
            },
        ));
    }
    if next != '{' {
        return None;
    }
    let digits_start = after_dollar + 1;
    let digits_end = scan_digits(template, digits_start);
    if digits_end == digits_start {
        return None;
    }
    let index = template[digits_start..digits_end].parse::<u32>().ok()?;
    if digits_end >= template.len() {
        return None;
    }
    match template.as_bytes()[digits_end] {
        b'}' => {
            let pos = text.len();
            Some((
                digits_end + 1,
                TabStop {
                    index,
                    span: SourceSpan::new(pos, pos),
                    placeholder: None,
                },
            ))
        }
        b':' => {
            let placeholder_start = digits_end + 1;
            let mut cursor = placeholder_start;
            let mut placeholder = String::new();
            let mut closed = false;
            while cursor < template.len() {
                let Some(ch) = template[cursor..].chars().next() else {
                    break;
                };
                if ch == '\\' {
                    let next_start = cursor + ch.len_utf8();
                    if next_start < template.len()
                        && let Some(escaped) = template[next_start..].chars().next()
                    {
                        placeholder.push(escaped);
                        cursor = next_start + escaped.len_utf8();
                    } else {
                        placeholder.push('\\');
                        cursor = next_start;
                    }
                } else if ch == '}' {
                    closed = true;
                    cursor += 1;
                    break;
                } else {
                    placeholder.push(ch);
                    cursor += ch.len_utf8();
                }
            }
            if !closed {
                return None;
            }
            let span_start = text.len();
            text.push_str(&placeholder);
            let span_end = text.len();
            Some((
                cursor,
                TabStop {
                    index,
                    span: SourceSpan::new(span_start, span_end),
                    placeholder: Some(placeholder),
                },
            ))
        }
        _ => None,
    }
}

fn scan_digits(template: &str, start: usize) -> usize {
    let bytes = template.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    end
}

/// Scope in which a snippet template is offered by the completion provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnippetScope {
    /// Top-level statements outside `GENE ... END`.
    TopLevel,
    /// `GENE` header attributes (`PRIORITY`, `COST`, `WHEN`).
    GeneHeader,
    /// `WHEN` promoter conditions and joiners.
    Promoter,
    /// Statements inside a gene body.
    GeneBody,
}

/// Built-in snippet template metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnippetTemplate {
    /// Display label in the completion popup.
    pub label: &'static str,
    /// Short detail line.
    pub detail: &'static str,
    /// Longer documentation text.
    pub documentation: &'static str,
    /// Snippet body with tab stops.
    pub template: &'static str,
    /// Context scope where the template is offered.
    pub scope: SnippetScope,
}

static BUILTIN_SNIPPETS: &[SnippetTemplate] = &[
    SnippetTemplate {
        label: "GENE ... END",
        detail: "GENE <Name> ... END block",
        documentation: "Create a gene block with a name placeholder and an indented body.",
        template: "GENE ${1:Name}\n    $0\nEND",
        scope: SnippetScope::TopLevel,
    },
    SnippetTemplate {
        label: "CONST ...",
        detail: "CONST <q16.16>",
        documentation: "Add one Q16.16 literal to the genome constant pool.",
        template: "CONST ${1:0.0}",
        scope: SnippetScope::TopLevel,
    },
    SnippetTemplate {
        label: "NONCODING ...",
        detail: "NONCODING <hex>",
        documentation: "Add a non-coding hex byte region to the genome.",
        template: "NONCODING ${1:DEADBEEF}",
        scope: SnippetScope::TopLevel,
    },
    SnippetTemplate {
        label: "MUTATOR ...",
        detail: "MUTATOR FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 x u16>",
        documentation: "Add a VGEN v2 mutator locus with fidelity, crossover and nine weights.",
        template: "MUTATOR FIDELITY ${1:0.25} CROSSOVER ${2:1} WEIGHTS ${3:1} ${4:1} ${5:1} ${6:1} ${7:1} ${8:1} ${9:1} ${10:1} ${11:1}",
        scope: SnippetScope::TopLevel,
    },
    SnippetTemplate {
        label: "WHEN ...",
        detail: "WHEN [ALL|ANY] <source> <op> <threshold>",
        documentation: "Add a promoter condition to a GENE header.",
        template: "WHEN ${1:ALL} ${2:NUTRIENTS} ${3:>=} ${4:0.5}",
        scope: SnippetScope::GeneHeader,
    },
    SnippetTemplate {
        label: "PRIORITY ...",
        detail: "PRIORITY <i16>",
        documentation: "Set the gene activation priority (default 0).",
        template: "PRIORITY ${1:0}",
        scope: SnippetScope::GeneHeader,
    },
    SnippetTemplate {
        label: "COST ...",
        detail: "COST <q16.16>",
        documentation: "Set the gene expression cost (non-negative Q16.16).",
        template: "COST ${1:0.0}",
        scope: SnippetScope::GeneHeader,
    },
    SnippetTemplate {
        label: "AND ...",
        detail: "AND <source> <op> <threshold>",
        documentation: "Join another promoter condition with logical AND.",
        template: "AND ${1:NUTRIENTS} ${2:>=} ${3:0.5}",
        scope: SnippetScope::Promoter,
    },
    SnippetTemplate {
        label: "OR ...",
        detail: "OR <source> <op> <threshold>",
        documentation: "Join another promoter condition with logical OR.",
        template: "OR ${1:NUTRIENTS} ${2:>=} ${3:0.5}",
        scope: SnippetScope::Promoter,
    },
    SnippetTemplate {
        label: "ACTIVE:<gene>",
        detail: "ACTIVE:<gene index>",
        documentation: "Promoter source reading the effective activity of another gene.",
        template: "ACTIVE:${1:0}",
        scope: SnippetScope::Promoter,
    },
    SnippetTemplate {
        label: ".word ...",
        detail: ".word <u32>",
        documentation: "Emit one raw 32-bit instruction word inside a gene body.",
        template: ".word ${1:0x00000000}",
        scope: SnippetScope::GeneBody,
    },
    SnippetTemplate {
        label: "label ...",
        detail: "<label>:",
        documentation: "Define a local label inside the current gene.",
        template: "${1:Label}:",
        scope: SnippetScope::GeneBody,
    },
];

/// Built-in snippet templates in deterministic presentation order.
pub fn builtin_snippets() -> &'static [SnippetTemplate] {
    BUILTIN_SNIPPETS
}

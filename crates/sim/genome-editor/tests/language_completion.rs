//! VIT-127 completion, snippet and headless session tests.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use vitagene_genome::{OPCODE_DESCRIPTORS, opcode_descriptors};
use vitagene_genome_editor::EditorDocument;
use vitagene_genome_editor::language::completion::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionProvider, CompletionTrigger,
    SelectionMove, builtin_snippets, expand_snippet, filter_completion_items,
};

fn split_cursor(marked: &str) -> (String, usize) {
    let offset = marked
        .find('|')
        .expect("test source needs a `|` cursor marker");
    let mut source = String::with_capacity(marked.len() - 1);
    source.push_str(&marked[..offset]);
    source.push_str(&marked[offset + 1..]);
    (source, offset)
}

fn complete_marked(marked: &str) -> Vec<CompletionItem> {
    let (source, offset) = split_cursor(marked);
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    provider.complete(&document, offset)
}

fn explicit_marked(marked: &str) -> (Vec<CompletionItem>, CompletionContext) {
    let (source, offset) = split_cursor(marked);
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    let items = provider.complete_with_trigger(&document, offset, CompletionTrigger::Explicit);
    (items, provider.context_at(&document, offset))
}

fn labels(items: &[CompletionItem]) -> Vec<&str> {
    items.iter().map(|item| item.label.as_str()).collect()
}

fn has_label(items: &[CompletionItem], label: &str) -> bool {
    items.iter().any(|item| item.label == label)
}

fn find_item<'a>(items: &'a [CompletionItem], label: &str) -> &'a CompletionItem {
    items
        .iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| panic!("missing completion item `{label}` in {:?}", labels(items)))
}

fn assert_unique_labels(items: &[CompletionItem]) {
    let mut seen = BTreeSet::new();
    for item in items {
        assert!(
            seen.insert(item.label.as_str()),
            "duplicate completion label `{}`",
            item.label
        );
    }
}

#[test]
fn automatic_empty_line_stays_empty_and_explicit_offers_top_level() {
    let minimal = "GENE Idle\n    HALT\nEND\n";
    let document = EditorDocument::new(minimal);
    let provider = CompletionProvider::new();
    assert!(provider.complete(&document, 0).is_empty());
    assert_eq!(document.source(), minimal);
    assert_eq!(document.revision(), 1);

    let explicit = provider.complete_with_trigger(&document, 0, CompletionTrigger::Explicit);
    for expected in ["GENE", "CONST", "NONCODING", "MUTATOR"] {
        assert!(has_label(&explicit, expected), "missing {expected}");
    }
    assert_eq!(
        provider.context_at(&document, 0),
        CompletionContext::TopLevel
    );
    assert!(
        !explicit
            .iter()
            .any(|item| item.kind == CompletionItemKind::Opcode)
    );
}

#[test]
fn top_level_prefixes_and_snippets() {
    let items = complete_marked("GEN|");
    let gene = find_item(&items, "GENE");
    assert_eq!(gene.kind, CompletionItemKind::Directive);
    assert!(
        gene.detail
            .as_deref()
            .is_some_and(|detail| detail.contains("GENE"))
    );
    assert_eq!(gene.insert_text, "GENE");
    assert_eq!(gene.replace_range.start, 0);
    assert_eq!(gene.replace_range.end, 3);
    assert_unique_labels(&items);

    let items = complete_marked("CO|");
    assert!(has_label(&items, "CONST"));
    // COST is a GENE attribute keyword and is not offered at top level.
    assert!(!has_label(&items, "COST"));

    let items = complete_marked("gen|");
    assert!(has_label(&items, "GENE"));
    assert!(
        items
            .iter()
            .all(|item| item.kind != CompletionItemKind::Opcode)
    );

    let (items, _) = explicit_marked("|");
    for label in ["GENE ... END", "CONST ...", "NONCODING ...", "MUTATOR ..."] {
        assert!(has_label(&items, label), "missing snippet {label}");
        let item = find_item(&items, label);
        assert!(item.is_snippet);
        assert!(item.kind == CompletionItemKind::Snippet);
    }
    assert_unique_labels(&items);

    let items = complete_marked("MUTATOR |");
    assert_eq!(labels(&items), vec!["FIDELITY"]);
    let items = complete_marked("MUTATOR FIDELITY 0.25 |");
    assert_eq!(labels(&items), vec!["CROSSOVER"]);
    let items = complete_marked("MUTATOR FIDELITY 0.25 CROSSOVER 1 |");
    assert_eq!(labels(&items), vec!["WEIGHTS"]);
}

#[test]
fn gene_header_attributes_and_promoter_contexts() {
    let items = complete_marked("GENE Main |");
    assert!(!items.is_empty());
    for expected in [
        "PRIORITY",
        "COST",
        "WHEN",
        "PRIORITY ...",
        "COST ...",
        "WHEN ...",
    ] {
        assert!(has_label(&items, expected), "missing {expected}");
    }
    assert!(!has_label(&items, "HALT"));
    assert_unique_labels(&items);

    // GENE name slot has no synthetic identifiers.
    let (source, offset) = split_cursor("GENE Ma|");
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    assert!(provider.complete(&document, offset).is_empty());
    assert_eq!(
        provider.context_at(&document, offset),
        CompletionContext::GeneName
    );

    let items = complete_marked("GENE Main PRI|");
    assert!(has_label(&items, "PRIORITY"));
    assert!(has_label(&items, "PRIORITY ..."));
    assert!(!has_label(&items, "COST"));

    let (source, offset) = split_cursor("GENE Main PRIORITY |");
    let document = EditorDocument::new(source);
    assert!(provider.complete(&document, offset).is_empty());
    assert_eq!(
        provider.context_at(&document, offset),
        CompletionContext::GeneHeaderValue
    );

    let items = complete_marked("GENE Main WHEN |");
    for expected in ["ALL", "ANY", "NUTRIENTS", "ENERGY", "KIN"] {
        assert!(
            has_label(&items, expected),
            "missing promoter item {expected}"
        );
    }
    assert!(has_label(&items, "ACTIVE:0"));
    assert!(has_label(&items, "ACTIVE:<gene>"));
    assert!(!has_label(&items, "R0"));
    assert_unique_labels(&items);

    // Partial ACTIVE: prefix with colon.
    let items = complete_marked("GENE Main WHEN ACTIVE:|");
    assert!(has_label(&items, "ACTIVE:0"));
    assert!(has_label(&items, "ACTIVE:<gene>"));
    assert_eq!(
        find_item(&items, "ACTIVE:0").replace_range,
        vitagene_genome_editor::SourceSpan::new(15, 22)
    );

    // Concrete ACTIVE:<index> for multiple genes.
    let items = complete_marked(
        "GENE First\n    HALT\nEND\nGENE Second\n    HALT\nEND\nGENE Third WHEN ACTIVE:|",
    );
    assert!(has_label(&items, "ACTIVE:0"));
    assert!(has_label(&items, "ACTIVE:1"));
    assert!(has_label(&items, "ACTIVE:2"));
    let active_second = find_item(&items, "ACTIVE:1");
    assert!(
        active_second
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Second"))
    );

    let items = complete_marked("GENE Main WHEN ALL ENERGY |");
    for comparator in ["<", "<=", ">", ">=", "==", "!="] {
        assert!(
            has_label(&items, comparator),
            "missing comparator {comparator}"
        );
    }
    assert_unique_labels(&items);

    let (items, context) = explicit_marked("GENE Main WHEN NUTRIENTS >= |");
    assert!(items.is_empty());
    assert_eq!(context, CompletionContext::PromoterThreshold);

    let items = complete_marked("GENE Main WHEN NUTRIENTS >= 0.5 |");
    for expected in ["AND", "OR", "AND ...", "OR ..."] {
        assert!(has_label(&items, expected), "missing joiner {expected}");
    }
    assert_unique_labels(&items);

    // Four conditions is the limit; no fifth joiner is suggested.
    let items = complete_marked(
        "GENE Main WHEN ALL ENERGY >= 0 AND LIGHT >= 0 AND OXYGEN >= 0 AND WATER >= 0 |",
    );
    assert!(items.is_empty());
}

#[test]
fn operand_contexts_come_from_descriptors_and_cst() {
    const PREFIX: &str = "CONST 0.5\nCONST 1.25\nGENE Main\nLoop:\n";
    const SUFFIX: &str = "\nEND\nGENE Other\nOtherLoop:\n    HALT\nEND\n";

    let marked = |statement: &str| format!("{PREFIX}    {statement}{SUFFIX}");

    let items = complete_marked(&marked("ADD R0, |"));
    assert_eq!(items.len(), 16);
    let actual: Vec<String> = items.iter().map(|item| item.label.clone()).collect();
    let expected: Vec<String> = (0..16).map(|i| format!("R{i}")).collect();
    assert_eq!(actual, expected);
    assert_eq!(find_item(&items, "R0").kind, CompletionItemKind::Register);
    assert_unique_labels(&items);

    let items = complete_marked(&marked("SENSE |"));
    assert!(has_label(&items, "NUTRIENTS"));
    assert!(has_label(&items, "KIN"));
    assert_eq!(
        find_item(&items, "NUTRIENTS").kind,
        CompletionItemKind::Channel
    );
    assert_eq!(
        find_item(&items, "NUTRIENTS").detail.as_deref(),
        Some("channel 0")
    );
    assert!(!has_label(&items, "R0"));
    assert_unique_labels(&items);

    let items = complete_marked(&marked("SCAN |"));
    assert!(has_label(&items, "NEAREST_DIST"));
    assert!(has_label(&items, "DANGER"));
    assert_eq!(
        find_item(&items, "DANGER").kind,
        CompletionItemKind::ScanChannel
    );
    assert!(!has_label(&items, "NUTRIENTS"));

    let items = complete_marked(&marked("SENSE NUTRIENTS -> |"));
    assert_eq!(items.len(), 16);
    assert!(has_label(&items, "R15"));

    let items = complete_marked(&marked("ABSORB |"));
    assert!(has_label(&items, "NUTRIENTS"));
    assert!(!has_label(&items, "R0"));
    let items = complete_marked(&marked("ABSORB NUTRIENTS, |"));
    assert!(has_label(&items, "R0"));
    assert_eq!(items.len(), 16);

    let items = complete_marked(&marked("JMP |"));
    assert_eq!(labels(&items), vec!["Loop"]);
    assert_eq!(find_item(&items, "Loop").kind, CompletionItemKind::Label);

    let items = complete_marked(&marked("EXPRESS |"));
    let mut gene_labels = labels(&items);
    gene_labels.sort_unstable();
    assert_eq!(gene_labels, vec!["Main", "Other"]);
    assert!(
        items
            .iter()
            .all(|item| item.kind == CompletionItemKind::Gene)
    );

    let items = complete_marked(&marked("LOAD R0, |"));
    let pool0 = find_item(&items, "POOL[0]");
    assert_eq!(pool0.kind, CompletionItemKind::Constant);
    assert_eq!(pool0.detail.as_deref(), Some("constant 0.5"));
    let pool1 = find_item(&items, "POOL[1]");
    assert_eq!(pool1.detail.as_deref(), Some("constant 1.25"));
    assert!(has_label(&items, "[Rbase + imm]"));
    assert!(has_label(&items, "#imm"));
    assert_unique_labels(&items);

    let items = complete_marked(&marked("LOAD R0, POO|"));
    assert!(has_label(&items, "POOL[0]"));
    assert!(has_label(&items, "POOL[1]"));
    assert!(!has_label(&items, "#imm"));

    let items = complete_marked(&marked("LOAD R0, POOL[|"));
    assert_eq!(labels(&items), vec!["0", "1"]);
    assert_eq!(
        find_item(&items, "1").detail.as_deref(),
        Some("constant 1.25")
    );

    let items = complete_marked(&marked("STORE R0, |"));
    assert!(has_label(&items, "[Rbase + imm]"));
    let items = complete_marked(&marked("STORE R0, [|"));
    assert_eq!(items.len(), 16);
    assert!(has_label(&items, "R0"));
    let items = complete_marked(&marked("STORE R0, [R0 |"));
    assert!(has_label(&items, "+ offset]"));
    assert!(has_label(&items, "]"));

    let items = complete_marked(&marked("RECEIVE |"));
    assert_eq!(items.len(), 16);
    assert!(has_label(&items, "0"));
    assert!(has_label(&items, "15"));
    assert_eq!(find_item(&items, "15").kind, CompletionItemKind::Value);

    let (items, context) = explicit_marked(&marked("INTEGRATE |"));
    assert!(items.is_empty());
    assert_eq!(context, CompletionContext::Number);

    let items = complete_marked(&marked("JMP Lo|"));
    assert_eq!(labels(&items), vec!["Loop"]);

    let items = complete_marked(&marked("MOV|"));
    assert_eq!(items[0].label, "MOVE");
    assert!(has_label(&items, "MOVE Rheading, Rdistance"));
    let snippet = find_item(&items, "MOVE Rheading, Rdistance");
    assert!(snippet.is_snippet);
    assert_eq!(snippet.kind, CompletionItemKind::Snippet);
}

#[test]
fn all_descriptors_are_offered_with_documentation_and_no_foreign_opcodes() {
    let (items, context) = explicit_marked("GENE Main\n    |\nEND\n");
    assert_eq!(context, CompletionContext::Statement);
    // Blank indented body lines also offer statement completion implicitly.
    let body_items = complete_marked("GENE Main\n    |\nEND\n");
    assert!(has_label(&body_items, "ADD"));
    assert!(has_label(&body_items, "END"));
    assert!(has_label(&body_items, ".word"));
    // Every descriptor mnemonic appears with descriptor-derived detail.
    let descriptor_count = opcode_descriptors().len();
    assert_eq!(descriptor_count, OPCODE_DESCRIPTORS.len());
    for descriptor in opcode_descriptors() {
        let item = find_item(&items, descriptor.mnemonic);
        assert_eq!(item.kind, CompletionItemKind::Opcode);
        let detail = item.detail.as_deref().expect("opcode detail");
        assert!(detail.contains(descriptor.operands), "detail {detail}");
        assert!(
            detail.contains(&format!("{:?}", descriptor.category)),
            "detail {detail}"
        );
        let docs = item.documentation.as_deref().expect("opcode docs");
        assert!(docs.contains(descriptor.description));
        assert!(docs.contains(descriptor.encoding));
        assert!(docs.contains(descriptor.flags.name()));
        assert!(docs.contains(descriptor.memory.name()));
        assert!(docs.contains(descriptor.control_flow.name()));
    }
    assert!(has_label(&items, ".word"));
    assert!(has_label(&items, "END"));
    assert!(!has_label(&items, "PREDATOR"));
    assert!(!has_label(&items, "HERBIVORE"));
    assert_unique_labels(&items);

    // Descriptor-driven instruction snippets (with operands) are snippets.
    let add_snippet = find_item(&items, "ADD Rd, Ra, Rb");
    assert!(add_snippet.is_snippet);
    assert_eq!(add_snippet.kind, CompletionItemKind::Snippet);
    let expanded = expand_snippet(&add_snippet.insert_text);
    assert_eq!(expanded.text, "ADD R0, R0, R0");
    assert_eq!(expanded.tab_stops.len(), 3);
    assert_eq!(expanded.tab_stops[0].index, 1);
    assert_eq!(expanded.tab_stops[0].placeholder.as_deref(), Some("R0"));
}

#[test]
fn comments_strings_and_out_of_range_offsets_return_nothing() {
    let items = complete_marked("GENE Main\n    HALT ; comm|ent\nEND\n");
    assert!(items.is_empty());
    let (source, offset) = split_cursor("GENE Main\n    HALT ; comm|ent\nEND\n");
    let document = EditorDocument::new(source);
    assert_eq!(
        CompletionProvider::new().context_at(&document, offset),
        CompletionContext::Comment
    );

    let items = complete_marked("GENE Main\n    HALT // comm|ent\nEND\n");
    assert!(items.is_empty());

    let (source, offset) = split_cursor("GENE Main\n    ADD \"unterminated|\nEND\n");
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    assert!(provider.complete(&document, offset).is_empty());
    assert_eq!(
        provider.context_at(&document, offset),
        CompletionContext::StringLiteral
    );

    let document = EditorDocument::new("GENE Main\nEND\n");
    assert!(provider.complete(&document, 4096).is_empty());
    assert_eq!(
        provider.context_at(&document, 4096),
        CompletionContext::None
    );
}

#[test]
fn filtering_ranking_dedupe_and_determinism() {
    let items = vec![
        CompletionItem::new("AL", "AL").with_priority(10),
        CompletionItem::new("ALPHA", "ALPHA").with_priority(10),
        CompletionItem::new("ALPHA", "ALPHA_DUP").with_priority(50),
        CompletionItem::new("ALPINE", "ALPINE").with_priority(20),
        CompletionItem::new("ADD", "ADD").with_priority(20),
    ];
    let filtered = filter_completion_items(&items, "al");
    assert_eq!(labels(&filtered), vec!["AL", "ALPHA", "ALPINE"]);
    assert_eq!(filtered[1].insert_text, "ALPHA");

    // Fuzzy subsequence: not a prefix, but ordered characters match.
    let fuzzy = filter_completion_items(&items, "dd");
    assert_eq!(labels(&fuzzy), vec!["ADD"]);
    let fuzzy = filter_completion_items(&items, "alpn");
    assert_eq!(labels(&fuzzy), vec!["ALPINE"]);
    assert!(filter_completion_items(&items, "zzz").is_empty());

    // Case-insensitive matching.
    let upper = filter_completion_items(&items, "ALPHA");
    let lower = filter_completion_items(&items, "alpha");
    assert_eq!(labels(&upper), labels(&lower));

    let marked = "CONST 0.5\nGENE Main\nLoop:\n    ADD R0, R1|\nEND\n";
    let first = complete_marked(marked);
    let second = complete_marked(marked);
    assert_eq!(first, second);
    assert_unique_labels(&first);

    // Local labels rank above registers in context priority.
    let labels_items = complete_marked("GENE Main\nLoop:\n    JMP |\nEND\n");
    let registers_items = complete_marked("GENE Main\n    ADD R0, |\nEND\n");
    let opcodes_items = complete_marked("GENE Main\n    ADD|\nEND\n");
    let directives_items = complete_marked("GEN|");
    let label_item = find_item(&labels_items, "Loop");
    let register = find_item(&registers_items, "R0");
    let opcode = find_item(&opcodes_items, "ADD");
    let directive = find_item(&directives_items, "GENE");
    assert!(label_item.priority < register.priority);
    assert!(opcode.priority < directive.priority);
    assert!(directive.priority < register.priority);
}

#[test]
fn snippet_expansion_tab_stops_and_escaping() {
    let expanded = expand_snippet("GENE ${1:Name}\n    $0\nEND");
    assert_eq!(expanded.text, "GENE Name\n    \nEND");
    assert_eq!(expanded.tab_stops.len(), 2);
    let first = &expanded.tab_stops[0];
    assert_eq!(first.index, 1);
    assert_eq!(first.placeholder.as_deref(), Some("Name"));
    assert_eq!(&expanded.text[first.span.start..first.span.end], "Name");
    let last = &expanded.tab_stops[1];
    assert_eq!(last.index, 0);
    assert!(last.span.is_empty());
    assert_eq!(last.span.start, "GENE Name\n    ".len());

    let expanded = expand_snippet(r"cost \$5 ${1:a\}b} $2 \\");
    assert_eq!(expanded.text, r"cost $5 a}b  \");
    assert_eq!(expanded.tab_stops.len(), 2);
    assert_eq!(expanded.tab_stops[0].index, 1);
    assert_eq!(expanded.tab_stops[0].placeholder.as_deref(), Some("a}b"));
    assert_eq!(
        &expanded.text[expanded.tab_stops[0].span.start..expanded.tab_stops[0].span.end],
        "a}b"
    );
    assert_eq!(expanded.tab_stops[1].index, 2);
    assert!(expanded.tab_stops[1].span.is_empty());

    assert_eq!(expand_snippet("${1}").tab_stops[0].index, 1);
    assert_eq!(expand_snippet("${1}").text, "");
    assert_eq!(expand_snippet("${1").text, "${1");
    assert_eq!(expand_snippet("$x").text, "$x");

    let snippets = builtin_snippets();
    for label in [
        "GENE ... END",
        "WHEN ...",
        "AND ...",
        "OR ...",
        "CONST ...",
        "NONCODING ...",
        ".word ...",
        "PRIORITY ...",
        "COST ...",
        "ACTIVE:<gene>",
    ] {
        let template = snippets
            .iter()
            .find(|template| template.label == label)
            .unwrap_or_else(|| panic!("missing built-in snippet {label}"));
        let expanded = expand_snippet(template.template);
        assert!(
            !expanded.text.contains("${"),
            "{label}: expanded text has markers"
        );
        assert!(!expanded.tab_stops.is_empty(), "{label}: needs tab stops");
    }
}

#[test]
fn descriptor_driven_ready_templates_cover_all_opcodes() {
    use vitagene_genome_editor::language::completion::opcode_instruction_template;
    let templates: Vec<_> = opcode_descriptors()
        .iter()
        .map(|descriptor| (descriptor, opcode_instruction_template(descriptor)))
        .collect();
    assert_eq!(templates.len(), OPCODE_DESCRIPTORS.len());
    for (descriptor, template) in &templates {
        assert!(
            template.starts_with(descriptor.mnemonic),
            "{} template was {template:?}",
            descriptor.mnemonic
        );
        assert!(!template.contains('$'), "unexpanded snippet: {template:?}");
        assert!(!template.contains("Rd"), "placeholder leaked: {template:?}");
    }
    let by_mnemonic = |mnemonic: &str| {
        templates
            .iter()
            .find(|(descriptor, _)| descriptor.mnemonic == mnemonic)
            .map(|(_, template)| template.as_str())
            .unwrap()
    };
    assert_eq!(by_mnemonic("ADD"), "ADD R0, R0, R0");
    assert_eq!(by_mnemonic("HALT"), "HALT");
    assert_eq!(by_mnemonic("SENSE"), "SENSE NUTRIENTS -> R0");
    assert_eq!(by_mnemonic("LOAD"), "LOAD R0, [R0 + 0]");
}

#[test]
fn headless_session_navigation_filtering_accept_and_cancel() {
    let (source, offset) = split_cursor("GENE Main\n    ADD R0, |\nEND\n");
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    let mut session = provider.complete_session(&document, offset);
    assert!(session.is_active());
    assert_eq!(session.items().len(), 16);
    assert_eq!(session.selected_index(), 0);
    assert_eq!(session.filter_text(), "");
    assert_eq!(
        session.selected_item().map(|item| item.label.as_str()),
        Some("R0")
    );
    assert!(
        session
            .current_detail()
            .is_some_and(|detail| detail.contains("R0"))
    );
    assert!(
        session
            .current_documentation()
            .is_some_and(|docs| docs.contains("Q16.16"))
    );

    session.move_selection(SelectionMove::Up);
    assert_eq!(session.selected_index(), 15);
    session.move_selection(SelectionMove::Down);
    assert_eq!(session.selected_index(), 0);
    session.move_selection(SelectionMove::End);
    assert_eq!(session.selected_index(), 15);
    session.move_selection(SelectionMove::Down);
    assert_eq!(session.selected_index(), 0);
    session.move_selection(SelectionMove::Home);
    assert_eq!(session.selected_index(), 0);

    session.set_page_size(4);
    session.move_selection(SelectionMove::PageDown);
    assert_eq!(session.selected_index(), 4);
    session.move_selection(SelectionMove::PageUp);
    assert_eq!(session.selected_index(), 0);
    session.move_selection(SelectionMove::PageUp);
    assert_eq!(session.selected_index(), 12);

    session.update_filter("R1");
    assert_eq!(session.filter_text(), "R1");
    assert_eq!(session.selected_index(), 0);
    assert!(
        session
            .items()
            .iter()
            .all(|item| item.label.starts_with("R1"))
    );
    assert_eq!(session.items().len(), 7);
    assert_eq!(
        session.selected_item().map(|item| item.label.as_str()),
        Some("R1")
    );
    session.move_selection(SelectionMove::Down);
    assert_eq!(
        session.selected_item().map(|item| item.label.as_str()),
        Some("R10")
    );

    session.update_filter("zzz");
    assert!(!session.is_active());
    assert!(session.items().is_empty());
    assert!(session.accept().is_none());

    session.update_filter("R0");
    assert!(session.is_active());
    assert_eq!(labels(session.items()), vec!["R0", "R10"]);
    let acceptance = session.accept().expect("acceptance");
    assert_eq!(acceptance.label, "R0");
    assert_eq!(acceptance.kind, CompletionItemKind::Register);
    assert_eq!(acceptance.text, "R0");
    assert!(acceptance.tab_stops.is_empty());
    let (range, text) = acceptance.edit();
    assert_eq!(text, "R0");
    assert_eq!(range, session.items()[0].replace_range);
    assert!(acceptance.first_tab_stop().is_none());

    session.cancel();
    assert!(!session.is_active());
    assert!(session.items().is_empty());
    assert!(session.accept().is_none());
}

#[test]
fn session_accepts_snippet_and_apply_uses_document_edit() {
    let (source, offset) = split_cursor("GEN|");
    let mut document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    let mut session = provider.complete_session(&document, offset);
    assert_eq!(session.filter_text(), "GEN");
    assert!(session.all_items().len() >= session.items().len());
    let snippet_index = session
        .items()
        .iter()
        .position(|item| item.label == "GENE ... END")
        .expect("GENE snippet in filtered items");
    session.select(snippet_index);
    let selected = session.selected_item().expect("selected").clone();
    assert!(selected.is_snippet);
    assert_eq!(selected.replace_range.start, 0);
    assert_eq!(selected.replace_range.end, 3);

    let acceptance = session.accept().expect("snippet acceptance");
    assert_eq!(acceptance.text, "GENE Name\n    \nEND");
    assert_eq!(acceptance.replace_range, selected.replace_range);
    assert_eq!(acceptance.tab_stops.len(), 2);
    let first = acceptance.first_tab_stop().expect("first tab stop");
    assert_eq!(first.index, 1);
    assert_eq!(
        &acceptance.text[first.span.start - selected.replace_range.start
            ..first.span.end - selected.replace_range.start],
        "Name"
    );

    // Provider/session acceptance does not touch the document.
    assert_eq!(document.source(), "GEN");
    let rev_before = document.revision();
    assert!(acceptance.apply(&mut document).expect("apply edit"));
    assert_eq!(document.source(), "GENE Name\n    \nEND");
    assert_ne!(document.revision(), rev_before);
    let selection = document.selection().span();
    assert_eq!(selection.start, 5);
    assert_eq!(selection.end, 9);
    assert_eq!(&document.source()[selection.start..selection.end], "Name");
}

#[test]
fn provider_does_not_mutate_document_and_session_filter_can_widen() {
    let marked = "CONST 0.5\nGENE Main\nLoop:\n    ADD R0, R|\nEND\n";
    let (source, offset) = split_cursor(marked);
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    let rev = document.revision();
    let source_before = document.source().to_string();
    let items = provider.complete(&document, offset);
    assert!(items.iter().all(|item| item.label.starts_with('R')));
    let mut session = provider.complete_session(&document, offset);
    assert_eq!(session.filter_text(), "R");
    assert_eq!(session.items().len(), 16);
    // All context candidates were kept even though the initial filter is "R".
    assert_eq!(session.all_items().len(), 16);
    session.update_filter("");
    assert_eq!(session.items().len(), 16);
    assert_eq!(document.source(), source_before);
    assert_eq!(document.revision(), rev);
    assert!(document.selection().is_caret());
}

#[test]
fn perf_smoke_4096_instructions() {
    let mut marked = String::new();
    for gene in 0..64 {
        marked.push_str(&format!("GENE G{gene}\n"));
        for _ in 0..63 {
            marked.push_str("    ADD R0, R0, R0\n");
        }
        if gene == 63 {
            marked.push_str("    ADD R0, |\n");
        } else {
            marked.push_str("    ADD R0, R0, R0\n");
        }
        marked.push_str("END\n");
    }
    let (source, offset) = split_cursor(&marked);
    let document = EditorDocument::new(source);
    let provider = CompletionProvider::new();
    let started = Instant::now();
    let items = provider.complete(&document, offset);
    let elapsed = started.elapsed();
    assert!(has_label(&items, "R0"));
    assert!(has_label(&items, "R15"));
    assert!(
        elapsed < Duration::from_secs(10),
        "4096-instruction completion took {elapsed:?}"
    );
}

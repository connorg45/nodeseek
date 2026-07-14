//! Corpus tests: run known patterns against the per-language fixture files and
//! assert exactly what they match, and where.
//!
//! These are the tests that would catch a grammar upgrade quietly changing node
//! kinds under us.

use nodeseek_core::{Language, Pattern, search};
use std::path::PathBuf;

fn fixture(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading fixture {}: {e}", path.display()))
}

fn matches(pattern: &str, language: Language, source: &str) -> Vec<(usize, String)> {
    let compiled =
        Pattern::compile(pattern, language).unwrap_or_else(|e| panic!("compile `{pattern}`: {e}"));
    search(&compiled, source)
        .unwrap_or_else(|e| panic!("search `{pattern}`: {e}"))
        .into_iter()
        // 1-based line numbers, as a human would cite them.
        .map(|m| (m.span.start_row + 1, m.text(source).to_string()))
        .collect()
}

#[test]
fn rust_unwrap_calls() {
    let source = fixture("rust/service.rs");
    let found = matches("$X.unwrap()", Language::Rust, &source);

    assert_eq!(found.len(), 3, "expected three unwraps: {found:#?}");
    assert_eq!(found[0].0, 19);
    assert_eq!(found[1].0, 20);
    // The third spans several lines and contains a comment, and is matched all
    // the same.
    assert_eq!(found[2].0, 29);
    assert!(found[2].1.contains("even with a comment wedged in"));
}

#[test]
fn rust_statement_sequence() {
    let source = fixture("rust/service.rs");
    let found = matches("log($A);\nlog($B);", Language::Rust, &source);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 61);
}

#[test]
fn rust_metavariable_consistency_rejects_mismatched_pair() {
    let source = fixture("rust/service.rs");
    // The two `log` calls take *different* arguments, so a consistent pair
    // must not match.
    let found = matches("log($SAME);\nlog($SAME);", Language::Rust, &source);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn python_bare_excepts() {
    let source = fixture("python/handlers.py");
    let found = matches("except:\n    $$$BODY", Language::Python, &source);

    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].0, 13);
    assert_eq!(found[1].0, 37);
}

#[test]
fn python_typed_except_is_not_a_bare_except() {
    let source = fixture("python/handlers.py");
    let bare = matches("except:\n    $$$BODY", Language::Python, &source);
    let typed = matches("except $E as $N:\n    $$$BODY", Language::Python, &source);

    assert_eq!(bare.len(), 2);
    assert_eq!(typed.len(), 1, "the OSError handler: {typed:#?}");
    assert_eq!(typed[0].0, 22);
}

#[test]
fn python_print_calls() {
    let source = fixture("python/handlers.py");
    let found = matches("print($$$ARGS)", Language::Python, &source);

    assert_eq!(found.len(), 4, "{found:#?}");
    assert_eq!(
        found.iter().map(|(line, _)| *line).collect::<Vec<_>>(),
        vec![14, 28, 30, 38]
    );
}

#[test]
fn go_fmt_println() {
    let source = fixture("go/worker.go");
    let found = matches("fmt.Println($$$ARGS)", Language::Go, &source);

    assert_eq!(found.len(), 3, "{found:#?}");
    assert_eq!(found[0].0, 17);
    assert_eq!(found[1].0, 21);
    assert_eq!(found[2].0, 23);
    // Sprintf must not be swept up with Println.
    assert!(found.iter().all(|(_, text)| !text.contains("Sprintf")));
}

#[test]
fn javascript_console_log_of_any_arity() {
    let source = fixture("javascript/client.js");
    let found = matches("console.log($$$ARGS)", Language::JavaScript, &source);

    // Two args, one arg, one arg, and a zero-arg call.
    assert_eq!(found.len(), 4, "{found:#?}");
    let empty = found
        .iter()
        .find(|(_, text)| text == "console.log()")
        .expect("the zero-argument call");
    assert_eq!(empty.0, 21);
}

#[test]
fn javascript_catch_clause() {
    let source = fixture("javascript/client.js");
    let found = matches("catch ($E) { $$$BODY }", Language::JavaScript, &source);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, 14);
}

#[test]
fn typescript_non_null_assertions() {
    let source = fixture("typescript/store.ts");
    let found = matches("$X!", Language::TypeScript, &source);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].0, 17);
    assert_eq!(found[1].0, 21);
}

#[test]
fn tsx_jsx_elements() {
    let source = fixture("tsx/Panel.tsx");
    let found = matches(
        "<div className=\"panel\">{$$$KIDS}</div>",
        Language::Tsx,
        &source,
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].0, 19);

    // The multi-line element in `Panel` has children, and matches a pattern
    // written on one line: whitespace is not part of the comparison.
    let nested = matches("<h2>{$TITLE}</h2>", Language::Tsx, &source);
    assert_eq!(nested.len(), 1, "{nested:#?}");
    assert_eq!(nested[0].0, 12);
}

#[test]
fn java_println_and_catch() {
    let source = fixture("java/Repository.java");

    let printlns = matches("System.out.println($$$ARGS)", Language::Java, &source);
    assert_eq!(printlns.len(), 2, "{printlns:#?}");
    assert_eq!(printlns[0].0, 10);
    assert_eq!(printlns[1].0, 18);

    let catches = matches("catch ($T $E) { $$$BODY; }", Language::Java, &source);
    assert_eq!(catches.len(), 1, "{catches:#?}");
    assert_eq!(catches[0].0, 17);
}

#[test]
fn c_malloc_calls() {
    let source = fixture("c/buffer.c");
    let found = matches("malloc($SIZE)", Language::C, &source);

    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].0, 13);
    assert_eq!(found[1].0, 14);
    // `free` is a call too, and must not match.
    assert!(found.iter().all(|(_, text)| text.starts_with("malloc")));
}

#[test]
fn a_pattern_from_one_language_finds_nothing_in_another() {
    // The Go fixture has no Rust `.unwrap()`, and the pattern happens to be
    // valid Go syntax, so this is a real negative rather than a parse failure.
    let source = fixture("go/worker.go");
    let found = matches("$X.unwrap()", Language::Go, &source);
    assert!(found.is_empty());
}

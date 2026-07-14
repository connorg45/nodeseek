//! Snapshot tests: pin the exact shape of match results and rewrite diffs.
//!
//! Where the corpus tests assert counts and lines, these assert the whole
//! rendered result, so that a subtle change in binding text or edit placement
//! shows up as a reviewable diff rather than a silent behaviour change.

use nodeseek_core::{Language, Pattern, Replacement, rewrite, search};

/// Render every match and its bindings as text insta can diff.
fn render_matches(pattern: &str, language: Language, source: &str) -> String {
    let compiled =
        Pattern::compile(pattern, language).unwrap_or_else(|e| panic!("compile `{pattern}`: {e}"));
    let matches = search(&compiled, source).unwrap_or_else(|e| panic!("search: {e}"));

    let mut out = String::new();
    for m in &matches {
        out.push_str(&format!(
            "{}:{} .. {}:{}  {:?}\n",
            m.span.start_row + 1,
            m.span.start_column + 1,
            m.span.end_row + 1,
            m.span.end_column + 1,
            m.text(source),
        ));
        for binding in &m.bindings {
            out.push_str(&format!(
                "    ${:<8} {:?}\n",
                binding.name,
                binding.text(source)
            ));
        }
    }
    if out.is_empty() {
        out.push_str("(no matches)\n");
    }
    out
}

/// Render a rewrite as a unified diff.
fn render_diff(pattern: &str, template: &str, language: Language, source: &str) -> String {
    let compiled = Pattern::compile(pattern, language).unwrap_or_else(|e| panic!("compile: {e}"));
    let replacement =
        Replacement::compile(template, &compiled).unwrap_or_else(|e| panic!("template: {e}"));
    let outcome =
        rewrite(&compiled, &replacement, source).unwrap_or_else(|e| panic!("rewrite: {e}"));

    let diff = similar::TextDiff::from_lines(source, &outcome.new_source);
    let mut out = diff
        .unified_diff()
        .context_radius(1)
        .header("before", "after")
        .to_string();
    out.push_str(&format!(
        "\n[applied {} edits, skipped {} overlaps]\n",
        outcome.applied, outcome.skipped_overlaps
    ));
    out
}

const RUST: &str = r#"fn main() {
    let a = fetch("x").unwrap();
    let b = fetch(
        // a comment, invisible to the matcher
        "y",
    )
    .unwrap();
    println!("{a} {b}");
}
"#;

const PYTHON: &str = r#"def load(path):
    try:
        return read(path)
    except:
        print("failed", path)
        return None
"#;

const GO: &str = r#"package worker

func run(id string) {
	fmt.Println("start", id)
	fmt.Println()
}
"#;

const JAVASCRIPT: &str = r#"function main() {
  console.log("a", 1);
  console.log();
  try {
    risky();
  } catch (err) {
    console.log(err);
  }
}
"#;

const JAVA: &str = r#"class Repo {
    void add(String row) {
        System.out.println("adding " + row);
    }
}
"#;

const C: &str = r#"void f(void) {
    char *p = malloc(10);
    char *q = malloc(size * 2);
    free(p);
}
"#;

const TYPESCRIPT: &str = r#"function get(id: string): Item {
  return items.get(id)!;
}
"#;

const TSX: &str = r#"export function Panel({ title }: Props) {
  return <div className="panel">{title}</div>;
}
"#;

#[test]
fn matches_rust_unwrap() {
    insta::assert_snapshot!(render_matches("$X.unwrap()", Language::Rust, RUST));
}

#[test]
fn matches_python_bare_except() {
    insta::assert_snapshot!(render_matches(
        "except:\n    $$$BODY",
        Language::Python,
        PYTHON
    ));
}

#[test]
fn matches_go_println_any_arity() {
    insta::assert_snapshot!(render_matches("fmt.Println($$$ARGS)", Language::Go, GO));
}

#[test]
fn matches_javascript_console_log() {
    insta::assert_snapshot!(render_matches(
        "console.log($$$ARGS)",
        Language::JavaScript,
        JAVASCRIPT
    ));
}

#[test]
fn matches_java_println() {
    insta::assert_snapshot!(render_matches(
        "System.out.println($$$ARGS)",
        Language::Java,
        JAVA
    ));
}

#[test]
fn matches_c_malloc() {
    insta::assert_snapshot!(render_matches("malloc($SIZE)", Language::C, C));
}

#[test]
fn matches_typescript_non_null() {
    insta::assert_snapshot!(render_matches("$X!", Language::TypeScript, TYPESCRIPT));
}

#[test]
fn matches_tsx_element() {
    insta::assert_snapshot!(render_matches(
        "<div className=\"panel\">{$$$KIDS}</div>",
        Language::Tsx,
        TSX
    ));
}

#[test]
fn diff_rust_unwrap_to_expect() {
    insta::assert_snapshot!(render_diff(
        "$X.unwrap()",
        r#"$X.expect("checked")"#,
        Language::Rust,
        RUST
    ));
}

#[test]
fn diff_go_println_to_log() {
    insta::assert_snapshot!(render_diff(
        "fmt.Println($$$ARGS)",
        "log.Println($$$ARGS)",
        Language::Go,
        GO
    ));
}

#[test]
fn diff_javascript_console_to_logger() {
    insta::assert_snapshot!(render_diff(
        "console.log($$$ARGS)",
        "logger.debug($$$ARGS)",
        Language::JavaScript,
        JAVASCRIPT
    ));
}

#[test]
fn diff_nested_calls_keeps_the_outermost() {
    // `f($$$A)` matches the outer and inner call both; only the outer is
    // rewritten, and the skip is reported.
    insta::assert_snapshot!(render_diff(
        "f($$$A)",
        "g($$$A)",
        Language::Rust,
        "fn m() {\n    f(f(1));\n}\n"
    ));
}

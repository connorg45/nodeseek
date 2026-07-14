//! Criterion micro-benchmarks for the engine's three hot paths.
//!
//! Pattern compilation happens once per language per thread; matching happens
//! once per file; sequence alignment happens once per candidate node. They are
//! benchmarked separately because they scale with different things.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use nodeseek_core::{Language, Pattern, Replacement, rewrite, search};
use std::hint::black_box;

/// A file-sized chunk of Rust, built deterministically so runs are comparable.
fn rust_source(functions: usize) -> String {
    let mut out = String::from("use std::collections::HashMap;\n\n");
    for i in 0..functions {
        out.push_str(&format!(
            r#"
pub fn handler_{i}(key: &str) -> String {{
    // A comment, which the matcher never sees.
    let raw = fetch_{i}(key).unwrap();
    let parsed = parse_{i}(&raw, {i}, "literal").unwrap();
    if parsed.is_empty() {{
        log_{i}("empty");
        log_{i}("retrying");
    }}
    let combined = parsed.clone() + &raw;
    combined
}}

fn fetch_{i}(key: &str) -> Result<String, String> {{
    Ok(format!("v-{{key}}"))
}}
"#
        ));
    }
    out
}

/// Compiling a pattern: metavariable encoding, then a parse per wrapper until
/// one sticks.
fn bench_pattern_compile(c: &mut Criterion) {
    let mut group = c.benchmark_group("pattern_compile");

    let cases: &[(&str, Language, &str)] = &[
        ("rust_call", Language::Rust, "$X.unwrap()"),
        ("rust_ellipsis", Language::Rust, "fetch($$$ARGS)"),
        ("rust_item", Language::Rust, "fn $NAME() { $$$BODY }"),
        ("python_clause", Language::Python, "except:\n    $$$BODY"),
        ("go_call", Language::Go, "fmt.Println($$$ARGS)"),
        ("typescript_call", Language::TypeScript, "$X!"),
    ];

    for (name, language, pattern) in cases {
        group.bench_function(*name, |b| {
            b.iter(|| {
                let compiled = Pattern::compile(black_box(pattern), *language).expect("compile");
                black_box(compiled);
            });
        });
    }
    group.finish();
}

/// Matching one file, across a range of file sizes. Throughput is reported in
/// bytes so the numbers are comparable to a text tool's.
fn bench_single_file_match(c: &mut Criterion) {
    let mut group = c.benchmark_group("single_file_match");
    let pattern = Pattern::compile("$X.unwrap()", Language::Rust).expect("compile");

    for functions in [1, 10, 100] {
        let source = rust_source(functions);
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(format!("{functions}fn_{}B", source.len())),
            &source,
            |b, source| {
                b.iter(|| {
                    let matches = search(&pattern, black_box(source)).expect("search");
                    black_box(matches);
                });
            },
        );
    }
    group.finish();
}

/// Sequence alignment: the `$$$` backtracker, isolated.
///
/// The adversarial case is a `$$$` with a fixed element *after* it, which forces
/// the matcher to try successive split points instead of taking the first.
fn bench_sequence_matching(c: &mut Criterion) {
    let mut group = c.benchmark_group("sequence_matching");

    for arity in [2usize, 8, 32] {
        let args: Vec<String> = (0..arity).map(|i| i.to_string()).collect();
        let source = format!("fn m() {{ f({}); }}", args.join(", "));

        // Leading ellipsis: matched greedily, first try succeeds.
        let greedy = Pattern::compile("f($$$ARGS)", Language::Rust).expect("compile");
        group.bench_with_input(BenchmarkId::new("greedy", arity), &source, |b, source| {
            b.iter(|| black_box(search(&greedy, black_box(source)).expect("search")));
        });

        // Ellipsis with a fixed tail: forces backtracking over split points.
        let backtrack = Pattern::compile(
            &format!("f(0, $$$MID, {})", arity.saturating_sub(1)),
            Language::Rust,
        )
        .expect("compile");
        group.bench_with_input(
            BenchmarkId::new("backtrack", arity),
            &source,
            |b, source| {
                b.iter(|| black_box(search(&backtrack, black_box(source)).expect("search")));
            },
        );
    }
    group.finish();
}

/// Rewriting: matching, then rendering templates and applying edits in reverse.
fn bench_rewrite(c: &mut Criterion) {
    let mut group = c.benchmark_group("rewrite");
    let source = rust_source(50);
    let pattern = Pattern::compile("$X.unwrap()", Language::Rust).expect("compile");
    let replacement = Replacement::compile(r#"$X.expect("checked")"#, &pattern).expect("template");

    group.throughput(Throughput::Bytes(source.len() as u64));
    group.bench_function("unwrap_to_expect_50fn", |b| {
        b.iter(|| {
            let outcome = rewrite(&pattern, &replacement, black_box(&source)).expect("rewrite");
            black_box(outcome);
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_pattern_compile,
    bench_single_file_match,
    bench_sequence_matching,
    bench_rewrite
);
criterion_main!(benches);

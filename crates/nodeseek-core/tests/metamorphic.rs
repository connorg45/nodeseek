//! Metamorphic tests: the property that defines structural matching, checked
//! under randomized (but seeded, so reproducible) mutation.
//!
//! The property: **inserting blank lines and comment lines anywhere between
//! the lines of a program must not change what a pattern matches.** Matching
//! runs over the syntax tree, comments and whitespace are filtered out of
//! every comparison, so no such edit can be observable. If any variant ever
//! disagrees with the baseline, either the matcher started seeing formatting
//! or the pattern compiler started depending on layout — both bugs the
//! example-based tests could miss for the exact inputs they don't contain.
//!
//! Line-granular insertion is what keeps the mutation *sound* for Rust: a full
//! line of `// noise` or a blank line cannot split a token or a string literal
//! that doesn't span lines (the fixture has none), so every variant is valid
//! Rust with an identical AST modulo extras.

use nodeseek_core::{Language, Pattern, search};

/// A tiny deterministic PRNG (xorshift64*), so failures reproduce exactly.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    /// A number in `0..bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// Insert noise lines between the lines of `source`, driven by `rng`.
fn mutate(source: &str, rng: &mut Rng) -> String {
    const NOISE: &[&str] = &[
        "",
        "// noise",
        "    // indented noise",
        "/* block noise */",
        "",
        "",
    ];

    let mut out = String::with_capacity(source.len() * 2);
    for line in source.lines() {
        // Zero to two noise lines before each real line.
        for _ in 0..rng.below(3) {
            out.push_str(NOISE[rng.below(NOISE.len() as u64) as usize]);
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn match_count(pattern: &Pattern, source: &str) -> usize {
    search(pattern, source)
        .unwrap_or_else(|e| panic!("search failed: {e}"))
        .len()
}

#[test]
fn formatting_noise_never_changes_what_matches() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/rust/service.rs"
    ))
    .expect("fixture");

    // Patterns chosen to exercise different matcher paths: a plain call chain,
    // an ellipsis over arguments, metavariable consistency, and a statement
    // sequence (whose siblings the noise lines land between).
    let patterns = [
        "$X.unwrap()",
        "fetch($$$ARGS)",
        "$V.insert($K, $V2)",
        "log($A);\nlog($B);",
    ];

    for pattern_text in patterns {
        let pattern =
            Pattern::compile(pattern_text, Language::Rust).unwrap_or_else(|e| panic!("{e}"));
        let baseline = match_count(&pattern, &source);
        assert!(baseline > 0, "`{pattern_text}` must match the fixture");

        let mut rng = Rng(0x5EED_0001);
        for variant_index in 0..25 {
            let variant = mutate(&source, &mut rng);

            // The mutation itself must be sound: still-valid Rust. Without
            // this check, a mutator bug would show up as a confusing count
            // mismatch instead of the real failure.
            let parsed = nodeseek_core::parse_source(Language::Rust, &variant).expect("parse");
            assert!(
                !parsed.root_node().has_error(),
                "variant {variant_index} broke the syntax — the mutator is unsound"
            );

            let count = match_count(&pattern, &variant);
            assert_eq!(
                count, baseline,
                "`{pattern_text}` matched {count} times in variant {variant_index}, \
                 {baseline} in the original — formatting became observable"
            );
        }
    }
}

#[test]
fn noise_does_not_change_what_a_binding_captures_structurally() {
    // Stronger than counts: the same receiver must be captured, modulo the
    // noise itself. Compare bindings with the noise stripped back out.
    let source = "fn m() { let v = compute(1, 2).unwrap(); }\n";
    let pattern = Pattern::compile("$X.unwrap()", Language::Rust).expect("pattern");

    let baseline = search(&pattern, source).expect("search");
    let baseline_binding = baseline[0].binding_text("X", source).expect("binding");
    assert_eq!(baseline_binding, "compute(1, 2)");

    let mut rng = Rng(0xDECAF);
    for _ in 0..10 {
        let variant = mutate(source, &mut rng);
        let matches = search(&pattern, &variant).expect("search");
        assert_eq!(matches.len(), 1);

        let captured = matches[0].binding_text("X", &variant).expect("binding");
        let normalized: String = captured
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("//") && !line.starts_with("/*"))
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(normalized, "compute(1, 2)");
    }
}

//! Rewriting: replacement templates, and byte-accurate edit application.
//!
//! Two details carry the correctness of this module:
//!
//! * **Edits are applied back-to-front.** Every edit is expressed in byte
//!   offsets into the *original* source. Applying them from the end of the file
//!   backward means an earlier edit's offsets are still valid when its turn
//!   comes; applying forward would invalidate every offset after the first
//!   length change.
//! * **Overlaps are dropped deterministically.** Matches can nest (`f(f(1))`
//!   matches `f($$$A)` twice). Rewriting both would corrupt the output, so of
//!   any overlapping group the first in document order — the outermost — wins
//!   and the rest are reported as skipped rather than silently dropped.

use crate::error::{NodeSeekError, Result};
use crate::matcher::{Match, search};
use crate::pattern::{Pattern, scan};
use std::ops::Range;

/// A compiled replacement template.
#[derive(Debug, Clone)]
pub struct Replacement {
    template: String,
    segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
enum Segment {
    /// Literal text, copied through verbatim.
    Literal(String),
    /// A metavariable, substituted from the match's bindings.
    Meta { name: String },
}

impl Replacement {
    /// Compile `template` against the pattern whose bindings it will reference.
    ///
    /// Every `$NAME` in the template must be bound by the pattern, with the same
    /// arity. Checking that here means a typo fails immediately rather than
    /// silently producing an empty substitution across a whole codebase.
    pub fn compile(template: &str, pattern: &Pattern) -> Result<Replacement> {
        let bound = pattern.bound_names();
        let mut segments = Vec::new();
        let mut cursor = 0;

        for (range, mv) in scan(template) {
            if mv.anonymous {
                // `$_` deliberately captures nothing, so there is nothing to
                // substitute back.
                return Err(NodeSeekError::UnboundMetavariable {
                    name: "_".to_string(),
                });
            }
            match bound.get(mv.name.as_str()) {
                None => {
                    return Err(NodeSeekError::UnboundMetavariable { name: mv.name });
                }
                Some(kind) if *kind != mv.kind => {
                    return Err(NodeSeekError::MetavariableArityConflict { name: mv.name });
                }
                Some(_) => {}
            }

            if range.start > cursor {
                segments.push(Segment::Literal(template[cursor..range.start].to_string()));
            }
            segments.push(Segment::Meta { name: mv.name });
            cursor = range.end;
        }

        if cursor < template.len() {
            segments.push(Segment::Literal(template[cursor..].to_string()));
        }

        Ok(Replacement {
            template: template.to_string(),
            segments,
        })
    }

    pub fn template(&self) -> &str {
        &self.template
    }

    /// Render this template for one match, pulling captured text from `source`.
    pub fn render(&self, m: &Match, source: &str) -> Result<String> {
        let mut out = String::with_capacity(self.template.len());
        for segment in &self.segments {
            match segment {
                Segment::Literal(text) => out.push_str(text),
                Segment::Meta { name } => {
                    let binding = m
                        .binding(name)
                        .ok_or_else(|| NodeSeekError::UnboundMetavariable { name: name.clone() })?;
                    // A `$$$X` that captured nothing renders as the empty
                    // string, which is exactly right for `f($$$ARGS)` -> `g($$$ARGS)`
                    // against `f()`.
                    out.push_str(binding.text(source));
                }
            }
        }
        Ok(out)
    }
}

/// A single byte-range substitution in the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub new_text: String,
}

/// The result of rewriting one source file.
#[derive(Debug, Clone)]
pub struct RewriteOutcome {
    /// The rewritten source. Equal to the input when nothing matched.
    pub new_source: String,
    /// Every match found, including those skipped as overlapping.
    pub matches: Vec<Match>,
    /// Edits actually applied.
    pub applied: usize,
    /// Matches dropped because they overlapped an already-applied edit.
    pub skipped_overlaps: usize,
}

impl RewriteOutcome {
    /// Whether the rewrite changed anything.
    pub fn changed(&self) -> bool {
        self.applied > 0
    }
}

/// Apply `pattern` -> `replacement` across `source`.
pub fn rewrite(
    pattern: &Pattern,
    replacement: &Replacement,
    source: &str,
) -> Result<RewriteOutcome> {
    let matches = search(pattern, source)?;

    let mut edits = Vec::with_capacity(matches.len());
    for m in &matches {
        edits.push(Edit {
            range: m.span.range(),
            new_text: replacement.render(m, source)?,
        });
    }

    let (new_source, applied, skipped_overlaps) = apply_edits(source, edits);

    Ok(RewriteOutcome {
        new_source,
        matches,
        applied,
        skipped_overlaps,
    })
}

/// Apply edits to `source`, resolving overlaps.
///
/// Returns the new source, the number of edits applied, and the number dropped
/// as overlapping.
pub fn apply_edits(source: &str, mut edits: Vec<Edit>) -> (String, usize, usize) {
    // Document order, outermost first where two edits start at the same byte.
    edits.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });

    let mut kept: Vec<Edit> = Vec::with_capacity(edits.len());
    let mut skipped = 0;
    let mut boundary = 0;

    for edit in edits {
        if edit.range.start < boundary {
            // Overlaps something already kept. The first one wins.
            skipped += 1;
            continue;
        }
        boundary = edit.range.end;
        kept.push(edit);
    }

    let applied = kept.len();
    let mut out = source.to_string();
    // Back to front, so that each edit's offsets into the original source are
    // still valid when it is applied.
    for edit in kept.iter().rev() {
        out.replace_range(edit.range.clone(), &edit.new_text);
    }

    (out, applied, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Language;

    fn run(pat: &str, rep: &str, lang: Language, src: &str) -> RewriteOutcome {
        let pattern = Pattern::compile(pat, lang).unwrap_or_else(|e| panic!("pattern: {e}"));
        let replacement =
            Replacement::compile(rep, &pattern).unwrap_or_else(|e| panic!("replacement: {e}"));
        rewrite(&pattern, &replacement, src).unwrap_or_else(|e| panic!("rewrite: {e}"))
    }

    #[test]
    fn substitutes_a_single_binding() {
        let out = run(
            "$X.unwrap()",
            "$X.expect(\"checked\")",
            Language::Rust,
            "fn m() { let v = compute().unwrap(); }",
        );
        assert_eq!(
            out.new_source,
            "fn m() { let v = compute().expect(\"checked\"); }"
        );
        assert_eq!(out.applied, 1);
    }

    #[test]
    fn splices_a_sequence_capture_with_its_separators() {
        let out = run(
            "f($$$ARGS)",
            "g($$$ARGS)",
            Language::Rust,
            "fn m() { f(1, 2, 3); }",
        );
        assert_eq!(out.new_source, "fn m() { g(1, 2, 3); }");
    }

    #[test]
    fn empty_sequence_capture_renders_empty() {
        let out = run(
            "f($$$ARGS)",
            "g($$$ARGS)",
            Language::Rust,
            "fn m() { f(); }",
        );
        assert_eq!(out.new_source, "fn m() { g(); }");
    }

    #[test]
    fn multiple_edits_keep_offsets_correct() {
        // The reverse-application test: three edits of differing lengths, all
        // expressed against the original offsets.
        let out = run(
            "f($X)",
            "g($X, 0)",
            Language::Rust,
            "fn m() { f(1); f(22); f(333); }",
        );
        assert_eq!(out.new_source, "fn m() { g(1, 0); g(22, 0); g(333, 0); }");
        assert_eq!(out.applied, 3);
    }

    #[test]
    fn overlapping_matches_keep_the_outermost() {
        // `f($$$A)` matches both `f(f(1))` and the inner `f(1)`. Rewriting both
        // would corrupt the source, so the outer wins and the inner is skipped.
        let out = run("f($$$A)", "g($$$A)", Language::Rust, "fn m() { f(f(1)); }");
        assert_eq!(out.new_source, "fn m() { g(f(1)); }");
        assert_eq!(out.applied, 1);
        assert_eq!(out.skipped_overlaps, 1);
        assert_eq!(out.matches.len(), 2);
    }

    #[test]
    fn rewrite_is_idempotent_when_output_no_longer_matches() {
        let src = "fn m() { let v = compute().unwrap(); }";
        let once = run("$X.unwrap()", "$X.expect(\"e\")", Language::Rust, src);
        let twice = run(
            "$X.unwrap()",
            "$X.expect(\"e\")",
            Language::Rust,
            &once.new_source,
        );
        assert_eq!(twice.applied, 0);
        assert_eq!(twice.new_source, once.new_source);
    }

    #[test]
    fn no_match_leaves_source_untouched() {
        let src = "fn m() { g(); }";
        let out = run("f()", "h()", Language::Rust, src);
        assert_eq!(out.new_source, src);
        assert!(!out.changed());
    }

    #[test]
    fn unbound_metavariable_in_template_is_rejected() {
        let pattern = Pattern::compile("f($X)", Language::Rust).expect("pattern");
        let err = Replacement::compile("g($Y)", &pattern).expect_err("should reject");
        assert!(matches!(
            err,
            NodeSeekError::UnboundMetavariable { ref name } if name == "Y"
        ));
    }

    #[test]
    fn arity_mismatch_between_pattern_and_template_is_rejected() {
        let pattern = Pattern::compile("f($$$A)", Language::Rust).expect("pattern");
        let err = Replacement::compile("g($A)", &pattern).expect_err("should reject");
        assert!(matches!(
            err,
            NodeSeekError::MetavariableArityConflict { .. }
        ));
    }

    #[test]
    fn anonymous_metavariable_in_template_is_rejected() {
        let pattern = Pattern::compile("f($_)", Language::Rust).expect("pattern");
        assert!(Replacement::compile("g($_)", &pattern).is_err());
    }

    #[test]
    fn apply_edits_drops_overlaps_and_reports_them() {
        let src = "abcdefgh";
        let edits = vec![
            Edit {
                range: 0..4,
                new_text: "X".to_string(),
            },
            // Starts inside the first edit: dropped.
            Edit {
                range: 2..6,
                new_text: "Y".to_string(),
            },
            // Starts after it: kept.
            Edit {
                range: 6..8,
                new_text: "Z".to_string(),
            },
        ];
        let (out, applied, skipped) = apply_edits(src, edits);
        assert_eq!(out, "XefZ");
        assert_eq!(applied, 2);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn adjacent_edits_are_not_treated_as_overlapping() {
        let src = "abcd";
        let edits = vec![
            Edit {
                range: 0..2,
                new_text: "X".to_string(),
            },
            Edit {
                range: 2..4,
                new_text: "Y".to_string(),
            },
        ];
        let (out, applied, skipped) = apply_edits(src, edits);
        assert_eq!(out, "XY");
        assert_eq!(applied, 2);
        assert_eq!(skipped, 0);
    }

    #[test]
    fn rewrites_across_languages() {
        let cases: &[(Language, &str, &str, &str, &str)] = &[
            (
                Language::Python,
                "print($$$A)",
                "log.info($$$A)",
                "print('x', 1)\n",
                "log.info('x', 1)\n",
            ),
            (
                Language::Go,
                "fmt.Println($$$A)",
                "log.Println($$$A)",
                "package main\nfunc main() { fmt.Println(\"x\") }\n",
                "package main\nfunc main() { log.Println(\"x\") }\n",
            ),
            (
                Language::JavaScript,
                "console.log($$$A)",
                "logger.debug($$$A)",
                "console.log(1, 2);\n",
                "logger.debug(1, 2);\n",
            ),
            (
                Language::Java,
                "System.out.println($M)",
                "log.info($M)",
                "class A { void m() { System.out.println(\"x\"); } }\n",
                "class A { void m() { log.info(\"x\"); } }\n",
            ),
            (
                Language::C,
                "malloc($SIZE)",
                "xmalloc($SIZE)",
                "void f(void) { char *p = malloc(10); }\n",
                "void f(void) { char *p = xmalloc(10); }\n",
            ),
        ];

        for (lang, pat, rep, src, want) in cases {
            let out = run(pat, rep, *lang, src);
            assert_eq!(&out.new_source, want, "{lang}");
        }
    }
}

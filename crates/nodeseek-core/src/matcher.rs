//! The matcher: recursive structural comparison of a pattern AST against
//! candidate subtrees.
//!
//! This is the correctness core of nodeseek. Everything else in the project walks
//! files, formats output, or applies what this module reports.
//!
//! Three properties define the semantics:
//!
//! * **Formatting and comments are invisible.** Comparison runs over tree nodes,
//!   not text, and comment/extra nodes are filtered out of every child list. Two
//!   programs that differ only in whitespace or commentary compare equal.
//! * **Operators are not ignored.** Child lists include *anonymous* nodes (`+`,
//!   `,`, `(`), so `$X + $Y` does not match `a - b`. This is why comparison uses
//!   all children rather than only named ones.
//! * **Metavariables are consistent.** Two occurrences of `$X` in one pattern
//!   must bind structurally equal nodes. `$_` opts out of both binding and
//!   consistency.

use crate::error::{NodeSeekError, Result};
use crate::lang::Language;
use crate::pattern::{MetaKind, Pattern, is_ignorable};
use serde::Serialize;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Parser, Tree};

/// A source location: byte range plus 0-based line/column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_row: usize,
    pub start_column: usize,
    pub end_row: usize,
    pub end_column: usize,
}

impl Span {
    fn from_nodes(first: Node<'_>, last: Node<'_>) -> Span {
        Span {
            start_byte: first.start_byte(),
            end_byte: last.end_byte(),
            start_row: first.start_position().row,
            start_column: first.start_position().column,
            end_row: last.end_position().row,
            end_column: last.end_position().column,
        }
    }

    /// An empty span at `byte`, used for a `$$$X` that matched zero nodes.
    fn empty_at(byte: usize, row: usize, column: usize) -> Span {
        Span {
            start_byte: byte,
            end_byte: byte,
            start_row: row,
            start_column: column,
            end_row: row,
            end_column: column,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.start_byte..self.end_byte
    }

    pub fn is_empty(&self) -> bool {
        self.start_byte == self.end_byte
    }
}

/// What a metavariable captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Binding {
    pub name: String,
    pub kind: BindingKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BindingKind {
    Single,
    Sequence,
}

impl Binding {
    /// The captured source text.
    ///
    /// For a `$$$X` capture this is the original span from the first to the last
    /// captured node — separators and spacing included, which is what makes it
    /// safe to splice back into a replacement.
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.span.range()]
    }
}

/// One match of a pattern against a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Match {
    pub span: Span,
    pub bindings: Vec<Binding>,
}

impl Match {
    /// The matched source text.
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.span.range()]
    }

    pub fn binding(&self, name: &str) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.name == name)
    }

    /// Text captured by `name`, if the pattern bound it.
    pub fn binding_text<'a>(&self, name: &str, source: &'a str) -> Option<&'a str> {
        self.binding(name).map(|b| b.text(source))
    }
}

/// Bindings accumulated during a match attempt, keyed by metavariable name.
///
/// Cloned to snapshot before a speculative branch and restored on backtrack.
#[derive(Clone, Default)]
struct State<'t> {
    single: HashMap<String, Node<'t>>,
    sequence: HashMap<String, Vec<Node<'t>>>,
}

/// The result of a search, with the parse diagnostics callers may want.
#[derive(Debug, Clone)]
pub struct SearchOutcome {
    pub matches: Vec<Match>,
    /// Whether the file contained syntax tree-sitter could not parse.
    ///
    /// Not a failure: tree-sitter recovers around bad syntax, and nodeseek matches
    /// whatever parsed. It is reported so `--stats` can be honest about which
    /// files were only partially understood.
    pub had_parse_errors: bool,
}

/// Search `source` for every occurrence of `pattern`.
///
/// Matches come back in document order, outermost first when nested.
pub fn search(pattern: &Pattern, source: &str) -> Result<Vec<Match>> {
    Ok(search_with_diagnostics(pattern, source)?.matches)
}

/// Search, and report whether the source parsed cleanly.
pub fn search_with_diagnostics(pattern: &Pattern, source: &str) -> Result<SearchOutcome> {
    let tree = parse_source(pattern.language(), source)?;
    Ok(SearchOutcome {
        had_parse_errors: tree.root_node().has_error(),
        matches: search_tree(pattern, source, &tree),
    })
}

/// Parse `source` as `language`, ready for repeated searches.
///
/// Parsing dominates the cost of a search, so a caller that runs several
/// patterns over the same file — the rule engine is exactly that caller —
/// should parse once with this and hand the tree to [`search_tree`] per
/// pattern, rather than paying for a parse per pattern.
pub fn parse_source(language: Language, source: &str) -> Result<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&language.ts_language())
        .map_err(|source| NodeSeekError::GrammarLoad {
            language: language.name(),
            source,
        })?;
    parser
        .parse(source, None)
        .ok_or(NodeSeekError::ParseFailed {
            language: language.name(),
        })
}

/// Search a pre-parsed tree for every occurrence of `pattern`.
///
/// `tree` must be `source` parsed as `pattern.language()` — normally by
/// [`parse_source`]. Handing over a tree parsed as a different language
/// compares node kinds from two grammars and simply finds nothing.
pub fn search_tree(pattern: &Pattern, source: &str, tree: &Tree) -> Vec<Match> {
    let matcher = Matcher {
        pattern,
        language: pattern.language(),
        subject: source,
    };
    matcher.run(tree.root_node())
}

struct Matcher<'p, 's> {
    pattern: &'p Pattern,
    language: Language,
    subject: &'s str,
}

impl Matcher<'_, '_> {
    fn run(&self, root: Node<'_>) -> Vec<Match> {
        let roots = self.pattern.roots();
        let mut out = Vec::new();

        if roots.len() == 1 {
            let proot = roots[0];
            // Precomputing the root kind is the main search optimisation: a
            // candidate whose kind differs cannot match, so most of the tree is
            // rejected without recursing. A metavariable root has no kind to
            // filter on, so it falls back to trying every named node.
            let root_kind = if self.pattern.meta_of(proot).is_some() {
                None
            } else {
                Some(proot.kind())
            };

            self.walk(root, &mut |candidate| {
                match root_kind {
                    Some(kind) if candidate.kind() != kind => return,
                    None if !candidate.is_named() => return,
                    _ => {}
                }
                let mut state = State::default();
                if self.match_node(proot, candidate, &mut state) {
                    out.push(self.finish(Span::from_nodes(candidate, candidate), state));
                }
            });
        } else {
            // A statement-sequence pattern matches a window of siblings, so the
            // candidates are parents rather than nodes.
            self.walk(root, &mut |parent| {
                let children = self.subject_children(parent);
                for start in 0..children.len() {
                    let mut state = State::default();
                    if let Some(used) =
                        self.match_seq(&roots, &children[start..], &mut state, Mode::Prefix)
                        && used > 0
                    {
                        let span = Span::from_nodes(children[start], children[start + used - 1]);
                        out.push(self.finish(span, state));
                    }
                }
            });
        }

        out.sort_by(|a, b| {
            a.span
                .start_byte
                .cmp(&b.span.start_byte)
                // Outermost first among matches starting at the same byte.
                .then(b.span.end_byte.cmp(&a.span.end_byte))
        });
        out
    }

    /// Pre-order walk over every node in the subject tree.
    fn walk(&self, node: Node<'_>, visit: &mut impl FnMut(Node<'_>)) {
        visit(node);
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.walk(child, visit);
        }
    }

    /// Turn the internal binding state into a public `Match`.
    fn finish(&self, span: Span, state: State<'_>) -> Match {
        let mut bindings = Vec::new();

        for (name, node) in state.single {
            bindings.push(Binding {
                name,
                kind: BindingKind::Single,
                span: Span::from_nodes(node, node),
            });
        }
        for (name, nodes) in state.sequence {
            let span = match (nodes.first(), nodes.last()) {
                (Some(first), Some(last)) => Span::from_nodes(*first, *last),
                // A `$$$X` that matched nothing still needs a location, so that
                // a replacement can splice an empty string in the right place.
                _ => Span::empty_at(span.start_byte, span.start_row, span.start_column),
            };
            bindings.push(Binding {
                name,
                kind: BindingKind::Sequence,
                span,
            });
        }

        bindings.sort_by(|a, b| a.name.cmp(&b.name));
        Match { span, bindings }
    }

    /// Children of a *pattern* node, minus comments and extras, with
    /// statement-position metavariables unwrapped.
    fn pattern_children<'t>(&self, node: Node<'t>) -> Vec<Node<'t>> {
        let mut cursor = node.walk();
        node.children(&mut cursor)
            .filter(|c| !is_ignorable(*c, self.language))
            .map(|c| self.unwrap_statement_metavar(c))
            .collect()
    }

    /// An `expression_statement` whose only content is a lone metavariable *is*
    /// that metavariable.
    ///
    /// Rust puts a bare `$$$BODY` straight into the block as a tail expression,
    /// but every other grammar here wraps it in an `expression_statement`. Left
    /// alone, that shell hides the ellipsis from sequence matching, so
    /// `if ($C) { $$$BODY }` would quietly fail to capture anything in
    /// JavaScript, Python, Go, Java, or C. Peeling it off in the pattern's child
    /// list makes the metavariable a direct sibling again, which is what the
    /// sequence matcher expects.
    ///
    /// The discarded `;` is why Java and C spell this `$$$BODY;`: their grammars
    /// reject a bare identifier as a statement, so the terminator has to be
    /// written out. See docs/PATTERNS.md.
    fn unwrap_statement_metavar<'t>(&self, node: Node<'t>) -> Node<'t> {
        if !self
            .language
            .expression_statement_kinds()
            .contains(&node.kind())
        {
            return node;
        }

        let mut cursor = node.walk();
        let inner: Vec<Node<'t>> = node
            .children(&mut cursor)
            .filter(|c| !is_ignorable(*c, self.language))
            .filter(|c| self.pattern.node_text(*c) != ";")
            .collect();

        match inner.as_slice() {
            [only] if self.pattern.meta_of(*only).is_some() => *only,
            _ => node,
        }
    }

    /// Children of a *subject* node, minus comments and extras.
    fn subject_children<'t>(&self, node: Node<'t>) -> Vec<Node<'t>> {
        let mut cursor = node.walk();
        node.children(&mut cursor)
            .filter(|c| !is_ignorable(*c, self.language))
            .collect()
    }

    fn subject_text(&self, node: Node<'_>) -> &str {
        &self.subject[node.start_byte()..node.end_byte()]
    }

    /// Match one pattern node against one candidate node.
    fn match_node<'t>(&self, pat: Node<'_>, cand: Node<'t>, state: &mut State<'t>) -> bool {
        if let Some(mv) = self.pattern.meta_of(pat) {
            return match mv.kind {
                MetaKind::Single => {
                    if mv.anonymous {
                        // `$_` matches anything and remembers nothing.
                        return true;
                    }
                    match state.single.get(&mv.name) {
                        // Consistency: a repeated `$X` must match the same
                        // structure, though not necessarily the same text
                        // layout.
                        Some(prev) => self.structurally_equal(*prev, cand),
                        None => {
                            state.single.insert(mv.name.clone(), cand);
                            true
                        }
                    }
                }
                // A `$$$X` in single-node position captures exactly that node.
                MetaKind::Ellipsis => {
                    self.bind_sequence(mv.name.clone(), mv.anonymous, &[cand], state)
                }
            };
        }

        if pat.kind() != cand.kind() {
            return false;
        }

        let pat_children = self.pattern_children(pat);
        let cand_children = self.subject_children(cand);

        if pat_children.is_empty() && cand_children.is_empty() {
            // Leaves: identifiers, literals, operators. Compare token text.
            return self.pattern.node_text(pat) == self.subject_text(cand);
        }

        self.match_seq(&pat_children, &cand_children, state, Mode::Exact)
            .is_some()
    }

    /// Align a pattern child list against a candidate child list.
    ///
    /// `$$$X` is matched greedily (longest split first) with full backtracking:
    /// each split point is tried, and the binding state is rolled back whenever
    /// a branch fails.
    fn match_seq<'t>(
        &self,
        pats: &[Node<'_>],
        cands: &[Node<'t>],
        state: &mut State<'t>,
        mode: Mode,
    ) -> Option<usize> {
        let Some((first, rest)) = pats.split_first() else {
            return match mode {
                Mode::Exact if !cands.is_empty() => None,
                _ => Some(0),
            };
        };

        if let Some(mv) = self.pattern.meta_of(*first)
            && mv.kind == MetaKind::Ellipsis
        {
            for take in (0..=cands.len()).rev() {
                let snapshot = state.clone();
                if self.bind_sequence(mv.name.clone(), mv.anonymous, &cands[..take], state)
                    && let Some(used) = self.match_seq(rest, &cands[take..], state, mode)
                {
                    return Some(take + used);
                }
                *state = snapshot;
            }
            return None;
        }

        let (head, tail) = cands.split_first()?;
        let snapshot = state.clone();
        if self.match_node(*first, *head, state)
            && let Some(used) = self.match_seq(rest, tail, state, mode)
        {
            return Some(1 + used);
        }
        *state = snapshot;
        None
    }

    /// Bind (or check consistency of) a `$$$X` capture.
    fn bind_sequence<'t>(
        &self,
        name: String,
        anonymous: bool,
        nodes: &[Node<'t>],
        state: &mut State<'t>,
    ) -> bool {
        if anonymous {
            return true;
        }
        match state.sequence.get(&name) {
            Some(prev) => {
                prev.len() == nodes.len()
                    && prev
                        .iter()
                        .zip(nodes)
                        .all(|(a, b)| self.structurally_equal(*a, *b))
            }
            None => {
                state.sequence.insert(name, nodes.to_vec());
                true
            }
        }
    }

    /// Structural equality between two *subject* nodes.
    ///
    /// This is what metavariable consistency means: `$X` twice matches
    /// `foo.bar` and `foo . /* hi */ bar`, because neither whitespace nor
    /// comments survive into the comparison.
    fn structurally_equal(&self, a: Node<'_>, b: Node<'_>) -> bool {
        if a.kind() != b.kind() {
            return false;
        }
        let ac = self.subject_children(a);
        let bc = self.subject_children(b);
        if ac.is_empty() && bc.is_empty() {
            return self.subject_text(a) == self.subject_text(b);
        }
        ac.len() == bc.len()
            && ac
                .iter()
                .zip(&bc)
                .all(|(x, y)| self.structurally_equal(*x, *y))
    }
}

/// Whether a sequence alignment must consume the whole candidate list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Children of a node: every candidate child must be accounted for.
    Exact,
    /// A statement-sequence pattern: match a prefix of the sibling window.
    Prefix,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern::Pattern;

    fn find(pat: &str, lang: Language, src: &str) -> Vec<Match> {
        let p = Pattern::compile(pat, lang).unwrap_or_else(|e| panic!("compile `{pat}`: {e}"));
        search(&p, src).unwrap_or_else(|e| panic!("search `{pat}`: {e}"))
    }

    #[test]
    fn matches_a_single_call() {
        let src = "fn main() { let v = compute().unwrap(); }";
        let m = find("$X.unwrap()", Language::Rust, src);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text(src), "compute().unwrap()");
        assert_eq!(m[0].binding_text("X", src), Some("compute()"));
    }

    #[test]
    fn formatting_and_comments_are_invisible() {
        // The same call, spread over lines with a comment wedged in.
        let src = "fn main() {\n    let v = compute(\n        // why not\n        1,\n    )\n    .unwrap();\n}";
        let m = find("compute($$$A).unwrap()", Language::Rust, src);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn ellipsis_matches_any_arity() {
        let src = "fn m() { f(); f(1); f(1, 2); f(1, 2, 3); }";
        let m = find("f($$$A)", Language::Rust, src);
        assert_eq!(m.len(), 4);
        assert_eq!(m[0].binding_text("A", src), Some(""));
        assert_eq!(m[1].binding_text("A", src), Some("1"));
        // The capture is the original span, separators and all.
        assert_eq!(m[2].binding_text("A", src), Some("1, 2"));
        assert_eq!(m[3].binding_text("A", src), Some("1, 2, 3"));
    }

    #[test]
    fn single_metavar_does_not_match_multiple_arguments() {
        let src = "fn m() { f(1, 2); }";
        assert!(find("f($X)", Language::Rust, src).is_empty());
        assert_eq!(find("f($X, $Y)", Language::Rust, src).len(), 1);
    }

    #[test]
    fn metavariable_consistency_is_enforced() {
        let src = "fn m() { let a = x + x; let b = x + y; }";
        let m = find("$V + $V", Language::Rust, src);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text(src), "x + x");
    }

    #[test]
    fn consistency_compares_structure_not_text() {
        // Same structure, different spacing and a comment: still consistent.
        let src = "fn m() { let a = foo(1) + foo( 1 /* one */ ); }";
        let m = find("$V + $V", Language::Rust, src);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn anonymous_metavars_are_independent() {
        let src = "fn m() { let b = x + y; }";
        // `$_` twice does not force the two sides to agree.
        assert_eq!(find("$_ + $_", Language::Rust, src).len(), 1);
        // ...whereas a named metavariable does.
        assert!(find("$V + $V", Language::Rust, src).is_empty());
    }

    #[test]
    fn operators_are_compared() {
        // The reason child lists include anonymous nodes.
        let src = "fn m() { let a = x - y; }";
        assert!(find("$A + $B", Language::Rust, src).is_empty());
        assert_eq!(find("$A - $B", Language::Rust, src).len(), 1);
    }

    #[test]
    fn ellipsis_between_fixed_arguments_backtracks() {
        let src = "fn m() { f(1, 2, 3, 9); }";
        let m = find("f(1, $$$MID, 9)", Language::Rust, src);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].binding_text("MID", src), Some("2, 3"));
    }

    #[test]
    fn ellipsis_captures_statement_bodies() {
        let src = "fn m() { if c { a(); b(); } }";
        let m = find("if $C { $$$BODY }", Language::Rust, src);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].binding_text("C", src), Some("c"));
        assert_eq!(m[0].binding_text("BODY", src), Some("a(); b();"));
    }

    /// Statement-position `$$$` in every language, not just Rust.
    ///
    /// Only Rust makes the metavariable a direct child of the block; the others
    /// bury it in an `expression_statement`, and this silently captured nothing
    /// until the pattern child list learned to unwrap that shell.
    #[test]
    fn ellipsis_captures_statement_bodies_across_languages() {
        let cases: &[(Language, &str, &str, &str)] = &[
            (
                Language::JavaScript,
                "if ($C) { $$$BODY }",
                "if (ready) { a(); b(); }",
                "a(); b();",
            ),
            (
                Language::Python,
                "if $C:\n    $$$BODY",
                "if ready:\n    a()\n    b()\n",
                "a()\n    b()",
            ),
            (
                Language::Go,
                "if $C { $$$BODY }",
                "package p\nfunc m() { if ready { a(); b() } }\n",
                "a(); b()",
            ),
            (
                Language::C,
                "if ($C) { $$$BODY; }",
                "void m(void) { if (ready) { a(); b(); } }",
                "a(); b();",
            ),
            (
                Language::Java,
                "if ($C) { $$$BODY; }",
                "class K { void m() { if (ready) { a(); b(); } } }",
                "a(); b();",
            ),
        ];

        for (lang, pat, src, want_body) in cases {
            let m = find(pat, *lang, src);
            assert_eq!(m.len(), 1, "{lang}: `{pat}`");
            assert_eq!(m[0].binding_text("C", src), Some("ready"), "{lang}");
            assert_eq!(m[0].binding_text("BODY", src), Some(*want_body), "{lang}");
        }
    }

    #[test]
    fn statement_sequence_pattern_matches_a_window() {
        let src = "fn m() { setup(); a(); b(); teardown(); }";
        let m = find("a();\nb();", Language::Rust, src);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text(src), "a(); b();");
    }

    #[test]
    fn nested_matches_are_reported_outermost_first() {
        let src = "fn m() { f(f(1)); }";
        let m = find("f($$$A)", Language::Rust, src);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].text(src), "f(f(1))");
        assert_eq!(m[1].text(src), "f(1)");
    }

    #[test]
    fn no_match_returns_empty() {
        let src = "fn m() { g(); }";
        assert!(find("f()", Language::Rust, src).is_empty());
    }

    #[test]
    fn matches_across_languages() {
        let cases: &[(Language, &str, &str, usize)] = &[
            (
                Language::Python,
                "print($$$A)",
                "print('a')\nprint()\nlog('b')\n",
                2,
            ),
            (
                Language::Go,
                "fmt.Println($$$A)",
                "package main\nfunc main() { fmt.Println(\"x\"); fmt.Printf(\"y\") }\n",
                1,
            ),
            (
                Language::JavaScript,
                "console.log($$$A)",
                "console.log(1); console.error(2); console.log();\n",
                2,
            ),
            (
                Language::TypeScript,
                "$X!",
                "const a = b!; const c = d;\n",
                1,
            ),
            (
                Language::Java,
                "System.out.println($$$A)",
                "class A { void m() { System.out.println(\"x\"); } }\n",
                1,
            ),
            (
                Language::C,
                "malloc($SIZE)",
                "void f(void) { char *p = malloc(10); free(p); }\n",
                1,
            ),
            (
                Language::Tsx,
                "<div>{$X}</div>",
                "const A = () => <div>{value}</div>;\n",
                1,
            ),
        ];

        for (lang, pat, src, want) in cases {
            let got = find(pat, *lang, src);
            assert_eq!(got.len(), *want, "{lang}: pattern `{pat}` on `{src}`");
        }
    }

    /// A known limitation, pinned so it stays known.
    ///
    /// tree-sitter parses the arguments of a Rust macro invocation as an opaque
    /// `token_tree`, not as expressions — the grammar cannot know what
    /// `assert_eq!` will do with them. So a call inside a macro is a bag of
    /// tokens, and structural matching cannot see it. Measured against ripgrep,
    /// this accounts for most of the gap between nodeseek's match count and a
    /// textual `grep` for the same call. Documented in the README.
    #[test]
    fn calls_inside_macro_invocations_are_not_matched() {
        let src = "fn m() {\n    let a = plain().unwrap();\n    assert_eq!(hidden().unwrap(), 1);\n    println!(\"{}\", other().unwrap());\n}";
        let m = find("$X.unwrap()", Language::Rust, src);

        assert_eq!(m.len(), 1, "only the call outside a macro is visible");
        assert_eq!(m[0].text(src), "plain().unwrap()");
    }

    #[test]
    fn unparseable_source_still_matches_the_parseable_parts() {
        // tree-sitter recovers around errors; nodeseek matches whatever it can and
        // does not fail the file.
        let src = "fn ok() { f(1); }\nfn broken( { ]] \n";
        let m = find("f($$$A)", Language::Rust, src);
        assert_eq!(m.len(), 1);
    }
}

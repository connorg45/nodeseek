//! Pattern compilation: metavariable preprocessing, context wrapping, and
//! pattern-root extraction.
//!
//! A pattern is written as code in the target language with metavariables
//! (`$X`, `$$$ARGS`, `$_`). Two problems have to be solved before tree-sitter
//! can be pointed at it:
//!
//! 1. **`$` does not lex as an identifier** in most of our grammars, so the
//!    sigils are rewritten into plain identifiers first (see [`encode`]).
//! 2. **Patterns are fragments, not files.** `foo($$$ARGS)` is not a valid Rust
//!    *file*. So the snippet is tried inside a series of language-appropriate
//!    contexts and the first one that parses without an ERROR node wins (see
//!    [`Language::wrappers`]).
//!
//! The compiled [`Pattern`] owns the *wrapped* source next to its tree. That is
//! the trick that keeps this simple: matching only ever needs node kinds and
//! leaf text, never byte offsets back into the string the user typed, so a
//! wrapper is free to re-indent the snippet (as Python's must).

use crate::error::{NodeSeekError, Result};
use crate::lang::Language;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Parser, Tree};

/// Arity of a metavariable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetaKind {
    /// `$X` — matches exactly one node.
    Single,
    /// `$$$X` — matches zero or more consecutive siblings.
    Ellipsis,
}

/// A metavariable occurring in a pattern or a replacement template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaVar {
    /// The name as written, without sigils (`ARGS` for `$$$ARGS`).
    pub name: String,
    pub kind: MetaKind,
    /// `$_` / `$$$_`: matches without binding and without a consistency
    /// requirement between occurrences.
    pub anonymous: bool,
}

/// Encoded identifier for a metavariable.
///
/// Underscores and ASCII alphanumerics lex as an identifier in all eight
/// supported languages, so the encoded form survives every grammar's tokenizer
/// and lands in the tree as a plain identifier leaf.
fn encoded_name(mv: &MetaVar, anon_index: usize) -> String {
    let tag = match mv.kind {
        MetaKind::Single => "M",
        MetaKind::Ellipsis => "E",
    };
    if mv.anonymous {
        format!("__NODESEEK_{tag}_ANON{anon_index}__")
    } else {
        format!("__NODESEEK_{tag}_{}__", mv.name)
    }
}

/// Scan `text` for metavariable sigils, returning each occurrence's byte range
/// and the metavariable it denotes.
///
/// A `$` that is not followed by an identifier start is literal text (a shell
/// variable inside a string, a JS template, a Go struct tag), and is left alone.
pub(crate) fn scan(text: &str) -> Vec<(Range<usize>, MetaVar)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'$' {
            i += 1;
            continue;
        }

        let start = i;
        let (kind, name_start) = if bytes[i..].starts_with(b"$$$") {
            (MetaKind::Ellipsis, i + 3)
        } else {
            (MetaKind::Single, i + 1)
        };

        let mut j = name_start;
        if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
            j += 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
        } else {
            // Not a metavariable, just a literal `$`.
            i += 1;
            continue;
        }

        let name = &text[name_start..j];
        out.push((
            start..j,
            MetaVar {
                name: name.to_string(),
                kind,
                anonymous: name == "_",
            },
        ));
        i = j;
    }

    out
}

/// Rewrite metavariable sigils into identifiers, returning the encoded text and
/// a map from encoded identifier to the metavariable it stands for.
fn encode(text: &str) -> Result<(String, HashMap<String, MetaVar>)> {
    let occurrences = scan(text);
    let mut encoded = String::with_capacity(text.len());
    let mut metas: HashMap<String, MetaVar> = HashMap::new();
    let mut arity: HashMap<String, MetaKind> = HashMap::new();
    let mut cursor = 0;
    let mut anon_index = 0;

    for (range, mv) in occurrences {
        if !mv.anonymous {
            // `$X` and `$$$X` mean different things; letting one name be both
            // would make the replacement template ambiguous.
            match arity.get(&mv.name) {
                Some(prev) if *prev != mv.kind => {
                    return Err(NodeSeekError::MetavariableArityConflict { name: mv.name });
                }
                _ => {
                    arity.insert(mv.name.clone(), mv.kind);
                }
            }
        }

        let ident = encoded_name(&mv, anon_index);
        if mv.anonymous {
            anon_index += 1;
        }

        encoded.push_str(&text[cursor..range.start]);
        encoded.push_str(&ident);
        cursor = range.end;
        metas.insert(ident, mv);
    }
    encoded.push_str(&text[cursor..]);

    Ok((encoded, metas))
}

/// A compiled pattern: the wrapped source, its tree, and the roots to match.
pub struct Pattern {
    language: Language,
    /// The pattern as the user wrote it (used for diagnostics and for the
    /// trailing-`;` test).
    original: String,
    /// Metavariable-encoded snippet embedded in a wrapper context.
    wrapped: String,
    tree: Tree,
    /// Byte range of the encoded snippet inside `wrapped`.
    snippet: Range<usize>,
    /// True when the single pattern root should be unwrapped from its
    /// expression-statement shell.
    unwrap_expression_statement: bool,
    metas: HashMap<String, MetaVar>,
}

impl Pattern {
    /// Compile a pattern written in `language`.
    pub fn compile(pattern: &str, language: Language) -> Result<Pattern> {
        if pattern.trim().is_empty() {
            return Err(NodeSeekError::EmptyPattern);
        }

        let (encoded, metas) = encode(pattern)?;

        let mut parser = Parser::new();
        parser
            .set_language(&language.ts_language())
            .map_err(|source| NodeSeekError::GrammarLoad {
                language: language.name(),
                source,
            })?;

        // Wrapper selection is a two-pass affair, because "parses without an
        // ERROR node" turns out to be too weak a test on its own. In
        // JavaScript, `catch (e) { ... }` parses perfectly happily inside a
        // class body — as a *method named `catch`*. So a wrapper can succeed and
        // still be the wrong answer.
        //
        // The tiebreak: a pattern almost always denotes one syntactic thing, so
        // prefer the first wrapper that yields exactly one root. Only fall back
        // to a multi-root parse when no wrapper produces a single root, which is
        // precisely the statement-sequence case (`foo(); bar();`).
        let mut fallback: Option<Pattern> = None;

        for wrapper in language.wrappers() {
            let (wrapped, offset) = wrapper.apply(&encoded);
            let Some(tree) = parser.parse(&wrapped, None) else {
                continue;
            };
            if tree.root_node().has_error() {
                continue;
            }

            let snippet = offset..offset + encoded_len_in(&wrapped, offset, &encoded, wrapper);
            let candidate = Pattern {
                language,
                original: pattern.to_string(),
                wrapped,
                tree,
                snippet,
                unwrap_expression_statement: false,
                metas: metas.clone(),
            };

            // The roots must also *span* the snippet. Without this check a
            // wrapper can parse cleanly while quietly swallowing part of the
            // pattern: `let __nodeseek_expr__ = foo(); bar();;` is valid Rust, but
            // its only contained root is `bar();` — half the pattern, silently
            // discarded.
            let (count, covers) = {
                let roots = candidate.roots();
                (roots.len(), candidate.roots_cover_snippet(&roots))
            };

            if count == 0 || !covers {
                continue;
            }
            if count == 1 {
                return Ok(candidate.finished());
            }
            if fallback.is_none() {
                fallback = Some(candidate);
            }
        }

        fallback
            .map(Pattern::finished)
            .ok_or_else(|| NodeSeekError::PatternSyntax {
                language: language.name(),
                pattern: pattern.to_string(),
            })
    }

    /// Whether `roots` span the whole snippet, ignoring surrounding whitespace.
    ///
    /// Guards against a wrapper that parses without error but whose contained
    /// roots account for only part of what the user wrote.
    fn roots_cover_snippet(&self, roots: &[Node<'_>]) -> bool {
        let Range { start, end } = self.content_range();

        // The roots must begin exactly at the content and reach its end. They
        // may run past it into the wrapper's suffix, so the tail is a lower
        // bound rather than an equality.
        match (roots.first(), roots.last()) {
            (Some(first), Some(last)) => first.start_byte() == start && last.end_byte() >= end,
            _ => false,
        }
    }

    /// The snippet's byte range inside the wrapped source, minus surrounding
    /// whitespace.
    fn content_range(&self) -> Range<usize> {
        let raw = &self.wrapped[self.snippet.clone()];
        let start = self.snippet.start + (raw.len() - raw.trim_start().len());
        let end = self.snippet.end - (raw.len() - raw.trim_end().len());
        start..end
    }

    /// Decide whether the single root should shed an expression-statement shell.
    ///
    /// A bare expression placed in statement context arrives wrapped in an
    /// `expression_statement`. Stripping that layer is what lets `foo($$$A)`
    /// match a call *anywhere* rather than only where a call is a whole
    /// statement. A trailing `;` means the user really did mean the statement,
    /// so it is left alone.
    fn finished(mut self) -> Pattern {
        let unwrap = {
            let roots = self.roots();
            roots.len() == 1
                && self
                    .language
                    .expression_statement_kinds()
                    .contains(&roots[0].kind())
                && !self.original.trim_end().ends_with(';')
                && named_child_count_excluding_comments(roots[0], self.language) == 1
        };
        self.unwrap_expression_statement = unwrap;
        self
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// The pattern text as the user wrote it.
    pub fn source(&self) -> &str {
        &self.original
    }

    /// The wrapped, metavariable-encoded source the tree was parsed from.
    pub fn wrapped_source(&self) -> &str {
        &self.wrapped
    }

    /// Metavariables the pattern binds, keyed by name. Anonymous ones excluded.
    pub fn bound_names(&self) -> HashMap<&str, MetaKind> {
        self.metas
            .values()
            .filter(|mv| !mv.anonymous)
            .map(|mv| (mv.name.as_str(), mv.kind))
            .collect()
    }

    /// The metavariable a pattern node denotes, if it is one.
    ///
    /// Only leaves qualify: the encoded name always lands in the tree as a
    /// single identifier token, so a node with children that merely *contains*
    /// a metavariable is not itself one.
    pub(crate) fn meta_of(&self, node: Node<'_>) -> Option<&MetaVar> {
        if node.child_count() != 0 {
            return None;
        }
        let text = self.node_text(node);
        self.metas.get(text)
    }

    pub(crate) fn node_text(&self, node: Node<'_>) -> &str {
        &self.wrapped[node.start_byte()..node.end_byte()]
    }

    /// The pattern's root nodes: what a candidate subtree must match.
    ///
    /// Usually one node. More than one means the pattern is a statement
    /// sequence (`foo(); bar();`), matched against a window of siblings.
    pub fn roots(&self) -> Vec<Node<'_>> {
        let root = self.tree.root_node();
        let Range { start, end } = self.content_range();

        let covering = root.descendant_for_byte_range(start, end).unwrap_or(root);

        let exact = covering.start_byte() == start && covering.end_byte() == end;
        let mut roots: Vec<Node<'_>> = if exact && covering.id() != root.id() {
            vec![covering]
        } else {
            // Select children by where they *start*, not by full containment.
            // A node may legitimately run past the snippet into the wrapper's
            // suffix — a Python `except_clause` swallows the blank line that
            // follows it — and demanding containment would discard the very node
            // the pattern is about.
            let mut cursor = covering.walk();
            covering
                .children(&mut cursor)
                .filter(|c| c.start_byte() >= start && c.start_byte() < end)
                .filter(|c| !is_ignorable(*c, self.language))
                .filter(|c| c.end_byte() > c.start_byte())
                .collect()
        };

        if self.unwrap_expression_statement && roots.len() == 1 {
            let mut cursor = roots[0].walk();
            let inner: Vec<Node<'_>> = roots[0]
                .named_children(&mut cursor)
                .filter(|c| !is_ignorable(*c, self.language))
                .collect();
            if inner.len() == 1 {
                roots = inner;
            }
        }

        roots
    }
}

/// Nodes matching ignores entirely: comments and grammar "extras".
pub(crate) fn is_ignorable(node: Node<'_>, language: Language) -> bool {
    node.is_extra() || language.comment_kinds().contains(&node.kind())
}

fn named_child_count_excluding_comments(node: Node<'_>, language: Language) -> usize {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|c| !is_ignorable(*c, language))
        .count()
}

/// Length of the embedded snippet inside the wrapped source.
///
/// The `Indented` wrapper rewrites the snippet as it embeds it, so the length
/// cannot be assumed equal to the original; it is recovered from the wrapper's
/// suffix instead.
fn encoded_len_in(
    wrapped: &str,
    offset: usize,
    encoded: &str,
    wrapper: &crate::lang::Wrapper,
) -> usize {
    match wrapper {
        crate::lang::Wrapper::Indented { suffix, .. } => wrapped
            .len()
            .saturating_sub(offset)
            .saturating_sub(suffix.len()),
        _ => encoded.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_recognizes_all_sigils() {
        let found = scan("$X.foo($$$ARGS, $_)");
        let names: Vec<_> = found
            .iter()
            .map(|(_, mv)| (mv.name.as_str(), mv.kind, mv.anonymous))
            .collect();
        assert_eq!(
            names,
            vec![
                ("X", MetaKind::Single, false),
                ("ARGS", MetaKind::Ellipsis, false),
                ("_", MetaKind::Single, true),
            ]
        );
    }

    #[test]
    fn bare_dollar_is_literal() {
        // A `$` not followed by an identifier is ordinary source text.
        assert!(scan("let s = \"$\";").is_empty());
        assert!(scan("price = $100").is_empty());
    }

    #[test]
    fn encode_produces_identifier_safe_names() {
        let (text, metas) = encode("$X.foo($$$ARGS)").expect("encode");
        assert_eq!(text, "__NODESEEK_M_X__.foo(__NODESEEK_E_ARGS__)");
        assert_eq!(metas.len(), 2);
        assert_eq!(metas["__NODESEEK_M_X__"].kind, MetaKind::Single);
        assert_eq!(metas["__NODESEEK_E_ARGS__"].kind, MetaKind::Ellipsis);
    }

    #[test]
    fn anonymous_metavars_get_distinct_encodings() {
        let (text, metas) = encode("f($_, $_)").expect("encode");
        assert_eq!(text, "f(__NODESEEK_M_ANON0__, __NODESEEK_M_ANON1__)");
        // Distinct encodings mean no consistency requirement between them.
        assert_eq!(metas.len(), 2);
        assert!(metas.values().all(|mv| mv.anonymous));
    }

    #[test]
    fn repeated_metavar_encodes_to_one_name() {
        let (text, metas) = encode("$X + $X").expect("encode");
        assert_eq!(text, "__NODESEEK_M_X__ + __NODESEEK_M_X__");
        assert_eq!(metas.len(), 1);
    }

    #[test]
    fn arity_conflict_is_rejected() {
        let err = encode("f($X, $$$X)").expect_err("should conflict");
        assert!(matches!(
            err,
            NodeSeekError::MetavariableArityConflict { .. }
        ));
    }

    #[test]
    fn empty_pattern_rejected() {
        assert!(matches!(
            Pattern::compile("   ", Language::Rust),
            Err(NodeSeekError::EmptyPattern)
        ));
    }

    #[test]
    fn invalid_pattern_rejected() {
        assert!(matches!(
            Pattern::compile("fn fn fn ((", Language::Rust),
            Err(NodeSeekError::PatternSyntax { .. })
        ));
    }

    #[test]
    fn expression_pattern_unwraps_to_expression_root() {
        // The headline case: this must be a call expression, not a statement,
        // so it matches calls anywhere.
        for (lang, pat, expect) in [
            (Language::Rust, "foo($$$A)", "call_expression"),
            (Language::Python, "foo($$$A)", "call"),
            (Language::Go, "foo($$$A)", "call_expression"),
            (Language::JavaScript, "foo($$$A)", "call_expression"),
            (Language::TypeScript, "foo($$$A)", "call_expression"),
            (Language::Java, "foo($$$A)", "method_invocation"),
            (Language::C, "foo($$$A)", "call_expression"),
        ] {
            let p = Pattern::compile(pat, lang).unwrap_or_else(|e| panic!("{lang}: {e}"));
            let roots = p.roots();
            assert_eq!(roots.len(), 1, "{lang}: expected one root");
            assert_eq!(roots[0].kind(), expect, "{lang}");
        }
    }

    #[test]
    fn trailing_semicolon_keeps_the_statement() {
        let p = Pattern::compile("foo();", Language::Rust).expect("compile");
        let roots = p.roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].kind(), "expression_statement");
    }

    #[test]
    fn statement_sequence_yields_multiple_roots() {
        let p = Pattern::compile("foo();\nbar();", Language::Rust).expect("compile");
        let roots = p.roots();
        assert_eq!(roots.len(), 2);
        assert!(roots.iter().all(|r| r.kind() == "expression_statement"));
    }

    #[test]
    fn item_pattern_parses_raw() {
        let p = Pattern::compile("fn $NAME() { $$$BODY }", Language::Rust).expect("compile");
        let roots = p.roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].kind(), "function_item");
    }

    #[test]
    fn python_indented_pattern_compiles() {
        // Exercises the re-indenting wrapper: a multi-line, indentation-
        // sensitive fragment that is not a valid module on its own.
        let p = Pattern::compile("try:\n    $$$BODY\nexcept:\n    $$$H", Language::Python)
            .expect("compile");
        let roots = p.roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].kind(), "try_statement");
    }

    /// Clause-level patterns are the real test of context wrapping: an
    /// `except`/`catch`/match-arm is not grammatical on its own in any of these
    /// languages, so it only parses once the wrapper supplies the construct it
    /// hangs off.
    #[test]
    fn clause_patterns_need_and_get_a_host_construct() {
        let cases: &[(Language, &str, &str)] = &[
            (Language::Python, "except:\n    $$$BODY", "except_clause"),
            (Language::Rust, "$PAT => $EXPR", "match_arm"),
            (
                Language::JavaScript,
                "catch ($E) { $$$BODY }",
                "catch_clause",
            ),
            // Java's grammar rejects a bare identifier as a statement, so a
            // statement-sequence metavariable carries its terminator.
            (Language::Java, "catch ($T $E) { $$$BODY; }", "catch_clause"),
        ];

        for (lang, pat, expect) in cases {
            let p = Pattern::compile(pat, *lang).unwrap_or_else(|e| panic!("{lang}: {e}"));
            let roots = p.roots();
            assert_eq!(roots.len(), 1, "{lang}: expected one root for `{pat}`");
            assert_eq!(roots[0].kind(), *expect, "{lang}");
        }
    }

    /// The boundary of the identifier-encoding approach, pinned so it stays a
    /// known limitation rather than becoming a surprise.
    ///
    /// A metavariable is encoded as an identifier, so `$$$X` can only stand
    /// where a bare identifier is grammatical. A Rust block accepts one (as a
    /// tail expression); a Rust `impl` body does not accept one as an *item*,
    /// and a `match` block does not accept one as an *arm*. Documented in
    /// docs/PATTERNS.md.
    #[test]
    fn ellipsis_cannot_stand_where_an_identifier_is_ungrammatical() {
        // Grammatical: an identifier is a valid tail expression in a block.
        assert!(Pattern::compile("fn $NAME() { $$$BODY }", Language::Rust).is_ok());

        // Ungrammatical: an identifier is not an item, nor a match arm.
        assert!(matches!(
            Pattern::compile("impl $TYPE { $$$ITEMS }", Language::Rust),
            Err(NodeSeekError::PatternSyntax { .. })
        ));
        assert!(matches!(
            Pattern::compile("match $S { $$$ARMS }", Language::Rust),
            Err(NodeSeekError::PatternSyntax { .. })
        ));

        // The supported way to express those shapes.
        assert!(Pattern::compile("$PAT => $EXPR", Language::Rust).is_ok());
        assert!(
            Pattern::compile("impl $TRAIT for $TYPE { fn $M(&self) {} }", Language::Rust).is_ok()
        );
    }

    #[test]
    fn metavar_only_matches_leaves() {
        let p = Pattern::compile("$X.unwrap()", Language::Rust).expect("compile");
        let roots = p.roots();
        let root = roots[0];
        // The root is the whole call, not a metavariable.
        assert!(p.meta_of(root).is_none());
        // The receiver identifier is.
        let field = root.child(0).expect("callee");
        let receiver = field.child(0).expect("receiver");
        assert_eq!(p.meta_of(receiver).map(|m| m.name.as_str()), Some("X"));
    }
}

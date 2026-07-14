//! Language registry: grammar bindings, file-extension mapping, and the
//! per-language knowledge the pattern compiler needs (wrapper contexts,
//! comment kinds, expression-statement kinds).

use crate::error::{NodeSeekError, Result};
use std::fmt;
use std::str::FromStr;
use tree_sitter::Language as TsLanguage;

/// A language nodeseek can parse.
///
/// Seven tree-sitter grammars, eight entries: `tree-sitter-typescript` ships
/// two distinct grammars (TypeScript and TSX) which are not interchangeable,
/// so `.ts` and `.tsx` are separate languages here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    C,
    Go,
    Java,
    JavaScript,
    Python,
    Rust,
    Tsx,
    TypeScript,
}

/// Every language nodeseek supports, in a stable order.
pub const ALL_LANGUAGES: &[Language] = &[
    Language::C,
    Language::Go,
    Language::Java,
    Language::JavaScript,
    Language::Python,
    Language::Rust,
    Language::Tsx,
    Language::TypeScript,
];

impl Language {
    /// The canonical lowercase name, as accepted by `-l/--lang`.
    pub fn name(self) -> &'static str {
        match self {
            Language::C => "c",
            Language::Go => "go",
            Language::Java => "java",
            Language::JavaScript => "javascript",
            Language::Python => "python",
            Language::Rust => "rust",
            Language::Tsx => "tsx",
            Language::TypeScript => "typescript",
        }
    }

    /// File extensions (without the dot) that map to this language.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Language::C => &["c", "h"],
            Language::Go => &["go"],
            Language::Java => &["java"],
            Language::JavaScript => &["js", "jsx", "mjs", "cjs"],
            Language::Python => &["py", "pyi"],
            Language::Rust => &["rs"],
            Language::Tsx => &["tsx"],
            Language::TypeScript => &["ts", "mts", "cts"],
        }
    }

    /// The tree-sitter grammar for this language.
    ///
    /// All grammar crates depend on `tree-sitter-language` rather than on
    /// tree-sitter core, so they are ABI-decoupled from the core version and
    /// converge on a single `LanguageFn` type here.
    pub fn ts_language(self) -> TsLanguage {
        match self {
            Language::C => tree_sitter_c::LANGUAGE.into(),
            Language::Go => tree_sitter_go::LANGUAGE.into(),
            Language::Java => tree_sitter_java::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::Rust => tree_sitter_rust::LANGUAGE.into(),
            Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        }
    }

    /// Infer a language from a path's extension.
    pub fn from_path(path: &std::path::Path) -> Option<Language> {
        let ext = path.extension()?.to_str()?;
        Language::from_extension(ext)
    }

    /// Infer a language from a bare extension (no leading dot).
    ///
    /// Case-insensitive: `FOO.RS` and `foo.rs` are the same language, which
    /// matters on the case-insensitive filesystems macOS and Windows default to.
    pub fn from_extension(ext: &str) -> Option<Language> {
        let lowered = ext.to_ascii_lowercase();
        ALL_LANGUAGES
            .iter()
            .copied()
            .find(|lang| lang.extensions().contains(&lowered.as_str()))
    }

    /// Node kinds that represent comments, which matching ignores entirely.
    ///
    /// Kept as an explicit list rather than a `kind.contains("comment")` test
    /// so that a grammar inventing a node like `comment_directive` cannot
    /// silently change match semantics.
    pub fn comment_kinds(self) -> &'static [&'static str] {
        match self {
            Language::C => &["comment"],
            Language::Go => &["comment"],
            Language::Java => &["line_comment", "block_comment", "comment"],
            Language::JavaScript | Language::TypeScript | Language::Tsx => &["comment"],
            Language::Python => &["comment"],
            Language::Rust => &["line_comment", "block_comment"],
        }
    }

    /// Kinds that wrap a bare expression used in statement position.
    ///
    /// A pattern like `foo($$$ARGS)` parses as an expression statement once we
    /// place it in a statement context; we unwrap that layer so the pattern
    /// matches call expressions anywhere, not only as standalone statements.
    pub fn expression_statement_kinds(self) -> &'static [&'static str] {
        match self {
            Language::C => &["expression_statement"],
            Language::Go => &["expression_statement"],
            Language::Java => &["expression_statement"],
            Language::JavaScript | Language::TypeScript | Language::Tsx => {
                &["expression_statement"]
            }
            Language::Python => &["expression_statement"],
            Language::Rust => &["expression_statement"],
        }
    }

    /// Ordered contexts to try when parsing a pattern fragment.
    ///
    /// Tried in order; the first parse with no ERROR/MISSING node wins. Raw
    /// comes first so a pattern that is already a complete file parses as
    /// itself.
    pub fn wrappers(self) -> &'static [Wrapper] {
        match self {
            Language::Rust => &[
                Wrapper::Raw,
                Wrapper::Fixed {
                    prefix: "fn __nodeseek_wrap__() {\n",
                    suffix: "\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "fn __nodeseek_wrap__() {\nlet __nodeseek_expr__ = ",
                    suffix: ";\n}\n",
                },
                // Trait/impl items: `fn $NAME(&self) {}` and friends.
                Wrapper::Fixed {
                    prefix: "impl __NodeSeekWrap__ {\n",
                    suffix: "\n}\n",
                },
                // Match arms (`$PAT => $EXPR,`) exist only inside a `match`.
                Wrapper::Fixed {
                    prefix: "fn __nodeseek_wrap__() {\nmatch __nodeseek_scrutinee__ {\n",
                    suffix: "\n}\n}\n",
                },
            ],
            Language::Go => &[
                Wrapper::Fixed {
                    prefix: "package __nodeseek\n",
                    suffix: "\n",
                },
                Wrapper::Fixed {
                    prefix: "package __nodeseek\nfunc __nodeseek_wrap__() {\n",
                    suffix: "\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "package __nodeseek\nfunc __nodeseek_wrap__() {\n__nodeseek_expr__ := ",
                    suffix: "\n}\n",
                },
                // Switch cases exist only inside a `switch`.
                Wrapper::Fixed {
                    prefix: "package __nodeseek\nfunc __nodeseek_wrap__() {\nswitch {\n",
                    suffix: "\n}\n}\n",
                },
                Wrapper::Raw,
            ],
            Language::Python => &[
                Wrapper::Raw,
                // Python is whitespace-sensitive, so the snippet is re-indented
                // under the wrapper rather than concatenated verbatim.
                Wrapper::Indented {
                    prefix: "def __nodeseek_wrap__():\n",
                    indent: "    ",
                    suffix: "\n",
                },
                // `except:` / `finally:` clauses are only grammatical as part of
                // a `try`, so a pattern targeting one needs a `try` to hang off.
                Wrapper::Fixed {
                    prefix: "try:\n    pass\n",
                    suffix: "\n",
                },
            ],
            Language::JavaScript | Language::TypeScript | Language::Tsx => &[
                Wrapper::Raw,
                Wrapper::Fixed {
                    prefix: "function __nodeseek_wrap__() {\n",
                    suffix: "\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "function __nodeseek_wrap__() {\nconst __nodeseek_expr__ = ",
                    suffix: ";\n}\n",
                },
                // `catch`/`finally` clauses hang off a `try`. This must precede
                // the class-body wrapper: `catch (e) {}` is also a perfectly
                // valid shorthand *method* named `catch`, so the class body
                // would otherwise claim it first and silently produce a
                // `method_definition`.
                Wrapper::Fixed {
                    prefix: "function __nodeseek_wrap__() {\ntry {}\n",
                    suffix: "\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "class __NodeSeekWrap__ {\n",
                    suffix: "\n}\n",
                },
            ],
            Language::Java => &[
                Wrapper::Fixed {
                    prefix: "class __NodeSeekWrap__ {\nvoid __nodeseek_wrap__() {\n",
                    suffix: "\n}\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "class __NodeSeekWrap__ {\nvoid __nodeseek_wrap__() {\nvar __nodeseek_expr__ = ",
                    suffix: ";\n}\n}\n",
                },
                // `catch`/`finally` clauses hang off a `try`. As in JavaScript,
                // this must precede the class-body wrapper: `catch (T e) {...}`
                // is shaped exactly like a *constructor* named `catch`, which a
                // class body would otherwise accept first.
                Wrapper::Fixed {
                    prefix: "class __NodeSeekWrap__ {\nvoid __nodeseek_wrap__() {\ntry {}\n",
                    suffix: "\n}\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "class __NodeSeekWrap__ {\n",
                    suffix: "\n}\n",
                },
                Wrapper::Raw,
            ],
            Language::C => &[
                Wrapper::Fixed {
                    prefix: "void __nodeseek_wrap__(void) {\n",
                    suffix: "\n}\n",
                },
                Wrapper::Fixed {
                    prefix: "void __nodeseek_wrap__(void) {\nint __nodeseek_expr__ = ",
                    suffix: ";\n}\n",
                },
                // Switch cases exist only inside a `switch`.
                Wrapper::Fixed {
                    prefix: "void __nodeseek_wrap__(void) {\nswitch (0) {\n",
                    suffix: "\n}\n}\n",
                },
                Wrapper::Raw,
            ],
        }
    }
}

/// A context that a pattern fragment is embedded in so that it parses cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrapper {
    /// Parse the snippet as-is.
    Raw,
    /// Concatenate `prefix + snippet + suffix`.
    Fixed {
        prefix: &'static str,
        suffix: &'static str,
    },
    /// Concatenate `prefix + indent(snippet) + suffix`, indenting every line.
    /// Required for Python, where a statement's column position is syntax.
    Indented {
        prefix: &'static str,
        indent: &'static str,
        suffix: &'static str,
    },
}

impl Wrapper {
    /// Embed `snippet`, returning the full source and the byte offset at which
    /// the snippet begins inside it.
    pub fn apply(&self, snippet: &str) -> (String, usize) {
        match self {
            Wrapper::Raw => (snippet.to_string(), 0),
            Wrapper::Fixed { prefix, suffix } => {
                let text = format!("{prefix}{snippet}{suffix}");
                (text, prefix.len())
            }
            Wrapper::Indented {
                prefix,
                indent,
                suffix,
            } => {
                let body: Vec<String> = snippet
                    .lines()
                    .map(|line| {
                        if line.trim().is_empty() {
                            String::new()
                        } else {
                            format!("{indent}{line}")
                        }
                    })
                    .collect();
                let text = format!("{}{}{}", prefix, body.join("\n"), suffix);
                (text, prefix.len())
            }
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Language {
    type Err = NodeSeekError;

    fn from_str(s: &str) -> Result<Language> {
        let lowered = s.to_ascii_lowercase();
        // A few aliases people reach for out of habit.
        let canonical = match lowered.as_str() {
            "js" => "javascript",
            "ts" => "typescript",
            "py" => "python",
            "rs" => "rust",
            other => other,
        };
        ALL_LANGUAGES
            .iter()
            .copied()
            .find(|lang| lang.name() == canonical)
            .ok_or_else(|| NodeSeekError::UnknownLanguage(s.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    /// The spike that de-risked this whole project: every grammar must load
    /// into tree-sitter core and parse a representative snippet with no ERROR
    /// nodes. A runtime ABI rejection would surface here.
    #[test]
    fn every_grammar_loads_and_parses() {
        let samples: &[(Language, &str)] = &[
            (Language::C, "int main(void) { return foo(1, 2); }\n"),
            (
                Language::Go,
                "package main\nfunc main() { fmt.Println(\"hi\") }\n",
            ),
            (
                Language::Java,
                "class A { void m() { System.out.println(\"hi\"); } }\n",
            ),
            (Language::JavaScript, "const x = foo(1, 2).bar();\n"),
            (Language::Python, "def f(a):\n    return foo(a).bar()\n"),
            (
                Language::Rust,
                "fn main() { let x = foo(1, 2).unwrap(); }\n",
            ),
            (
                Language::Tsx,
                "const App = () => <div className=\"x\">{value}</div>;\n",
            ),
            (
                Language::TypeScript,
                "function f(a: number): string { return g(a); }\n",
            ),
        ];

        for (lang, src) in samples {
            let mut parser = Parser::new();
            parser
                .set_language(&lang.ts_language())
                .unwrap_or_else(|e| panic!("{lang}: grammar rejected by core: {e}"));
            let tree = parser
                .parse(src, None)
                .unwrap_or_else(|| panic!("{lang}: parse returned None"));
            assert!(
                !tree.root_node().has_error(),
                "{lang}: sample failed to parse cleanly:\n{}",
                tree.root_node().to_sexp()
            );
        }
    }

    #[test]
    fn extensions_map_uniquely() {
        assert_eq!(Language::from_extension("rs"), Some(Language::Rust));
        assert_eq!(Language::from_extension("tsx"), Some(Language::Tsx));
        assert_eq!(Language::from_extension("ts"), Some(Language::TypeScript));
        assert_eq!(Language::from_extension("nope"), None);
        // Case-insensitive filesystems produce uppercase extensions.
        assert_eq!(Language::from_extension("RS"), Some(Language::Rust));
        assert_eq!(Language::from_extension("Py"), Some(Language::Python));

        // No extension may be claimed by two languages.
        let mut seen = std::collections::HashMap::new();
        for lang in ALL_LANGUAGES {
            for ext in lang.extensions() {
                if let Some(prev) = seen.insert(*ext, *lang) {
                    panic!("extension {ext} claimed by both {prev} and {lang}");
                }
            }
        }
    }

    #[test]
    fn language_parses_from_name_and_alias() {
        assert_eq!("rust".parse::<Language>().expect("rust"), Language::Rust);
        assert_eq!("RUST".parse::<Language>().expect("RUST"), Language::Rust);
        assert_eq!("py".parse::<Language>().expect("py"), Language::Python);
        assert!("cobol".parse::<Language>().is_err());
    }

    #[test]
    fn indented_wrapper_reindents_every_line() {
        let w = Wrapper::Indented {
            prefix: "def __nodeseek_wrap__():\n",
            indent: "    ",
            suffix: "\n",
        };
        let (text, start) = w.apply("if x:\n    y()");
        assert_eq!(text, "def __nodeseek_wrap__():\n    if x:\n        y()\n");
        assert_eq!(&text[start..start + 5], "    i");
    }
}

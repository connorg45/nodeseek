//! # nodeseek-core
//!
//! The structural search and rewrite engine behind the `nodeseek` CLI: it parses
//! source with tree-sitter, matches patterns against the AST, and applies
//! rewrites.
//!
//! This crate knows nothing about terminals, colors, file walking, or exit
//! codes — that boundary is deliberate and lives in `nodeseek-cli`. Everything here
//! operates on strings and syntax trees, which is what makes the engine
//! testable without spawning a process.
//!
//! The [`matcher`] module is the correctness core; [`pattern`] prepares patterns
//! for it, and [`rewrite`] and [`rules`] build on what it reports.
//!
//! ```
//! use nodeseek_core::{Language, Pattern, search};
//!
//! let pattern = Pattern::compile("$X.unwrap()", Language::Rust)?;
//! let source = "fn main() { let v = compute().unwrap(); }";
//! let matches = search(&pattern, source)?;
//!
//! assert_eq!(matches.len(), 1);
//! assert_eq!(matches[0].text(source), "compute().unwrap()");
//! assert_eq!(matches[0].binding_text("X", source), Some("compute()"));
//! # Ok::<(), nodeseek_core::NodeSeekError>(())
//! ```

pub mod error;
pub mod lang;
pub mod matcher;
pub mod pattern;
pub mod rewrite;
pub mod rules;

pub use error::{NodeSeekError, Result};
pub use lang::{ALL_LANGUAGES, Language, Wrapper};
pub use matcher::{
    Binding, BindingKind, Match, SearchOutcome, Span, parse_source, search, search_tree,
    search_with_diagnostics,
};
pub use pattern::{MetaKind, MetaVar, Pattern};
pub use rewrite::{Edit, Replacement, RewriteOutcome, apply_edits, rewrite};
pub use rules::{CompiledRule, Finding, Rule, RuleSet, Severity};

//! Error types for the engine.
//!
//! Everything reachable from user input (a pattern string, a rule file, a
//! source file) returns `Result` rather than panicking. nodeseek ships a lint rule
//! that flags `.unwrap()`, so it would be a poor look for the engine to be full
//! of them: `unwrap`/`expect` appear in this crate only in tests and on
//! invariants the type system cannot express but the code guarantees.

use std::path::PathBuf;
use thiserror::Error;

/// Result alias used throughout the engine.
pub type Result<T> = std::result::Result<T, NodeSeekError>;

/// Anything that can go wrong parsing, matching, rewriting, or loading rules.
#[derive(Debug, Error)]
pub enum NodeSeekError {
    #[error("unknown language `{0}`; run `nodeseek languages` to list supported languages")]
    UnknownLanguage(String),

    #[error("cannot infer language for `{}`; pass -l/--lang", .0.display())]
    UndeterminedLanguage(PathBuf),

    #[error("tree-sitter rejected the {language} grammar: {source}")]
    GrammarLoad {
        language: &'static str,
        #[source]
        source: tree_sitter::LanguageError,
    },

    #[error("failed to parse {language} source (tree-sitter returned no tree)")]
    ParseFailed { language: &'static str },

    #[error("pattern is not valid {language} syntax in any supported context:\n  {pattern}")]
    PatternSyntax {
        language: &'static str,
        pattern: String,
    },

    #[error("pattern is empty")]
    EmptyPattern,

    #[error("{0}")]
    Usage(String),

    #[error("replacement references `${name}`, which the pattern never binds")]
    UnboundMetavariable { name: String },

    #[error("`{name}` is used as both `${name}` and `$$${name}`; a metavariable has one arity")]
    MetavariableArityConflict { name: String },

    #[error("rule `{id}`: {message}")]
    InvalidRule { id: String, message: String },

    #[error("failed to parse rule file `{}`: {source}", .path.display())]
    RuleSyntax {
        path: PathBuf,
        #[source]
        source: serde_yaml_ng::Error,
    },

    #[error("invalid glob `{glob}` in rule `{id}`: {source}")]
    InvalidGlob {
        id: String,
        glob: String,
        #[source]
        source: globset::Error,
    },

    #[error("io error on `{}`: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl NodeSeekError {
    /// Attach a path to an io error.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        NodeSeekError::Io {
            path: path.into(),
            source,
        }
    }
}

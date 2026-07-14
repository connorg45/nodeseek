//! Subcommand implementations.

pub mod languages;
pub mod parse;
pub mod rewrite;
pub mod scan;
pub mod search;

use nodeseek_core::{Language, NodeSeekError, Pattern};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// A pattern compiled lazily, once per language, on the thread that needs it.
///
/// A tree-sitter `Tree` is not worth sharing between threads, and compiling a
/// pattern costs microseconds, so each worker thread simply builds its own.
pub struct PatternCache {
    source: String,
    compiled: HashMap<Language, Option<Pattern>>,
}

impl PatternCache {
    pub fn new(source: &str) -> PatternCache {
        PatternCache {
            source: source.to_string(),
            compiled: HashMap::new(),
        }
    }

    /// The pattern compiled for `language`, or `None` if it is not valid there.
    pub fn get(&mut self, language: Language) -> Option<&Pattern> {
        self.compiled
            .entry(language)
            .or_insert_with(|| Pattern::compile(&self.source, language).ok())
            .as_ref()
    }
}

/// The languages present among `files`.
pub fn languages_present(files: &[PathBuf]) -> BTreeSet<Language> {
    files
        .iter()
        .filter_map(|p| Language::from_path(p))
        .collect()
}

/// Check that a pattern compiles for at least one language actually present.
///
/// Doing this up front turns "silently zero matches" into an actionable error:
/// a Rust pattern pointed at a tree of Python files is a mistake, not a result.
pub fn usable_languages(
    pattern: &str,
    files: &[PathBuf],
    forced: Option<Language>,
) -> Result<Vec<Language>, NodeSeekError> {
    let candidates: Vec<Language> = match forced {
        Some(lang) => vec![lang],
        None => languages_present(files).into_iter().collect(),
    };

    // No supported files under the given paths. That is grep's "searched
    // nothing, found nothing" — a quiet exit 1 from search — not a pattern
    // error, and without a language there is nothing to compile the pattern
    // against anyway.
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let mut usable = Vec::new();
    let mut first_error = None;

    for language in candidates {
        match Pattern::compile(pattern, language) {
            Ok(_) => usable.push(language),
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }

    if usable.is_empty() {
        return Err(first_error.unwrap_or(NodeSeekError::EmptyPattern));
    }
    Ok(usable)
}

/// Drop files whose language the pattern cannot be compiled for.
pub fn retain_usable(files: Vec<PathBuf>, usable: &[Language]) -> Vec<PathBuf> {
    files
        .into_iter()
        .filter(|p| Language::from_path(p).is_some_and(|lang| usable.contains(&lang)))
        .collect()
}

/// Resolve the language of a path, which the walker has already vetted.
pub fn language_of(path: &Path) -> Option<Language> {
    Language::from_path(path)
}

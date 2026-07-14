//! Gitignore-aware file collection and parallel processing.
//!
//! The division of labour: `ignore` decides *which* files exist, rayon decides
//! *who* processes them, and `nodeseek-core` decides what they mean. Nothing in this
//! module knows how matching works.

use crate::cli::WalkArgs;
use nodeseek_core::Language;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counters reported by `--stats`.
#[derive(Debug, Default)]
pub struct Stats {
    pub files_scanned: AtomicUsize,
    pub files_skipped: AtomicUsize,
    pub parse_failures: AtomicUsize,
}

impl Stats {
    pub fn scanned(&self) -> usize {
        self.files_scanned.load(Ordering::Relaxed)
    }
    pub fn skipped(&self) -> usize {
        self.files_skipped.load(Ordering::Relaxed)
    }
    pub fn failures(&self) -> usize {
        self.parse_failures.load(Ordering::Relaxed)
    }
}

/// Collect every file under `paths` that nodeseek knows how to parse.
///
/// `language` restricts the walk to one language; when `None`, a file's language
/// is inferred from its extension and files of unknown type are dropped.
pub fn collect_files(
    paths: &[PathBuf],
    language: Option<Language>,
    args: &WalkArgs,
) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = if paths.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        paths.to_vec()
    };

    let mut builder = ignore::WalkBuilder::new(&roots[0]);
    for root in &roots[1..] {
        builder.add(root);
    }
    builder
        .standard_filters(!args.no_ignore)
        .hidden(!args.hidden)
        .git_ignore(!args.no_ignore)
        .git_global(!args.no_ignore)
        .git_exclude(!args.no_ignore);

    let mut files: Vec<PathBuf> = builder
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .map(|entry| entry.into_path())
        .filter(|path| match language {
            Some(wanted) => Language::from_path(path) == Some(wanted),
            None => Language::from_path(path).is_some(),
        })
        .collect();

    // A stable order keeps output deterministic regardless of thread scheduling.
    files.sort();
    files
}

/// Read a file, returning `None` if it is binary or unreadable.
///
/// Files are UTF-8 or they are not source code as far as nodeseek is concerned; the
/// tree-sitter grammars all expect text.
pub fn read_source(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    // A NUL byte in the first 8 KiB is the usual "this is binary" heuristic, and
    // it is what ripgrep does.
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Process every file in parallel, gathering per-file results in input order.
///
/// `init` runs once per worker thread. That is how the per-thread parser and
/// compiled pattern are built: a tree-sitter `Parser` is not worth sharing
/// across threads, and compiling a pattern costs microseconds, so each thread
/// simply gets its own.
pub fn process<T, S>(
    files: &[PathBuf],
    args: &WalkArgs,
    stats: &Stats,
    init: impl Fn() -> S + Sync + Send,
    run: impl Fn(&mut S, &Path, &str) -> Option<T> + Sync + Send,
) -> Vec<T>
where
    T: Send,
    S: Send,
{
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(args.threads.unwrap_or(0))
        .build();

    let work = || {
        files
            .par_iter()
            .map_init(&init, |state, path| {
                let Some(source) = read_source(path) else {
                    stats.files_skipped.fetch_add(1, Ordering::Relaxed);
                    return None;
                };
                stats.files_scanned.fetch_add(1, Ordering::Relaxed);
                run(state, path, &source)
            })
            .flatten()
            .collect::<Vec<T>>()
    };

    match pool {
        Ok(pool) => pool.install(work),
        // A thread pool that will not build is not worth failing the run over;
        // rayon's global pool is a fine fallback.
        Err(_) => work(),
    }
}

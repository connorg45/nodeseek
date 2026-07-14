//! `nodeseek search` — find a structural pattern.

use crate::cli::SearchArgs;
use crate::commands::{PatternCache, language_of, retain_usable, usable_languages};
use crate::exit::ExitCode;
use crate::output::{JsonMatch, Painter, print_matches};
use crate::walk::{Stats, collect_files, process};
use nodeseek_core::{Language, Match, search_with_diagnostics};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// One file's worth of results.
struct FileMatches {
    path: PathBuf,
    language: Language,
    source: String,
    matches: Vec<Match>,
}

pub fn run(args: SearchArgs) -> Result<ExitCode, nodeseek_core::NodeSeekError> {
    let started = Instant::now();
    let painter = Painter::new(args.walk.color);

    let language = args.lang.as_deref().map(str::parse).transpose()?;
    let files = collect_files(&args.paths, language, &args.walk);

    // Fail loudly if the pattern is not valid for anything we are about to read.
    let usable = usable_languages(&args.pattern, &files, language)?;
    let files = retain_usable(files, &usable);

    let stats = Stats::default();
    let mut results = process(
        &files,
        &args.walk,
        &stats,
        || PatternCache::new(&args.pattern),
        |cache, path, source| {
            let language = language_of(path)?;
            let pattern = cache.get(language)?;
            let outcome = search_with_diagnostics(pattern, source).ok()?;

            if outcome.had_parse_errors {
                stats.parse_failures.fetch_add(1, Ordering::Relaxed);
            }
            if outcome.matches.is_empty() {
                return None;
            }
            Some(FileMatches {
                path: path.to_path_buf(),
                language,
                source: source.to_string(),
                matches: outcome.matches,
            })
        },
    );

    results.sort_by(|a, b| a.path.cmp(&b.path));

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut total = 0;

    for file in &results {
        total += file.matches.len();
        if args.json {
            for m in &file.matches {
                let record = JsonMatch::new(&file.path, file.language, &file.source, m);
                let line = serde_json::to_string(&record).map_err(|e| {
                    nodeseek_core::NodeSeekError::Io {
                        path: file.path.clone(),
                        source: std::io::Error::other(e),
                    }
                })?;
                writeln!(out, "{line}").ok();
            }
        } else {
            print_matches(
                &mut out,
                &painter,
                &file.path,
                &file.source,
                &file.matches,
                args.context,
            )
            .ok();
        }
    }

    if args.stats {
        writeln!(
            out,
            "{total} matches in {} files | {} scanned, {} skipped as binary, {} with syntax errors | {:.3}s",
            results.len(),
            stats.scanned(),
            stats.skipped(),
            stats.failures(),
            started.elapsed().as_secs_f64()
        )
        .ok();
    }

    out.flush().ok();

    // ripgrep's convention: a clean run that found nothing exits 1, so that
    // `nodeseek search ... && echo found` composes.
    Ok(if total > 0 {
        ExitCode::Success
    } else {
        ExitCode::NoMatches
    })
}

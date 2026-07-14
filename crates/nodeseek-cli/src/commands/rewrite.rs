//! `nodeseek rewrite` — apply a structural codemod.
//!
//! Dry-run is the default. Nothing touches the disk unless `--write` is passed.

use crate::cli::RewriteArgs;
use crate::commands::{language_of, retain_usable, usable_languages};
use crate::exit::ExitCode;
use crate::output::{Painter, print_diff};
use crate::walk::{Stats, collect_files, process};
use nodeseek_core::{Language, NodeSeekError, Pattern, Replacement, rewrite};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

/// One file's proposed rewrite.
struct FileRewrite {
    path: PathBuf,
    before: String,
    after: String,
    applied: usize,
    skipped: usize,
}

/// Per-thread state: the pattern and its replacement, compiled once per
/// language on the thread that needs them.
struct Codemod {
    pattern_source: String,
    template: String,
    cache: HashMap<Language, Option<(Pattern, Replacement)>>,
}

impl Codemod {
    fn get(&mut self, language: Language) -> Option<&(Pattern, Replacement)> {
        // Destructured so the cache can be borrowed mutably while the two source
        // strings are borrowed immutably.
        let Codemod {
            pattern_source,
            template,
            cache,
        } = self;

        cache
            .entry(language)
            .or_insert_with(|| {
                let pattern = Pattern::compile(pattern_source, language).ok()?;
                let replacement = Replacement::compile(template, &pattern).ok()?;
                Some((pattern, replacement))
            })
            .as_ref()
    }
}

pub fn run(args: RewriteArgs) -> Result<ExitCode, NodeSeekError> {
    let started = Instant::now();
    let painter = Painter::new(args.walk.color);

    let language = args.lang.as_deref().map(str::parse).transpose()?;
    let files = collect_files(&args.paths, language, &args.walk);

    let usable = usable_languages(&args.pattern, &files, language)?;

    // Validate the replacement against every language we intend to use, so a
    // typo in the template fails before a single file is touched.
    for language in &usable {
        let pattern = Pattern::compile(&args.pattern, *language)?;
        Replacement::compile(&args.replacement, &pattern)?;
    }

    let files = retain_usable(files, &usable);
    let stats = Stats::default();

    let mut results = process(
        &files,
        &args.walk,
        &stats,
        || Codemod {
            pattern_source: args.pattern.clone(),
            template: args.replacement.clone(),
            cache: HashMap::new(),
        },
        |state, path, source| {
            let language = language_of(path)?;
            let (pattern, replacement) = state.get(language)?;

            let outcome = rewrite(pattern, replacement, source).ok()?;
            if !outcome.changed() || outcome.new_source == source {
                return None;
            }

            Some(FileRewrite {
                path: path.to_path_buf(),
                before: source.to_string(),
                after: outcome.new_source,
                applied: outcome.applied,
                skipped: outcome.skipped_overlaps,
            })
        },
    );

    results.sort_by(|a, b| a.path.cmp(&b.path));

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());

    let mut edits = 0;
    let mut skipped = 0;

    for file in &results {
        edits += file.applied;
        skipped += file.skipped;

        if args.write {
            std::fs::write(&file.path, &file.after)
                .map_err(|e| NodeSeekError::io(&file.path, e))?;
        } else {
            print_diff(&mut out, &painter, &file.path, &file.before, &file.after).ok();
        }
    }

    let verb = if args.write { "applied" } else { "would apply" };
    writeln!(
        out,
        "{verb} {edits} edits across {} files in {:.3}s",
        results.len(),
        started.elapsed().as_secs_f64()
    )
    .ok();

    if skipped > 0 {
        writeln!(
            out,
            "skipped {skipped} overlapping matches (the outermost match wins)"
        )
        .ok();
    }
    if !args.write && !results.is_empty() {
        writeln!(out, "{}", painter.dim("re-run with --write to apply")).ok();
    }

    out.flush().ok();
    Ok(ExitCode::Success)
}

//! `nodeseek scan` — run YAML rules across a codebase.
//!
//! Each file is parsed **once**, and every applicable rule is matched against
//! that one tree. Parsing dominates the cost of a check, so paying for it per
//! rule instead of per file is a measured 2.7x slowdown on an 8-rule pack over
//! the ripgrep corpus — which is exactly how the first version of this command
//! worked. Numbers in docs/BENCHMARKS.md.
//!
//! With `--fix`, rules that carry a `fix` template turn their findings into
//! edits: a unified diff by default, applied to disk with `--write`. The edit
//! machinery is the same as `nodeseek rewrite`'s, overlap resolution included.

use crate::cli::{ScanArgs, ScanFormat};
use crate::exit::ExitCode;
use crate::output::{Painter, print_diff};
use crate::walk::{Stats, collect_files, process};
use nodeseek_core::{
    Edit, Finding, Language, NodeSeekError, RuleSet, Severity, apply_edits, parse_source,
};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One scanned file: its findings, and its source when `--fix` needs it back.
struct FileScan {
    path: PathBuf,
    source: Option<String>,
    findings: Vec<Finding>,
}

/// One finding, as emitted by `--format json`.
#[derive(Debug, Serialize)]
struct JsonFinding<'a> {
    file: &'a Path,
    rule_id: &'a str,
    severity: Severity,
    message: &'a str,
    note: Option<&'a str>,
    span: &'a nodeseek_core::Span,
    matched: &'a str,
    fix: Option<&'a str>,
}

pub fn run(args: ScanArgs) -> Result<ExitCode, NodeSeekError> {
    let started = Instant::now();
    let painter = Painter::new(args.walk.color);

    if args.fix && args.format != ScanFormat::Text {
        return Err(NodeSeekError::Usage(
            "--fix emits diffs, which only make sense with --format text".to_string(),
        ));
    }

    // Rules are validated eagerly: a broken pattern or a fix template that
    // references an unbound metavariable is a usage error, and it surfaces here
    // rather than partway through the scan.
    let rules = RuleSet::load(&args.rules)?;
    if rules.is_empty() {
        return Err(NodeSeekError::InvalidRule {
            id: args.rules.display().to_string(),
            message: "no rules found".to_string(),
        });
    }

    // Scan every file any rule could apply to, then let each rule filter.
    let files = collect_files(&args.paths, None, &args.walk);
    let files: Vec<PathBuf> = files
        .into_iter()
        .filter(|path| rules.for_path(path).next().is_some())
        .collect();

    let stats = Stats::default();
    let rules_ref = &rules;
    let keep_source = args.fix;

    let mut file_scans = process(
        &files,
        &args.walk,
        &stats,
        // Each thread compiles the rules it needs, once.
        std::collections::HashMap::<String, nodeseek_core::CompiledRule>::new,
        |compiled, path, source| {
            // All rules that apply to a file share its language, so one parse
            // serves every rule.
            let language = Language::from_path(path)?;
            let tree = parse_source(language, source).ok()?;

            let mut findings: Vec<Finding> = Vec::new();
            for rule in rules_ref.for_path(path) {
                if !compiled.contains_key(&rule.id) {
                    let Ok(built) = rule.compile() else { continue };
                    compiled.insert(rule.id.clone(), built);
                }
                let Some(entry) = compiled.get(&rule.id) else {
                    continue;
                };
                let Ok(rule_findings) = entry.check_tree(source, &tree) else {
                    continue;
                };
                findings.extend(rule_findings);
            }

            if findings.is_empty() {
                return None;
            }
            findings.sort_by(|a, b| {
                a.span
                    .start_byte
                    .cmp(&b.span.start_byte)
                    .then(a.rule_id.cmp(&b.rule_id))
            });
            Some(FileScan {
                path: path.to_path_buf(),
                source: keep_source.then(|| source.to_string()),
                findings,
            })
        },
    );

    file_scans.sort_by(|a, b| a.path.cmp(&b.path));

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());

    for scan in &file_scans {
        for finding in &scan.findings {
            match args.format {
                ScanFormat::Text => write_text(&mut out, &painter, &scan.path, finding),
                ScanFormat::Json => write_json(&mut out, &scan.path, finding),
                ScanFormat::Github => write_github(&mut out, &scan.path, finding),
            }
        }
    }

    if args.fix {
        apply_fixes(&mut out, &painter, &file_scans, args.write)?;
    }

    let total: usize = file_scans.iter().map(|s| s.findings.len()).sum();
    let errors: usize = file_scans
        .iter()
        .flat_map(|s| &s.findings)
        .filter(|f| f.severity == Severity::Error)
        .count();

    if args.stats {
        writeln!(
            out,
            "{total} findings ({errors} errors) from {} rules over {} files in {:.3}s",
            rules.len(),
            stats.scanned(),
            started.elapsed().as_secs_f64()
        )
        .ok();
    }

    out.flush().ok();

    // Only error-severity findings fail the build; warnings and info are
    // advisory. `--fix --write` does not launder the exit code: the findings
    // existed, and CI should still see them.
    Ok(if errors > 0 {
        ExitCode::Findings
    } else {
        ExitCode::Success
    })
}

/// Turn findings with `fix` templates into edits, then diff or apply them.
fn apply_fixes(
    out: &mut impl Write,
    painter: &Painter,
    file_scans: &[FileScan],
    write: bool,
) -> Result<(), NodeSeekError> {
    let mut fixes = 0;
    let mut files_changed = 0;
    let mut skipped = 0;

    for scan in file_scans {
        let Some(source) = &scan.source else { continue };

        let edits: Vec<Edit> = scan
            .findings
            .iter()
            .filter_map(|finding| {
                finding.fix.as_ref().map(|text| Edit {
                    range: finding.span.range(),
                    new_text: text.clone(),
                })
            })
            .collect();
        if edits.is_empty() {
            continue;
        }

        let (new_source, applied, dropped) = apply_edits(source, edits);
        if new_source == *source {
            continue;
        }

        fixes += applied;
        skipped += dropped;
        files_changed += 1;

        if write {
            std::fs::write(&scan.path, &new_source)
                .map_err(|e| NodeSeekError::io(&scan.path, e))?;
        } else {
            print_diff(out, painter, &scan.path, source, &new_source).ok();
        }
    }

    let verb = if write { "applied" } else { "would apply" };
    writeln!(out, "{verb} {fixes} fixes across {files_changed} files").ok();
    if skipped > 0 {
        writeln!(
            out,
            "skipped {skipped} overlapping fixes (the outermost finding wins)"
        )
        .ok();
    }
    if !write && files_changed > 0 {
        writeln!(out, "{}", painter.dim("re-run with --fix --write to apply")).ok();
    }
    Ok(())
}

fn write_text(out: &mut impl Write, painter: &Painter, path: &Path, f: &Finding) {
    writeln!(
        out,
        "{}:{}:{}: {} [{}] {}",
        painter.path(&path.display().to_string()),
        painter.line_number(f.span.start_row + 1),
        f.span.start_column + 1,
        painter.severity(f.severity),
        f.rule_id,
        f.message,
    )
    .ok();

    if let Some(note) = &f.note {
        writeln!(out, "    {}", painter.dim(note)).ok();
    }
    if let Some(fix) = &f.fix {
        writeln!(
            out,
            "    {} {}",
            painter.dim("suggested fix:"),
            painter.added(fix)
        )
        .ok();
    }
}

fn write_json(out: &mut impl Write, path: &Path, f: &Finding) {
    let record = JsonFinding {
        file: path,
        rule_id: &f.rule_id,
        severity: f.severity,
        message: &f.message,
        note: f.note.as_deref(),
        span: &f.span,
        matched: &f.matched,
        fix: f.fix.as_deref(),
    };
    if let Ok(line) = serde_json::to_string(&record) {
        writeln!(out, "{line}").ok();
    }
}

/// GitHub Actions workflow annotations.
///
/// `info` maps to `notice`, which is the only one of the three GitHub spells
/// differently.
fn write_github(out: &mut impl Write, path: &Path, f: &Finding) {
    let level = match f.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "notice",
    };
    writeln!(
        out,
        "::{level} file={},line={},col={},title={}::{}",
        path.display(),
        f.span.start_row + 1,
        f.span.start_column + 1,
        f.rule_id,
        // A newline would terminate the annotation early.
        f.message.replace('\n', " "),
    )
    .ok();
}

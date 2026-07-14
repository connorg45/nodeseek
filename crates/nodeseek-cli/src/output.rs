//! Terminal and machine-readable output.
//!
//! Everything that knows what a color is lives here. `nodeseek-core` reports
//! matches; this module decides how they look.

use crate::cli::ColorChoice;
use nodeseek_core::{Language, Match, Severity, Span};
use owo_colors::OwoColorize;
use serde::Serialize;
use std::io::IsTerminal;
use std::path::Path;

/// Applies (or withholds) color.
#[derive(Debug, Clone, Copy)]
pub struct Painter {
    enabled: bool,
}

impl Painter {
    pub fn new(choice: ColorChoice) -> Painter {
        let enabled = match choice {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            // The conventional trio: honor NO_COLOR, and don't emit escapes into
            // a pipe.
            ColorChoice::Auto => {
                std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal()
            }
        };
        Painter { enabled }
    }

    pub fn path(&self, text: &str) -> String {
        if self.enabled {
            text.magenta().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn line_number(&self, n: usize) -> String {
        if self.enabled {
            n.green().to_string()
        } else {
            n.to_string()
        }
    }

    pub fn matched(&self, text: &str) -> String {
        if self.enabled {
            text.red().bold().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn dim(&self, text: &str) -> String {
        if self.enabled {
            text.dimmed().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn severity(&self, severity: Severity) -> String {
        let label = severity.as_str();
        if !self.enabled {
            return label.to_string();
        }
        match severity {
            Severity::Error => label.red().bold().to_string(),
            Severity::Warning => label.yellow().bold().to_string(),
            Severity::Info => label.blue().bold().to_string(),
        }
    }

    pub fn added(&self, text: &str) -> String {
        if self.enabled {
            text.green().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn removed(&self, text: &str) -> String {
        if self.enabled {
            text.red().to_string()
        } else {
            text.to_string()
        }
    }
}

/// Render one file's matches in the default, ripgrep-like style.
///
/// Prints a path header, then each matching line prefixed with its 1-based line
/// number and with the matched spans highlighted.
///
/// Rendering is line-oriented, not match-oriented, and that distinction is a
/// bug class: iterating matches and printing each one's lines re-prints any
/// line that two matches share, and re-prints (out of order!) any line inside
/// two overlapping context windows. So matches are first folded into merged
/// row blocks, and each row is printed exactly once with every span that
/// touches it highlighted.
pub fn print_matches(
    out: &mut impl std::io::Write,
    painter: &Painter,
    path: &Path,
    source: &str,
    matches: &[Match],
    context: usize,
) -> std::io::Result<()> {
    if matches.is_empty() {
        return Ok(());
    }

    let lines: Vec<&str> = source.lines().collect();
    let last_row = lines.len().saturating_sub(1);
    writeln!(out, "{}", painter.path(&path.display().to_string()))?;

    // Fold the matches' context windows into disjoint row blocks. Matches
    // arrive in document order, so one forward pass suffices; adjacent blocks
    // merge so no separator is printed between them.
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for m in matches {
        let first = m.span.start_row.saturating_sub(context);
        let last = (m.span.end_row + context).min(last_row);
        match blocks.last_mut() {
            Some((_, previous_last)) if first <= previous_last.saturating_add(1) => {
                *previous_last = (*previous_last).max(last);
            }
            _ => blocks.push((first, last)),
        }
    }

    for (index, (first, last)) in blocks.iter().enumerate() {
        // Separate discontiguous context blocks the way grep does.
        if index > 0 && context > 0 {
            writeln!(out, "{}", painter.dim("--"))?;
        }

        for row in *first..=*last {
            let line = lines.get(row).copied().unwrap_or_default();
            let segments = segments_on_row(matches, row, line.len());
            writeln!(
                out,
                "{}:{}",
                painter.line_number(row + 1),
                render_segments(painter, line, &segments)
            )?;
        }
    }

    writeln!(out)?;
    Ok(())
}

/// The highlight ranges that fall on `row`, merged and in order.
///
/// A match straddling several lines contributes only its own slice of each:
/// from its start column on its first line, to its end column on its last, and
/// the whole line in between. Nested matches produce overlapping ranges, which
/// merge into one highlight.
fn segments_on_row(matches: &[Match], row: usize, line_len: usize) -> Vec<(usize, usize)> {
    let mut segments: Vec<(usize, usize)> = Vec::new();

    for m in matches {
        if row < m.span.start_row || row > m.span.end_row {
            continue;
        }
        let start = if row == m.span.start_row {
            m.span.start_column
        } else {
            0
        };
        let end = if row == m.span.end_row {
            m.span.end_column.min(line_len)
        } else {
            line_len
        };
        if start < end {
            segments.push((start, end));
        }
    }

    segments.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(segments.len());
    for (start, end) in segments {
        match merged.last_mut() {
            Some((_, previous_end)) if start <= *previous_end => {
                *previous_end = (*previous_end).max(end);
            }
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Render `line` with each segment highlighted.
///
/// Columns are byte offsets. If any offset lands off a char boundary, fall
/// back to the raw line rather than panicking.
fn render_segments(painter: &Painter, line: &str, segments: &[(usize, usize)]) -> String {
    if segments.is_empty() {
        return line.to_string();
    }

    let mut rendered = String::with_capacity(line.len());
    let mut cursor = 0;
    for &(start, end) in segments {
        let (Some(before), Some(hit)) = (line.get(cursor..start), line.get(start..end)) else {
            return line.to_string();
        };
        rendered.push_str(before);
        rendered.push_str(&painter.matched(hit));
        cursor = end;
    }
    let Some(rest) = line.get(cursor..) else {
        return line.to_string();
    };
    rendered.push_str(rest);
    rendered
}

/// One match, as emitted by `--json`.
#[derive(Debug, Serialize)]
pub struct JsonMatch<'a> {
    pub file: &'a Path,
    pub language: &'a str,
    pub span: &'a Span,
    pub text: &'a str,
    pub bindings: Vec<JsonBinding<'a>>,
}

#[derive(Debug, Serialize)]
pub struct JsonBinding<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub span: &'a Span,
    pub text: &'a str,
}

impl<'a> JsonMatch<'a> {
    pub fn new(path: &'a Path, language: Language, source: &'a str, m: &'a Match) -> JsonMatch<'a> {
        JsonMatch {
            file: path,
            language: language.name(),
            span: &m.span,
            text: m.text(source),
            bindings: m
                .bindings
                .iter()
                .map(|b| JsonBinding {
                    name: &b.name,
                    kind: match b.kind {
                        nodeseek_core::BindingKind::Single => "single",
                        nodeseek_core::BindingKind::Sequence => "sequence",
                    },
                    span: &b.span,
                    text: b.text(source),
                })
                .collect(),
        }
    }
}

/// Print a unified diff between `before` and `after`.
pub fn print_diff(
    out: &mut impl std::io::Write,
    painter: &Painter,
    path: &Path,
    before: &str,
    after: &str,
) -> std::io::Result<()> {
    let diff = similar::TextDiff::from_lines(before, after);
    let display = path.display().to_string();

    writeln!(out, "{}", painter.path(&display))?;

    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        writeln!(out, "{}", painter.dim(&hunk.header().to_string()))?;
        for change in hunk.iter_changes() {
            let value = change.to_string_lossy();
            let line = match change.tag() {
                similar::ChangeTag::Delete => painter.removed(&format!("-{}", value.trim_end())),
                similar::ChangeTag::Insert => painter.added(&format!("+{}", value.trim_end())),
                similar::ChangeTag::Equal => format!(" {}", value.trim_end()),
            };
            writeln!(out, "{line}")?;
        }
    }

    writeln!(out)?;
    Ok(())
}

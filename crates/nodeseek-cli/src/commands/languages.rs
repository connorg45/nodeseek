//! `nodeseek languages` — list what nodeseek can parse.

use crate::exit::ExitCode;
use nodeseek_core::{ALL_LANGUAGES, NodeSeekError};
use std::io::Write;

pub fn run() -> Result<ExitCode, NodeSeekError> {
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());

    let width = ALL_LANGUAGES
        .iter()
        .map(|lang| lang.name().len())
        .max()
        .unwrap_or(10);

    for language in ALL_LANGUAGES {
        let extensions: Vec<String> = language
            .extensions()
            .iter()
            .map(|ext| format!(".{ext}"))
            .collect();
        writeln!(
            out,
            "{:<width$}  {}",
            language.name(),
            extensions.join(" "),
            width = width
        )
        .ok();
    }

    out.flush().ok();
    Ok(ExitCode::Success)
}

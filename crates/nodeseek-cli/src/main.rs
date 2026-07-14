//! `nodeseek` — structural code search and rewrite.
//!
//! This binary walks files, formats output, and picks exit codes. It does not
//! know how matching works; that lives entirely in `nodeseek-core`.

mod cli;
mod commands;
mod exit;
mod output;
mod walk;

use clap::{CommandFactory, Parser};
use cli::{Cli, Command};
use exit::ExitCode;
use std::io::Write;

fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Command::Search(args) => commands::search::run(args),
        Command::Rewrite(args) => commands::rewrite::run(args),
        Command::Scan(args) => commands::scan::run(args),
        Command::Parse(args) => commands::parse::run(args),
        Command::Languages => commands::languages::run(),
        Command::Completions(args) => {
            clap_complete::generate(
                args.shell,
                &mut Cli::command(),
                "nodeseek",
                &mut std::io::stdout(),
            );
            Ok(ExitCode::Success)
        }
    };

    let code = match result {
        Ok(code) => code,
        Err(error) => {
            // Errors go to stderr so that `--json` output stays a clean stream.
            let mut stderr = std::io::stderr().lock();
            writeln!(stderr, "nodeseek: {error}").ok();

            // Print the chain, which is where the useful detail usually is
            // (which glob, which rule file, which io error).
            let mut source = std::error::Error::source(&error);
            while let Some(cause) = source {
                writeln!(stderr, "  caused by: {cause}").ok();
                source = cause.source();
            }
            ExitCode::Usage
        }
    };

    std::process::exit(code.code());
}

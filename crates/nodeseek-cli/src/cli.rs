//! Command-line surface.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "nodeseek",
    version,
    about = "Structural code search and rewrite, powered by tree-sitter.",
    long_about = "nodeseek searches and rewrites code by syntax structure rather than text.\n\
                  Patterns are written as code with metavariables: `$X` matches one node,\n\
                  `$$$ARGS` matches a run of siblings, and `$_` matches without binding."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Search for a structural pattern.
    Search(SearchArgs),
    /// Rewrite code matching a pattern (dry-run by default).
    Rewrite(RewriteArgs),
    /// Run YAML-defined rules over a codebase.
    Scan(ScanArgs),
    /// Dump a file's syntax tree, to help write patterns.
    Parse(ParseArgs),
    /// List supported languages and their file extensions.
    Languages,
    /// Generate shell completions (bash, zsh, fish, elvish, powershell).
    Completions(CompletionsArgs),
}

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// The shell to generate completions for.
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// The pattern to search for, e.g. '$X.unwrap()'.
    #[arg(short, long)]
    pub pattern: String,

    /// Restrict to one language. Inferred from file extensions when omitted.
    #[arg(short, long)]
    pub lang: Option<String>,

    /// Files or directories to search. Defaults to the current directory.
    pub paths: Vec<PathBuf>,

    /// Emit one JSON object per match.
    #[arg(long)]
    pub json: bool,

    /// Show N lines of context around each match.
    #[arg(short = 'C', long, default_value_t = 0, value_name = "N")]
    pub context: usize,

    /// Print files scanned, parse failures, matches, and elapsed time.
    #[arg(long)]
    pub stats: bool,

    #[command(flatten)]
    pub walk: WalkArgs,
}

#[derive(Debug, Args)]
pub struct RewriteArgs {
    /// The pattern to match.
    #[arg(short, long)]
    pub pattern: String,

    /// The replacement template. May reference the pattern's metavariables.
    #[arg(short, long)]
    pub replacement: String,

    /// Restrict to one language. Inferred from file extensions when omitted.
    #[arg(short, long)]
    pub lang: Option<String>,

    /// Files or directories to rewrite. Defaults to the current directory.
    pub paths: Vec<PathBuf>,

    /// Apply the edits to disk.
    #[arg(long, conflicts_with = "dry_run")]
    pub write: bool,

    /// Print a diff without touching any file. This is the default.
    #[arg(long)]
    pub dry_run: bool,

    /// Print a summary of files changed and edits applied.
    #[arg(long)]
    pub stats: bool,

    #[command(flatten)]
    pub walk: WalkArgs,
}

#[derive(Debug, Args)]
pub struct ScanArgs {
    /// A rule file, or a directory of `.yml`/`.yaml` rule files.
    #[arg(short, long, value_name = "PATH")]
    pub rules: PathBuf,

    /// Files or directories to scan. Defaults to the current directory.
    pub paths: Vec<PathBuf>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = ScanFormat::Text)]
    pub format: ScanFormat,

    /// Turn rules' `fix` templates into edits, shown as unified diffs.
    #[arg(long)]
    pub fix: bool,

    /// With --fix, write the fixes to disk instead of printing diffs.
    #[arg(long, requires = "fix")]
    pub write: bool,

    /// Print files scanned, parse failures, findings, and elapsed time.
    #[arg(long)]
    pub stats: bool,

    #[command(flatten)]
    pub walk: WalkArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ScanFormat {
    /// Human-readable, one finding per line.
    Text,
    /// One JSON object per finding.
    Json,
    /// GitHub Actions workflow annotations.
    Github,
}

#[derive(Debug, Args)]
pub struct ParseArgs {
    /// The file to parse.
    pub file: PathBuf,

    /// Emit the tree as JSON instead of an indented s-expression.
    #[arg(long)]
    pub json: bool,

    /// Override the language inferred from the file extension.
    #[arg(short, long)]
    pub lang: Option<String>,
}

/// Options shared by every command that walks the filesystem.
#[derive(Debug, Args)]
pub struct WalkArgs {
    /// Do not respect .gitignore and friends.
    #[arg(long)]
    pub no_ignore: bool,

    /// Include hidden files and directories.
    #[arg(long)]
    pub hidden: bool,

    /// Threads to use. Defaults to the number of available cores.
    #[arg(short = 'j', long, value_name = "N")]
    pub threads: Option<usize>,

    /// When to colorize output.
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    /// Colorize when stdout is a terminal and NO_COLOR is unset.
    Auto,
    Always,
    Never,
}

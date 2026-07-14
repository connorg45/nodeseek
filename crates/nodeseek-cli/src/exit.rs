//! Exit codes.
//!
//! Two conventions meet here, deliberately:
//!
//! * `search` follows grep and ripgrep — 0 means "found something", 1 means "a
//!   clean run that found nothing" — so that `nodeseek search ... && ...` composes
//!   in a shell.
//! * `scan` follows linters — 0 means "nothing to report", 1 means "findings at
//!   error severity" — so that CI fails on violations.
//!
//! Both reserve 2 for a usage or parse error, which is the distinction that
//! matters most in a pipeline: "no results" must never look like "your pattern
//! was broken". Documented in docs/OPERATIONS.md.

/// The process exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    /// `search`: matches found. `scan`: no error-severity findings.
    Success,
    /// `search`: no matches. Not used by other commands.
    NoMatches,
    /// `scan`: findings at error severity.
    Findings,
    /// A bad pattern, an unreadable rule file, an unknown language.
    Usage,
}

impl ExitCode {
    pub fn code(self) -> i32 {
        match self {
            ExitCode::Success => 0,
            ExitCode::NoMatches | ExitCode::Findings => 1,
            ExitCode::Usage => 2,
        }
    }
}

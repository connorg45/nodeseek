# Contributing

Thanks for taking a look. This document covers the two things people most often
want to do — add a language, add a rule — and the bar a change has to clear.

## Getting set up

```sh
git clone https://github.com/connorg45/nodeseek
cd nodeseek
make check     # fmt, clippy, tests, release build, and nodeseek linting itself
```

`make check` runs exactly what CI runs. If it passes locally, CI will pass.

## The bar

- **`cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings`
  must be clean.** No exceptions, no `#[allow]` without a comment explaining why.
- **No `unwrap()` or `expect()` in library code paths reachable from user input.**
  nodeseek ships a rule that flags `.unwrap()`; the engine had better not be full of
  them. `nodeseek scan -r rules/ crates/` must report zero findings — CI enforces
  this. Tests are exempt.
- **New behaviour needs a test.** New *limitations* need a test too — see
  `calls_inside_macro_invocations_are_not_matched` and
  `ellipsis_cannot_stand_where_an_identifier_is_ungrammatical`. A limitation
  that is pinned by a test is a documented tradeoff; one that is not is a bug
  waiting to be rediscovered.
- **Keep the crate boundary.** `nodeseek-core` must not learn about terminals,
  colors, file walking, or exit codes. If you find yourself wanting to print
  something from the engine, return it instead.

## Where things live

| I want to change… | Look in |
|---|---|
| how patterns are parsed | `crates/nodeseek-core/src/pattern.rs` |
| how matching works | `crates/nodeseek-core/src/matcher.rs` |
| how rewrites are applied | `crates/nodeseek-core/src/rewrite.rs` |
| the rule schema | `crates/nodeseek-core/src/rules.rs` |
| languages and their wrappers | `crates/nodeseek-core/src/lang.rs` |
| CLI flags and output | `crates/nodeseek-cli/src/` |

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains why each of these is shaped
the way it is, including the mistakes that shaped them.

## Adding a language

Most of the work is in `crates/nodeseek-core/src/lang.rs`.

1. **Add the grammar crate** to the workspace `Cargo.toml` and to
   `crates/nodeseek-core/Cargo.toml`. It must depend on `tree-sitter-language ^0.1` —
   that is what keeps it ABI-compatible with tree-sitter core. If it depends on
   tree-sitter core directly, it is too old to use.
2. **Add a `Language` variant** and fill in `name()`, `extensions()`,
   `ts_language()`, and `comment_kinds()`.
3. **Add `expression_statement_kinds()`** — the node kind your grammar wraps a
   bare expression in when it appears as a statement. Get this wrong and
   `foo($$$A)` will only match calls that are whole statements.
4. **Write the wrapper contexts.** This is the part that takes thought. Order them
   from most general to most specific, and read
   [the wrapper-selection rules](docs/ARCHITECTURE.md#selecting-a-wrapper-is-not-the-first-one-that-parses)
   first — "the first context that parses" is *not* the rule, and the reasons why
   are instructive.
5. **Add a fixture** under `tests/fixtures/<lang>/` and corpus tests in
   `crates/nodeseek-core/tests/corpus.rs` asserting exact match counts and line
   numbers.
6. **Add the language to the cross-language tests** in `matcher.rs` and
   `rewrite.rs`, and to `snapshots.rs`.

`nodeseek parse <file>` is the tool for step 3 and 4: it prints the tree, and node
kinds are the vocabulary the matcher speaks.

### A warning from experience

When you add wrappers, check that a pattern cannot parse *cleanly but wrongly*.
In JavaScript, `catch (e) {…}` parses happily inside a class body — as a method
named `catch`. In Java it looks exactly like a constructor. Both produced a
plausible tree and the wrong answer. The single-root and full-span checks in
`Pattern::compile` exist because of this; make sure your new language's wrappers
survive them.

## Adding a rule

Rules are YAML, under `rules/`. See
[docs/PATTERNS.md](docs/PATTERNS.md#patterns-in-rule-files) for the schema.

```yaml
id: some-unique-id
language: rust
pattern: $EXPR.unwrap()
message: "what is wrong and what to do instead"
severity: error          # error fails CI; warning and info do not
fix: '$EXPR.expect("why")'   # optional; every $NAME must be bound by the pattern
exclude_paths:           # optional globs
  - "**/tests/**"
```

Two things to know:

- **YAML will bite you.** An unquoted scalar containing `: ` is a mapping, not a
  string. Use a block scalar (`|`) or single quotes.
- **Rules are validated when they load**, not when they run. A broken pattern or a
  `fix` referencing an unbound metavariable exits 2 immediately. That is
  deliberate: it fails fast rather than silently substituting an empty string
  across someone's codebase.

Be honest in the `message`, and honest in the `note` about what the rule *cannot*
see. nodeseek is syntactic: `rust-no-unwrap` cannot tell `Result::unwrap` from a
method you wrote called `unwrap`, and `exclude_paths` cannot see an inline
`#[cfg(test)] mod tests`. Rules are heuristics; say so.

## Benchmarks

```sh
make bench          # criterion micro-benchmarks
make bench-corpus   # against a pinned ripgrep clone
```

If you change the matcher, run both, and put real numbers in the PR. If a number
in `docs/BENCHMARKS.md` changes, update it — the numbers there are measured, and
they should stay that way.

## Commits and PRs

Explain *why*, not *what* — the diff already says what. If you fixed something
subtle, say what the failure mode was; that is the part a future reader needs.

# NodeSeek

[![CI](https://github.com/connorg45/nodeseek/actions/workflows/ci.yml/badge.svg)](https://github.com/connorg45/nodeseek/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)

**NodeSeek** is a structural code search and rewrite tool: a Rust CLI, built on
tree-sitter, that searches code by **syntax** rather than by text. A pattern like
`foo($$$ARGS).unwrap()` matches every `.unwrap()` on the result of a `foo(...)`
call — across eight languages, regardless of how the call is formatted, how many
arguments it takes, or whether someone wedged a comment into the middle of it.
Where a regex sees characters, NodeSeek sees an abstract syntax tree. The interesting
problems it solves are the ones that follow from that: compiling code fragments
that are not valid files into matchable pattern trees, metavariable binding with
structural consistency, sequence alignment with backtracking, integrating seven
independently-versioned grammars, byte-accurate rewriting that never corrupts a
file, and doing all of it in parallel across a repository.

## Why

Every codebase accumulates questions that regex cannot answer honestly. *"Find
every `.unwrap()`"* as a text search also finds the ones in comments, doc
examples, and `checked_unwrap`. *"Replace `f(a, b)` with `g(a, b)`"* as a regex
breaks the moment an argument contains a comma of its own. Tools like ast-grep
and Semgrep solve this by matching syntax trees instead of text — and this
project exists to understand *how*, by building the whole pipeline from scratch:
what it actually takes to turn `foo($$$ARGS)` into something a parser accepts,
match it against real code, and splice edits back without corrupting a byte.
The result is a working tool, but the artifact is the engineering underneath
it — every design decision, failed approach, and measured tradeoff is written
down in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Engineering highlights

- **Structural matching with metavariable consistency.** `$X` binds one node,
  `$$$ARGS` binds a run of siblings, `$_` binds nothing. A repeated `$X` must
  match *structurally equal* nodes — so `$V + $V` matches `foo(1) + foo( 1 /* one */ )`
  but not `x + y`.
- **Sequence alignment with full backtracking.** `$$$` captures are matched
  greedily, longest-split-first, with binding snapshots rolled back on failure —
  so `f(1, $$$MID, 9)` correctly finds `MID = 2, 3` in `f(1, 2, 3, 9)`. Measured
  overhead versus the non-backtracking case: **5–13%**.
- **Context wrapping compiles fragments into pattern trees.** `foo($$$A)` is not a
  valid Rust *file*, and `except:` is not a valid Python *module*. Each language
  carries an ordered list of wrapper contexts, and selection is stricter than
  "first one that parses" — because in JavaScript, `catch (e) {…}` also parses
  cleanly as a *method named `catch`*.
- **Operators are significant.** Child comparison includes anonymous nodes, so
  `$X + $Y` does not match `a - b` — a bug that only comparing *named* children
  would have shipped silently.
- **Byte-accurate reverse-order edit application.** Edits carry offsets into the
  original source and are applied back-to-front, so earlier offsets stay valid.
  Overlapping matches (`f(f(1))`) resolve deterministically to the outermost, and
  the skipped count is reported rather than swallowed.
- **Eight languages from seven grammars**, on tree-sitter 0.26 — Rust, Go, Python,
  TypeScript, TSX, JavaScript, Java, C. Core and grammars agree because every one
  of them depends on the `tree-sitter-language` ABI shim rather than on each
  other.
- **Gitignore-aware parallel scanning** via the `ignore` crate and rayon, with a
  tree-sitter parser and compiled pattern per worker thread. **3,161 files/sec,
  51.9 MB/sec** on the corpus below.
- **Parse-once rule evaluation.** The first version of `scan` re-parsed each
  file per rule; profiling an 8-rule pack over the ripgrep corpus showed parsing
  dominating, so the engine grew a `parse_source`/`search_tree` split and scan
  now parses each file exactly once — **0.213 s → 0.080 s, a measured 2.7×**.
- **Auto-fix with the rewrite engine's guarantees.** `nodeseek scan --fix` turns
  rules' `fix` templates into edits — unified diffs by default, `--write` to
  apply — with the same reverse-order application and deterministic overlap
  resolution as `nodeseek rewrite`.
- **126 tests, example-based and metamorphic**, across all eight languages:
  unit, snapshot (`insta`), per-language corpus, and CLI integration
  (`assert_cmd`) — plus a seeded mutator that inserts random comment and blank
  lines and asserts match counts and captures never change, checking the
  *defining property* of structural matching against inputs no hand-written
  example covers.
- **Tests pin the limitations too**: macro-argument opacity and where `$$$` can
  stand are asserted in the suite, so a known tradeoff can't silently become a
  regression — or quietly disappear from the docs.
- **`cargo fmt --check`, `clippy -D warnings`, a two-OS test matrix, and
  Dependabot** in CI. nodeseek also lints itself: `nodeseek scan -r rules/ crates/`
  reports **zero findings**, including from its own `no-unwrap` rule.

## Architecture

```mermaid
flowchart TD
    CLI["nodeseek-cli<br/>clap"] --> Walker["ignore::WalkBuilder<br/>gitignore, binary skip"]
    Walker --> Pool["rayon par_iter + map_init<br/>parser & pattern per thread"]

    subgraph core["nodeseek-core — no terminal, no filesystem"]
        Compile["pattern compiler<br/>metavar encoding → context wrapping"]
        Matcher["matcher<br/>structural compare · bindings · $$$ alignment"]
        Compile --> Matcher
    end

    Pool --> Compile
    Matcher --> Fmt["formatter<br/>text · JSON · context lines"]
    Matcher --> Rw["rewriter<br/>templates · reverse-order edits"]
    Matcher --> Rules["rule engine<br/>YAML · severity · findings"]

    Fmt --> Out["stdout"]
    Rw --> Out
    Rules --> Exit["exit code"]
```

The workspace is two crates, and the boundary is load-bearing. **`nodeseek-core`**
parses, matches, rewrites, and evaluates rules; it has no dependency that knows
what a terminal is. **`nodeseek-cli`** walks the filesystem, formats output, and picks
exit codes; it has no idea how matching works. That separation is what lets the
engine be tested without spawning a process — most of the test suite calls the
library directly.

Within the core, one module carries the weight. Pattern compilation prepares
input for it, rewriting and rule evaluation consume what it produces, and the CLI
merely arranges the results on a screen. **The matcher is the correctness core:
everything else formats, walks, or applies what it reports.**

Full design notes, including the failure cases that shaped context wrapping:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Quickstart

```sh
git clone https://github.com/connorg45/nodeseek
cd nodeseek
cargo install --path crates/nodeseek-cli   # or: make build
```

Every command below works as written, against this repository's own fixtures.

```sh
# Find every .unwrap() — including the one split across five lines with a
# comment in the middle of it.
nodeseek search -p '$X.unwrap()' tests/fixtures/rust

# Rewrite them. Dry-run by default: this prints a diff and touches nothing.
nodeseek rewrite -p '$X.unwrap()' -r '$X.expect("checked")' tests/fixtures/rust

# Any arity of argument list, in any language. $$$ARGS captures all of them.
nodeseek search -p 'fmt.Println($$$ARGS)' tests/fixtures/go
nodeseek search -p 'console.log($$$ARGS)' tests/fixtures/javascript

# Run the shipped lint rules. Exits 1 because the Python fixture has bare excepts.
nodeseek scan -r rules/ tests/fixtures

# Rules with `fix` templates can repair what they flag: diff first, then apply.
nodeseek scan -r rules/ tests/fixtures/go --fix
nodeseek scan -r rules/ tests/fixtures/go --fix --write

# nodeseek lints itself clean, including its own no-unwrap rule.
nodeseek scan -r rules/ crates/

# Stuck on a pattern? Look at the tree the matcher sees.
nodeseek parse tests/fixtures/rust/service.rs | head -20
```

What the first command prints — note the third match: five lines, a trailing
comma, and a comment in the middle, matched by the same nine-character pattern:

```text
tests/fixtures/rust/service.rs
19:        let raw = fetch(key).unwrap();
20:        let parsed = parse(&raw).unwrap();
29:        let raw = fetch(
30:            // even with a comment wedged in
31:            key,
32:        )
33:        .unwrap();
```

## Pattern language

| Syntax | Matches | Binds | Consistent |
|---|---|---|---|
| `$NAME` | exactly one AST node | yes | yes — repeats must be structurally equal |
| `$$$NAME` | zero or more consecutive siblings | yes | yes |
| `$_` / `$$$_` | the same, anonymously | no | no — two `$_` are independent |

```sh
# Rust: every unwrap, whatever the receiver.
nodeseek search -p '$X.unwrap()' -l rust .

# Python: a bare except, but not `except OSError as err`.
nodeseek search -p 'except:
    $$$BODY' -l python .

# TSX: a JSX element with any children. (.tsx and .ts are different grammars.)
nodeseek search -p '<div className="panel">{$$$KIDS}</div>' -l tsx .
```

A `$` not followed by an identifier is literal, so `"$100"` and shell `${HOME}`
inside strings pass through untouched. Full reference, per language:
[docs/PATTERNS.md](docs/PATTERNS.md).

## Benchmarks

Measured on an **Apple M4 (10 cores), 16 GB, macOS 26.5.1, rustc 1.95.0
`--release`**, against a pinned shallow clone of **ripgrep 14.1.1** (98 Rust
files, 1.61 MB), best of 10 runs. Reproduce with `./scripts/bench_corpus.sh`.

| | |
|---|---|
| Wall time, `$X.unwrap()` over the corpus | **0.031 s** |
| Throughput | **3,161 files/sec** · **51.9 MB/sec** |
| Structural matches found | 983 |
| Single-file matching (single-threaded) | **9.6 MiB/s**, linear in file size |
| Pattern compilation | **1.8–36 µs**, once per language per thread |
| `$$$` backtracking overhead | **5–13%** over the greedy case |

For context — **not as a win** — `grep -rn -F 'unwrap()'` over the same corpus
takes **0.011 s**, about **2.8× faster**. That is the expected result: grep scans
bytes for an 8-character literal, while nodeseek parses 1.61 MB into syntax trees and
walks them. It also answers a *different question*, and the counts prove it: grep
reports 1,070 hits to nodeseek's 983, because grep matches text in comments and
strings and counts lines rather than occurrences — while nodeseek deliberately finds
fewer, since tree-sitter treats Rust macro arguments as opaque token trees (see
below). These are development-machine measurements on one corpus with one
pattern, not universal capacity claims; throughput depends heavily on the pattern,
the code, and the hardware. Methodology and the full micro-benchmark table:
[docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Correctness model and current tradeoffs

nodeseek is a syntactic tool. It is honest about what that costs:

- **Macro bodies are opaque.** tree-sitter parses the arguments of a Rust macro
  invocation as a token tree, not as expressions — so `$X.unwrap()` does **not**
  match the `.unwrap()` inside `assert_eq!(foo().unwrap(), 1)`. This accounts for
  most of the nodeseek-vs-grep count gap above, and is pinned by a test.
- **Matching is per-file and type-blind.** No cross-file analysis, no name
  resolution, no type information. `$X.unwrap()` matches *any* method named
  `unwrap` on anything — it cannot distinguish `Result::unwrap` from one of your
  own. Rules like `rust-no-unwrap` are therefore heuristics, not proofs.
- **`exclude_paths` is a path filter, not a semantic one.** It is how "flag
  `.unwrap()` outside tests" is expressed, and it will not see an inline
  `#[cfg(test)] mod tests` block inside a source file.
- **`$$$` is syntactic.** It matches a run of sibling nodes — not "the arguments"
  in any semantic sense — and it can only stand where a bare identifier is
  grammatical. `impl $T { $$$ITEMS }` does not compile, because an identifier is
  not a valid Rust *item*; Java and C need `$$$BODY;` for the same reason.
- **Rewriting splices source; it does not reformat.** Replacing a match that
  spanned several lines yields a single-line replacement. Idempotence holds when
  the output no longer matches the pattern (the normal case), but a rule whose
  replacement still matches its own pattern will keep matching. Run your formatter
  afterwards.
- **Unparseable files are matched, not skipped.** tree-sitter recovers around
  syntax errors and nodeseek matches whatever parsed. `--stats` reports how many files
  were only partially understood, rather than pretending they were fine.

## Repository map

| Path | Contents |
|---|---|
| `crates/nodeseek-core/src/pattern.rs` | Metavariable encoding, context wrapping, pattern-root selection |
| `crates/nodeseek-core/src/matcher.rs` | The correctness core: structural comparison, bindings, `$$$` alignment |
| `crates/nodeseek-core/src/rewrite.rs` | Replacement templates, overlap resolution, reverse-order edit application |
| `crates/nodeseek-core/src/rules.rs` | YAML rule loading, eager validation, findings |
| `crates/nodeseek-core/src/lang.rs` | The eight languages: grammars, extensions, wrapper contexts |
| `crates/nodeseek-cli/src/commands/` | `search`, `rewrite`, `scan`, `parse`, `languages` |
| `crates/nodeseek-cli/src/walk.rs` | Gitignore-aware parallel walking, binary detection |
| `crates/nodeseek-core/tests/metamorphic.rs` | Seeded-random formatting-invariance tests |
| `crates/nodeseek-core/benches/engine.rs` | Criterion micro-benchmarks |
| `rules/` | Example lint rules: Rust unwrap, Python bare except, Go `fmt.Println` |
| `tests/fixtures/` | Per-language fixture code used by the corpus tests and the Quickstart |
| `scripts/bench_corpus.sh` | Reproducible corpus benchmark against a pinned ripgrep clone |

## Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — design, the crate boundary, and the four hard parts
- [docs/PATTERNS.md](docs/PATTERNS.md) — the pattern language, with examples in every supported language
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md) — methodology and full measured results
- [docs/OPERATIONS.md](docs/OPERATIONS.md) — exit codes, JSON schemas, CI recipes
- [CONTRIBUTING.md](CONTRIBUTING.md) — how to add a language or a rule
- [SECURITY.md](SECURITY.md) — reporting a vulnerability

Licensed under the MIT License.

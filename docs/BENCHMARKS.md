# Benchmarks

Every number on this page was measured on the machine described below by running
the commands shown. Nothing here is extrapolated, rounded up, or copied from
another project. Re-running the same commands on different hardware, against a
different corpus, with a different pattern will produce different numbers — see
[What these numbers are not](#what-these-numbers-are-not).

## Machine

| | |
|---|---|
| CPU | Apple M4 (10 cores: 4 performance, 6 efficiency) |
| Memory | 16 GB |
| OS | macOS 26.5.1 |
| Toolchain | rustc 1.95.0, `--release` (opt-level 3, thin LTO, 1 codegen unit) |

## Corpus benchmark

```sh
./scripts/bench_corpus.sh
```

The script shallow-clones **ripgrep at tag 14.1.1** — a real, mid-size Rust
codebase — into `target/bench-corpus/`, warms the page cache, and takes the best
of 10 runs. If the network is unavailable it generates a deterministic synthetic
corpus instead and says so in its output.

**Corpus:** 98 Rust files, 1.61 MB
**Pattern:** `$X.unwrap()`

| Measurement | Result |
|---|---|
| Wall time (best of 10) | **0.031 s** |
| In-engine time (walk + parse + match) | 0.030 s |
| Throughput | **3,161 files/sec** |
| Throughput | **51.93 MB/sec** |
| Structural matches found | 983 |

Wall time and in-engine time agree to within a millisecond, so process startup
and terminal I/O are not hiding in these figures: essentially all of it is
walking, parsing, and matching.

### The `grep` comparison, and why it is not a win

The script also times a textual approximation of the same query:

| Tool | Time | Hits |
|---|---|---|
| `nodeseek search -p '$X.unwrap()'` | 0.031 s | 983 structural matches |
| `grep -rn -F 'unwrap()'` | 0.011 s | 1,070 textual hits |

**grep is ~2.8× faster, and that is the expected result.** grep is doing strictly
less work: it scans bytes for a 8-character literal. nodeseek parses all 1.61 MB into
syntax trees and walks them. The comparison is here for *context* — what does it
cost to understand the code rather than skim it — not to stage a fight nodeseek was
always going to lose on its own terms.

The two counts do not agree, and neither number is "wrong":

- **grep counts lines, nodeseek counts occurrences.** A line with two `.unwrap()`
  calls is one grep hit and two nodeseek matches.
- **grep matches text anywhere** — inside comments, inside string literals,
  inside an identifier like `checked_unwrap()`. nodeseek knows the difference.
- **nodeseek deliberately finds fewer here.** tree-sitter parses the arguments of a
  Rust macro invocation as an opaque token tree, so a `.unwrap()` inside
  `assert_eq!(…)` or `println!(…)` is invisible to structural matching. 76 of the
  ~87-hit gap are macro lines. This is a real limitation, pinned by a test
  (`calls_inside_macro_invocations_are_not_matched`) and documented in the
  [README](../README.md#correctness-model-and-current-tradeoffs).

## Micro-benchmarks

```sh
cargo bench -p nodeseek-core
```

Criterion, reporting the median of its sample estimates.

### Pattern compilation

Paid once per language, per thread. The spread is entirely explained by context
wrapping: a pattern that parses as a whole file on the first try is cheap, and
one that has to fail a few wrappers first pays for tree-sitter's error recovery
on each failure.

| Pattern | Language | Time | Wrappers tried |
|---|---|---|---|
| `$X!` | TypeScript | **1.81 µs** | 1 (raw parses) |
| `fn $NAME() { $$$BODY }` | Rust | **2.62 µs** | 1 (raw parses) |
| `fmt.Println($$$ARGS)` | Go | **4.62 µs** | 2 |
| `except:\n    $$$BODY` | Python | **23.5 µs** | 3 (raw, function, then `try`) |
| `$X.unwrap()` | Rust | **36.2 µs** | 2 (raw fails, function body works) |
| `fetch($$$ARGS)` | Rust | **36.5 µs** | 2 |

Even the worst case is ~36 µs, paid once per thread — against a corpus run of
31,000 µs it does not register.

### Single-file matching

Matching is **linear in file size**: throughput holds steady across two orders of
magnitude.

| File | Time | Throughput |
|---|---|---|
| 434 B (1 function) | 42.6 µs | 9.72 MiB/s |
| 4.05 KB (10 functions) | 409 µs | 9.45 MiB/s |
| 40.9 KB (100 functions) | 4.04 ms | 9.65 MiB/s |

That ~9.6 MiB/s is **single-threaded**. The corpus figure of 51.93 MB/sec is this
same engine spread across the machine's cores by rayon, which is roughly the
5–6× you would expect from 4 performance cores plus change.

### Sequence matching (`$$$`)

The `$$$` backtracker, isolated. `greedy` is a leading ellipsis (`f($$$ARGS)`),
which succeeds on its first split. `backtrack` puts a fixed element after the
ellipsis (`f(0, $$$MID, 31)`), forcing the matcher to try successive split points.

| Arity | Greedy | Backtracking | Overhead |
|---|---|---|---|
| 2 args | 5.87 µs | 6.37 µs | +8.5% |
| 8 args | 11.8 µs | 13.3 µs | +12.8% |
| 32 args | 34.7 µs | 36.5 µs | +5.2% |

Backtracking costs almost nothing in practice. The worst case is quadratic in the
number of siblings, but real argument lists are short, and the fixed elements
around an ellipsis prune the search immediately.

### Rewriting

| Benchmark | Time | Throughput |
|---|---|---|
| `$X.unwrap()` → `$X.expect("checked")` over 50 functions (~20 KB) | 2.04 ms | 9.55 MiB/s |

Rewriting costs essentially the same as searching. Rendering templates and
applying edits in reverse is negligible next to parsing.

## Rule scanning: the parse-once refactor

The first version of `nodeseek scan` called each rule's check independently, and
each check parsed the file — so a pack of 8 rules parsed every file 8 times.
Profiling made the waste visible, the engine API was split into `parse_source`
(once per file) + `search_tree` (once per rule), and the same workload was
re-measured:

```sh
# 8 structurally distinct Rust rules over the ripgrep corpus (98 files, 1.61 MB)
nodeseek scan -r <8-rule pack> target/bench-corpus/ripgrep --stats
```

| Version | Time (best of 3) | Findings |
|---|---|---|
| parse per rule (before) | 0.213 s | 3,516 |
| parse once per file (after) | **0.080 s** | 3,516 |

**2.7× faster, identical findings.** The gap is pure redundant parsing, and it
widens linearly with rule count: at 1 rule per language the two versions are
equivalent, at 50 rules the old design would be re-parsing every file 50 times.

## What these numbers are not

These are **development-machine measurements**, not capacity claims.

- One machine, one OS, one corpus, one pattern. An M4 laptop with a warm page
  cache is a friendly environment.
- Throughput depends heavily on the pattern. A pattern whose root node kind is
  rare (`$X.unwrap()` roots at `call_expression`) lets the matcher reject most of
  the tree on a cheap kind check. A pattern rooted at a bare metavariable (`$X`)
  has no kind to filter on and must try every named node — much slower.
- It depends on the corpus. Deeply nested code, very large files, or files that
  fail to parse (tree-sitter's error recovery is not cheap) all move the number.
- The corpus is 1.61 MB. That is a real codebase, but it is not a monorepo, and
  nothing here should be read as a claim about how nodeseek behaves on one.

Run `./scripts/bench_corpus.sh` and `cargo bench -p nodeseek-core` on your own
hardware and against your own code. That is the only number that matters to you.

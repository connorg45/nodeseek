# Architecture

NodeSeek searches and rewrites code by syntax structure. This document explains how,
and — more usefully — why each piece is shaped the way it is, including the parts
that are compromises.

## The crate boundary

Two crates, and the split is load-bearing:

| Crate | Owns | Knows nothing about |
|---|---|---|
| **`nodeseek-core`** | parsing, pattern compilation, matching, rewriting, rules | terminals, colors, file walking, exit codes, `clap` |
| **`nodeseek-cli`** | walking, formatting, diffing, exit codes | how matching works |

`nodeseek-core` operates on `&str` and syntax trees. It has no dependency that knows
what a terminal is. That is what lets the engine be tested without spawning a
process — the 60 unit tests, 14 corpus tests, and 12 snapshot tests all call the
library directly — and it is why `nodeseek search` and a future consumer of the
library cannot drift apart in behaviour.

**The matcher is the correctness core. Everything else walks, formats, or applies
what it reports.**

## Data flow

```
CLI args ──▶ ignore::WalkBuilder ──▶ [paths]
                                        │
                              rayon par_iter + map_init
                                        │
                    ┌───────────────────┴───────────────────┐
                    │        per worker thread              │
                    │  Parser + Pattern (compiled per lang) │
                    └───────────────────┬───────────────────┘
                                        │
                              nodeseek_core::search
                                        │
                    ┌───────────────────┼───────────────────┐
                    ▼                   ▼                   ▼
              formatter            rewriter            rule engine
           (text/JSON/diff)   (edits, reverse-apply)  (findings, severity)
```

Every worker thread builds its own `tree_sitter::Parser` and compiles its own
`Pattern`. Sharing them would mean synchronising a tree-sitter tree across
threads for no benefit: compiling a pattern costs 2–36 µs (see
[BENCHMARKS.md](BENCHMARKS.md)), which is invisible next to the parsing work.

## The four hard parts

### 1. Metavariable preprocessing

`$X` and `$$$ARGS` are not valid syntax in any of the eight supported languages.
A tree-sitter grammar would reject them before matching ever got a chance to run.

So sigils are rewritten into ordinary identifiers *before* parsing:

| Written | Becomes | Meaning |
|---|---|---|
| `$X` | `__NODESEEK_M_X__` | one node |
| `$$$ARGS` | `__NODESEEK_E_ARGS__` | zero or more siblings |
| `$_` | `__NODESEEK_M_ANON0__` | one node, unbound |
| `$$$_` | `__NODESEEK_E_ANON1__` | any siblings, unbound |

Underscores and ASCII alphanumerics lex as an identifier in all eight languages,
so the encoded form survives every tokenizer and lands in the tree as a plain
identifier leaf. The matcher recognises those leaves by looking their text up in
a map the `Pattern` carries.

Anonymous metavariables get a **unique** encoding per occurrence (`ANON0`,
`ANON1`, …). That is what makes `$_ + $_` match `x + y` while `$V + $V` does not:
distinct names cannot collide, so no consistency requirement is imposed.

A `$` not followed by an identifier character is left alone, so shell variables
inside string literals and Go struct tags pass through untouched.

**Tradeoff:** a pattern that genuinely contains the identifier `__NODESEEK_M_X__`
would be misread. This is accepted; the alternative is a sigil that no grammar
can lex.

### 2. Context wrapping

Patterns are fragments, not files. `foo($$$ARGS)` is not a valid Rust *file*, and
`except:` is not a valid Python *module*. Parsing them raw produces an ERROR node
and nothing to match against.

So each language carries an **ordered list of wrapper contexts**. The pattern is
embedded in each in turn, and the first parse that satisfies the selection rules
wins. For Rust:

1. raw
2. `fn __nodeseek_wrap__() { <P> }` — statement position
3. `fn __nodeseek_wrap__() { let __nodeseek_expr__ = <P>; }` — expression position
4. `impl __NodeSeekWrap__ { <P> }` — associated items
5. `fn __nodeseek_wrap__() { match __nodeseek_scrutinee__ { <P> } }` — match arms

Python's wrapper list ends with a `try:` context, because an `except_clause` is
only grammatical hanging off a `try`. JavaScript's and Java's do the same for
`catch`.

Python's statement wrapper is `Indented` rather than `Fixed`: it re-indents every
line of the snippet, because in Python a statement's column *is* syntax.

> **Why re-indenting is safe.** The compiled `Pattern` owns the *wrapped* source
> alongside its tree, and matching only ever needs node kinds and leaf text —
> never byte offsets back into the string the user typed. So a wrapper is free to
> rewrite the snippet as it embeds it. This is the single simplification that
> makes context wrapping tractable.

#### Selecting a wrapper is not "the first one that parses"

That rule is too weak, and getting it wrong is silent rather than loud. Two
concrete failures found while building this:

- In JavaScript, `catch (e) { … }` parses perfectly inside a class body — as a
  **method named `catch`**. The class-body wrapper "succeeded" and produced a
  `method_definition`. Java has the identical trap: `catch (T e) { … }` is shaped
  exactly like a **constructor** named `catch`.
- `let __nodeseek_expr__ = foo(); bar();;` is valid Rust. So for the pattern
  `foo(); bar();`, the expression wrapper parsed cleanly — while quietly
  swallowing half the pattern, leaving `bar();` as the only contained root.

Selection therefore applies three rules:

1. The parse must have **no ERROR or MISSING node**.
2. The roots must **span the whole snippet** — begin exactly at its first
   non-whitespace byte and reach its end. This catches the `bar();` case.
3. Prefer the first wrapper yielding **exactly one root**. A pattern almost always
   denotes one syntactic thing; a multi-root parse is accepted only when no
   wrapper produces a single root, which is exactly the statement-sequence case
   (`foo(); bar();`).

Order still matters where two wrappers both produce one valid root: the `try`
wrapper is listed *before* the class-body wrapper in JavaScript and Java for
precisely the `catch` reason above.

#### Pattern roots

The roots are the maximal nodes covering the snippet. If the single root is an
expression-statement and the user did not write a trailing `;`, it is unwrapped —
so `foo($$$A)` matches a call *anywhere*, not only where a call is a whole
statement. Writing `foo();` keeps the statement.

Roots are selected by where a node **starts**, not by full containment: a Python
`except_clause` legitimately runs past the snippet to swallow the newline
terminating its block, and demanding containment would discard the very node the
pattern is about.

### 3. Matching

Recursive structural comparison, pattern node against candidate node, carrying a
bindings map.

**Child lists include anonymous nodes.** This is the non-obvious decision. Using
only *named* children would be tidier, but `binary_expression` has named children
`left` and `right` and an *anonymous* operator — so `$X + $Y` would happily match
`a - b`. Comparing all children (minus comments and extras) keeps operators,
commas, and parentheses significant. It also makes `$$$` fall out naturally: the
ellipsis absorbs `1`, `,`, `2` from an argument list, and the captured span is
the original source `1, 2` — separators and spacing already correct for splicing
back into a replacement.

**Comments and extras are filtered from every child list**, which is what makes
matching indifferent to them. A call split across five lines with a comment in the
middle compares equal to the same call written inline.

**Metavariable consistency** is structural, not textual: a repeated `$X` requires
its two bindings to have equal kinds and equal leaf text, recursively. So `$V + $V`
matches `foo(1) + foo( 1 /* one */ )`, because neither whitespace nor comments
survive into the comparison.

**Statement-position metavariables get unwrapped.** Only Rust puts a bare
`$$$BODY` directly into a block (as a tail expression). JavaScript, Python, Go,
Java, and C all wrap it in an `expression_statement`, which hides the ellipsis
from sequence matching — `if ($C) { $$$BODY }` silently captured nothing in five
of eight languages until the pattern's child list learned to peel that shell off.
Java and C additionally require the terminator (`$$$BODY;`), because their
grammars reject a bare identifier as a statement.

**Search strategy.** The pattern's root node kind is precomputed, and a candidate
whose kind differs is rejected without recursing — which is most of the tree. Only
when the pattern root is itself a metavariable (`$X`) does this fall back to
trying every named node, and that is correspondingly slow.

**Sequence alignment** is recursive greedy-with-backtracking: an ellipsis tries
each split point longest-first, snapshotting bindings and rolling back on failure.
Worst case is quadratic in sibling count; real argument lists are short, and a
fixed element after the ellipsis prunes immediately. Measured overhead versus the
non-backtracking case is 5–13%.

### 4. Edit application

Two rules, both about not corrupting a file:

**Edits are applied back-to-front.** Every edit is expressed in byte offsets into
the *original* source. Applying them from the end of the file backward means each
edit's offsets are still valid when its turn comes. Applying forward would
invalidate every offset after the first length change.

**Overlaps are dropped deterministically.** `f($$$A)` matches `f(f(1))` twice —
outer and inner. Rewriting both would corrupt the output. Edits are sorted by
start byte (outermost first on ties), the first of any overlapping group wins, and
the rest are **reported as skipped** rather than silently discarded.

## The rule engine

A rule is a pattern plus a message, in YAML. Rules are validated **eagerly at load
time**: every pattern is compiled, every `fix` template is checked against its
pattern's bindings, and every glob is parsed. A malformed rule is a usage error
(exit 2) before any source file is read, not a surprise partway through a scan.

`exclude_paths` is an addition to the spec'd schema. It is how "flag `.unwrap()`
outside tests" is expressed — and it is honestly a **path** filter, not a semantic
one. It cannot see an inline `#[cfg(test)] mod tests`. That limitation is stated
in the README rather than papered over.

**Files are parsed once, not once per rule.** The first version of `scan` called
each rule's `check(source)`, which parsed internally — so an 8-rule pack parsed
every file 8 times. Measured over the ripgrep corpus, that cost 0.213 s against
0.080 s for the parse-once version: a 2.7× difference, all of it redundant
parsing. The fix split the engine API into `parse_source` (once per file) and
`search_tree` (once per rule), which works because every rule that applies to a
file necessarily shares that file's language. The old per-rule `check` remains
for single-rule callers and now delegates to the pair.

**`scan --fix` reuses the rewrite machinery.** A finding whose rule carries a
`fix` template becomes an `Edit` — the same struct `nodeseek rewrite` produces — and
goes through the same `apply_edits` path: reverse-order application, deterministic
overlap resolution, skipped-edit reporting. There is deliberately no second
edit-application implementation to drift out of sync. Dry-run diffs are the
default; `--write` applies; the exit code still reflects the findings, because
auto-fixing a violation in CI should not hide that it existed.

## Decisions worth naming

**`serde_yaml_ng` instead of `serde_yaml`.** `serde_yaml`'s only release is
`0.9.34+deprecated`; it is archived upstream. `serde_yaml_ng` is a maintained
drop-in. Shipping a deprecated dependency in a repo that also ships a Dependabot
config would be a bad joke.

**Eight languages from seven grammars.** `tree-sitter-typescript` exports two
distinct grammars, TypeScript and TSX, which are not interchangeable — TSX parses
JSX, TypeScript does not. They are separate `Language` variants.

**tree-sitter 0.26 with grammars at 0.23–0.25.** These look mismatched and are
not. Every grammar crate — and tree-sitter core itself — depends only on
`tree-sitter-language ^0.1`, the ABI shim. Cargo unifies that to one crate, so
`LanguageFn` is a single type across the whole graph and the versions are
decoupled by design.

**`search` exits 1 on no matches; `scan` exits 1 on findings.** Two conventions,
deliberately: `search` follows grep so that `nodeseek search … && …` composes, and
`scan` follows linters so CI fails on violations. Both reserve **2** for a usage
or parse error, which is the distinction that actually matters in a pipeline —
"no results" must never be mistakable for "your pattern was broken".

**No `unwrap()` in library code.** nodeseek ships a lint rule that flags `.unwrap()`,
so the engine had better not be full of them. `unwrap`/`expect` appear in
`nodeseek-core` only in tests. This is enforced by nodeseek on itself:

```sh
nodeseek scan -r rules/ crates/   # 0 findings
```

## Known limitations

These are real, and they are tested rather than hidden. See the
[README](../README.md#correctness-model-and-current-tradeoffs) for the full list.

- **Macro bodies are opaque.** tree-sitter parses Rust macro arguments as a token
  tree, so `.unwrap()` inside `assert_eq!(…)` is invisible. Pinned by
  `calls_inside_macro_invocations_are_not_matched`.
- **Matching is per-file and syntactic.** No cross-file analysis, no type
  information, no name resolution. `$X.unwrap()` matches a method named `unwrap`
  on anything, not `Result::unwrap` specifically.
- **Rewriting splices source, it does not reformat.** Replacing a match that
  spanned several lines produces a single-line replacement. Run your formatter
  afterwards.

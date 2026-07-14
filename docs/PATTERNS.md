# Pattern language

A NodeSeek pattern is **code, written in the target language, with holes in it**. If
you can write the thing you are looking for, you can write the pattern: replace
the parts that vary with a metavariable.

```sh
nodeseek search -p '$X.unwrap()' -l rust .
```

Everything on this page is exercised by the test suite. The node kinds quoted are
what `nodeseek parse` prints.

## Metavariables

| Syntax | Matches | Binds? | Consistent? |
|---|---|---|---|
| `$NAME` | exactly one AST node | yes, as `$NAME` | yes |
| `$$$NAME` | zero or more consecutive siblings | yes, as `$$$NAME` | yes |
| `$_` | exactly one node | no | no |
| `$$$_` | zero or more siblings | no | no |

Names are conventionally uppercase, but any identifier works (`$x`, `$_foo`).

A `$` that is not followed by an identifier character is **literal text**, so
`"$100"`, `"${HOME}"` in a shell string, and Go struct tags all pass through
untouched.

### `$NAME` — one node

```sh
nodeseek search -p 'malloc($SIZE)' -l c .
```

```c
char *p = malloc(10);          // matches, $SIZE = 10
char *q = malloc(n * 2);       // matches, $SIZE = n * 2
char *r = malloc(a, b);        // does NOT match: that is two nodes
```

`$SIZE` binds one node, however large. `n * 2` is a single `binary_expression`,
so it fits; two arguments do not.

### `$$$NAME` — a run of siblings

```sh
nodeseek search -p 'console.log($$$ARGS)' -l javascript .
```

```js
console.log();                 // matches, $$$ARGS = ""
console.log("a");              // matches, $$$ARGS = "a"
console.log("a", 1, x);        // matches, $$$ARGS = "a", 1, x
```

An ellipsis captures the **original source span** from its first to its last node
— commas and spacing included. That is what makes it safe to splice straight back
into a replacement: `console.log($$$ARGS)` → `logger.debug($$$ARGS)` preserves the
argument list exactly as written.

A `$$$` that matches nothing captures the empty string, so the zero-argument call
above rewrites to `logger.debug()` and not `logger.debug( )`.

Ellipses are not restricted to argument lists. They match any sibling run:

```sh
# statement bodies
nodeseek search -p 'if ($C) { $$$BODY }' -l javascript .

# with fixed elements on either side — the matcher backtracks to fit
nodeseek search -p 'f(1, $$$MID, 9)' -l rust .
```

### `$_` — anonymous

`$_` matches without binding and without imposing consistency. Two `$_` in one
pattern are independent:

```sh
nodeseek search -p '$_ + $_' -l rust .   # matches x + y
nodeseek search -p '$V + $V' -l rust .   # does NOT match x + y
```

## Metavariable consistency

Two occurrences of the same name must match **structurally equal** nodes:

```sh
nodeseek search -p '$V + $V' -l rust .
```

```rust
let a = x + x;                          // matches
let b = x + y;                          // does not
let c = foo(1) + foo( 1 /* one */ );    // matches — see below
```

Consistency is structural, not textual. `foo(1)` and `foo( 1 /* one */ )` have the
same tree, so they are the same as far as `$V` is concerned.

The same name cannot be used at two arities. `f($X, $$$X)` is an error: a
metavariable has one arity.

## What matching ignores, and what it does not

**Ignored: formatting and comments.** Matching compares syntax trees, so
whitespace and comments are simply not present in the comparison. All three of
these match `compute().unwrap()`:

```rust
let x = compute().unwrap();

let y = compute()
    // a comment in the middle of the expression
    .unwrap();

let z = compute(  ) . unwrap(  ) ;
```

**Not ignored: operators, punctuation, structure.** Child lists include the
anonymous nodes, so `$X + $Y` does not match `a - b`, and `f($X)` does not match
`f(1, 2)`.

## Writing patterns for each language

### Rust

```sh
nodeseek search -p '$X.unwrap()'                        -l rust .
nodeseek search -p '$X.expect($MSG)'                    -l rust .
nodeseek search -p 'fn $NAME() { $$$BODY }'             -l rust .
nodeseek search -p 'let $NAME = $VALUE;'                -l rust .
nodeseek search -p '$PAT => $EXPR'                      -l rust .   # a match arm
nodeseek search -p 'impl $TRAIT for $TYPE { fn $M(&self) {} }' -l rust .
```

Rust is the one language where a statement-position `$$$BODY` needs no
terminator: a bare metavariable in a block is a tail expression, which is valid.
See [Where `$$$` cannot go](#where--cannot-go) for the positions where it is not.

### Python

Python is indentation-sensitive, and so are its patterns. Write them as you would
write the code:

```sh
nodeseek search -p 'print($$$ARGS)' -l python .

nodeseek search -p 'except:
    $$$BODY' -l python .

nodeseek search -p 'def $NAME($$$PARAMS):
    $$$BODY' -l python .
```

A bare `except:` is a different pattern from `except $E as $N:` — the first will
not match the second, because the child lists differ.

### Go

```sh
nodeseek search -p 'fmt.Println($$$ARGS)'        -l go .
nodeseek search -p 'if err != nil { $$$BODY }'   -l go .
nodeseek search -p 'func $NAME($$$PARAMS) $RET { $$$BODY }' -l go .
```

### JavaScript and TypeScript

```sh
nodeseek search -p 'console.log($$$ARGS)'         -l javascript .
nodeseek search -p 'catch ($E) { $$$BODY }'       -l javascript .
nodeseek search -p 'await $CALL'                  -l typescript .
nodeseek search -p '$X!'                          -l typescript .   # non-null assertion
```

`.ts` and `.tsx` are **different languages** to nodeseek, because tree-sitter ships
two different grammars. JSX only parses as `tsx`:

```sh
nodeseek search -p '<div className="panel">{$$$KIDS}</div>' -l tsx .
nodeseek search -p '<$TAG>{$CHILD}</$TAG>'                  -l tsx .
```

### Java

```sh
nodeseek search -p 'System.out.println($$$ARGS)'        -l java .
nodeseek search -p 'catch ($TYPE $E) { $$$BODY; }'      -l java .
nodeseek search -p 'public $RET $NAME() { $$$BODY; }'   -l java .
```

Note the `;` after `$$$BODY`. Java's grammar rejects a bare identifier as a
statement, so a statement-sequence metavariable must carry its terminator. The
same applies to C.

### C

```sh
nodeseek search -p 'malloc($SIZE)'                 -l c .
nodeseek search -p 'if ($C) { $$$BODY; }'          -l c .
nodeseek search -p 'free($PTR)'                    -l c .
```

## Where `$$$` cannot go

A metavariable is encoded as an **identifier** before parsing (see
[ARCHITECTURE.md](ARCHITECTURE.md#1-metavariable-preprocessing)). So `$$$X` can
only stand where a bare identifier is grammatical. In a Rust block that is fine —
an identifier is a valid tail expression — which is why this works:

```sh
nodeseek search -p 'fn $NAME() { $$$BODY }' -l rust .      # works
```

But an identifier is **not** a valid Rust *item*, and it is **not** a valid *match
arm*. So these do not compile, and say so with exit code 2:

```sh
nodeseek search -p 'impl $TYPE { $$$ITEMS }'    -l rust .  # does not compile
nodeseek search -p 'match $S { $$$ARMS }'       -l rust .  # does not compile
```

Write the shape you want instead:

```sh
nodeseek search -p 'impl $TRAIT for $TYPE { fn $M(&self) {} }' -l rust .
nodeseek search -p '$PAT => $EXPR'                             -l rust .   # arms, directly
```

The same rule explains why **Java and C need the terminator** (`$$$BODY;`): their
grammars reject a bare identifier as a statement, so the `;` is what makes the
position grammatical. Rust, Python, Go, and JavaScript do not need it.

This is a real limit of the approach, not an oversight; it is pinned by the test
`ellipsis_cannot_stand_where_an_identifier_is_ungrammatical`.

## When a pattern will not compile

nodeseek tries the pattern raw, then inside a series of language-appropriate contexts
(a function body, an expression slot, a class body, a `try`, a `match`). If none
parses cleanly you get:

```
nodeseek: pattern is not valid rust syntax in any supported context:
  fn fn fn ((
```

This is exit code **2** — a usage error, never confusable with "no matches" (exit
1).

If a pattern is valid syntax but does not match what you expected, the fastest way
to find out why is to look at the tree:

```sh
nodeseek parse tests/fixtures/rust/service.rs | head -30
```

Node kinds are the vocabulary the matcher speaks. If your pattern's root kind is
not the kind you expected, that is your answer.

## Patterns in rule files

Rules are YAML, so YAML's quoting rules apply — and they bite:

```yaml
# WRONG: an unquoted scalar containing `: ` is a mapping, not a string.
pattern: except: $$$BODY

# Right: quote it, or use a block scalar.
pattern: |
  except:
      $$$BODY

# Right: single quotes for anything containing `"` or `: `.
fix: '$EXPR.expect("explain why this cannot fail")'
```

A full rule:

```yaml
id: rust-no-unwrap
language: rust
pattern: $EXPR.unwrap()
message: "`.unwrap()` panics on Err/None; prefer `?` or `.expect(\"why\")`"
severity: error                 # error | warning | info
fix: '$EXPR.expect("explain why this cannot fail")'
note: "Tests are excluded by path; see exclude_paths."
exclude_paths:
  - "**/tests/**"
  - "**/*_test.rs"
```

Every `$NAME` in a `fix` must be bound by the `pattern`, at the same arity. This
is checked when the rule file loads, so a typo fails immediately rather than
substituting an empty string across your codebase.

A rule with a `fix` is more than a suggestion: `nodeseek scan --fix` renders it into
real edits — a diff by default, applied with `--fix --write`. See
[OPERATIONS.md](OPERATIONS.md#auto-fixing-findings).

## Limits worth knowing

- **Macro bodies are invisible.** tree-sitter parses Rust macro arguments as an
  opaque token tree, so `$X.unwrap()` does not match the `.unwrap()` inside
  `assert_eq!(foo().unwrap(), 1)`.
- **Matching is syntactic.** `$X.unwrap()` matches a method named `unwrap` on
  anything — nodeseek has no type information and cannot tell `Result::unwrap` from
  your own `unwrap`.
- **Matching is per-file.** There is no cross-file analysis and no name
  resolution.
- **`$$$` is syntactic too.** It matches a run of sibling nodes, not "the
  arguments" in any semantic sense.

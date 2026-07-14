# Operations

Everything you need to run NodeSeek in a pipeline: exit codes, output schemas, and CI
recipes.

## Exit codes

nodeseek deliberately follows **two different conventions**, because its two main
commands are two different kinds of tool.

| Code | `search` | `rewrite` | `scan` | `parse` / `languages` |
|---|---|---|---|---|
| **0** | matches found | completed | no error-severity findings | success |
| **1** | **no matches** | — | **findings at error severity** | — |
| **2** | usage or parse error | usage or parse error | usage or parse error | usage error |

- **`search` follows grep and ripgrep.** A clean run that found nothing exits 1,
  so `nodeseek search -p '…' . && echo "found" ` composes in a shell.
- **`scan` follows linters.** Nothing to report exits 0, so CI passes; findings at
  `error` severity exit 1, so CI fails. `warning` and `info` findings are advisory
  and do **not** affect the exit code.
- **Both reserve 2 for a usage or parse error.** This is the distinction that
  matters most in a pipeline: *"no results" must never be mistakable for "your
  pattern was broken"*. A malformed pattern, an unknown language, an unreadable
  rule file, or a `fix` template referencing an unbound metavariable all exit 2
  and print to **stderr**.

Errors go to stderr, results to stdout, so `--json` output remains a clean stream
even when something fails.

## JSON schemas

### `nodeseek search --json`

**One JSON object per match, one per line** (JSONL). Not a JSON array — this
streams, and `jq` handles it line by line.

```json
{
  "file": "tests/fixtures/go/worker.go",
  "language": "go",
  "span": {
    "start_byte": 287, "end_byte": 324,
    "start_row": 16, "start_column": 2,
    "end_row": 16, "end_column": 39
  },
  "text": "fmt.Println(\"empty job body\", job.ID)",
  "bindings": [
    {
      "name": "ARGS",
      "kind": "sequence",
      "span": { "start_byte": 299, "end_byte": 323,
                "start_row": 16, "start_column": 14,
                "end_row": 16, "end_column": 38 },
      "text": "\"empty job body\", job.ID"
    }
  ]
}
```

| Field | Type | Notes |
|---|---|---|
| `file` | string | path as given on the command line |
| `language` | string | one of `nodeseek languages` |
| `span` | object | see below |
| `text` | string | the matched source |
| `bindings` | array | one entry per bound metavariable, sorted by name |
| `bindings[].name` | string | without sigils: `ARGS`, not `$$$ARGS` |
| `bindings[].kind` | string | `"single"` (`$X`) or `"sequence"` (`$$$X`) |
| `bindings[].text` | string | captured source; `""` for a `$$$` that matched nothing |

**Span** is the same shape everywhere. Rows and columns are **0-based**; byte
offsets are into the file as bytes, and columns are byte offsets within a line.
Add 1 to `start_row` to get the line number a human would cite.

Anonymous metavariables (`$_`) never appear in `bindings` — they bind nothing by
definition.

### `nodeseek scan --format json`

One object per finding, per line.

```json
{
  "file": "tests/fixtures/python/handlers.py",
  "rule_id": "python-no-bare-except",
  "severity": "error",
  "message": "bare `except:` also catches KeyboardInterrupt and SystemExit; catch `Exception` instead",
  "note": "Use `except Exception:` if you really do want to catch every error.",
  "span": { "start_byte": 239, "end_byte": 351,
            "start_row": 12, "start_column": 4,
            "end_row": 14, "end_column": 19 },
  "matched": "except:  # bare except: swallows KeyboardInterrupt too\n        print(\"failed to load\", path)\n        return None",
  "fix": null
}
```

`severity` is `"error"`, `"warning"`, or `"info"`. `note` and `fix` are `null`
when the rule does not define them; `fix` is the **rendered** replacement, with
metavariables already substituted.

### `nodeseek parse --json`

A nested tree. `text` is present only on leaves — the tokens the matcher actually
compares.

```json
{
  "kind": "translation_unit",
  "named": true,
  "start_byte": 0,
  "end_byte": 515,
  "start_row": 0,
  "start_column": 0,
  "end_row": 31,
  "end_column": 0,
  "children": [ { "kind": "comment", "named": true, "text": "/* ... */" } ]
}
```

## CI integration

### GitHub Actions annotations

`--format github` emits [workflow commands](https://docs.github.com/actions/using-workflows/workflow-commands-for-github-actions),
which GitHub renders as inline annotations on the diff:

```
::error file=src/handlers.py,line=13,col=5,title=python-no-bare-except::bare `except:` also catches...
::warning file=pkg/worker.go,line=17,col=3,title=go-no-fmt-println::`fmt.Println` in a library package...
```

Severity maps as you would expect, except that `info` becomes GitHub's `notice`:

| nodeseek severity | GitHub annotation |
|---|---|
| `error` | `::error` |
| `warning` | `::warning` |
| `info` | `::notice` |

A ready-to-paste job:

```yaml
name: lint

on: [push, pull_request]

jobs:
  nodeseek:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install --path crates/nodeseek-cli
      # Exits 1 on error-severity findings, which fails the job.
      # Annotations appear inline on the PR diff.
      - run: nodeseek scan -r rules/ --format github .
```

### Failing only on errors, but still reporting warnings

That is the default: `warning` and `info` findings print but do not change the
exit code. If you want warnings to fail the build too, promote them in the rule
file — severity is a property of the rule, not a flag.

### Auto-fixing findings

Rules that carry a `fix` template can repair what they flag:

```sh
nodeseek scan -r rules/ . --fix           # unified diffs, nothing touched
nodeseek scan -r rules/ . --fix --write   # apply the fixes to disk
```

Fixes go through the same edit machinery as `nodeseek rewrite`: applied
back-to-front so byte offsets stay valid, with overlapping fixes resolved
deterministically to the outermost finding and the skipped count reported.

Three deliberate behaviors worth knowing:

- `--write` requires `--fix`, and `--fix` requires `--format text` (a diff
  stream inside JSONL would corrupt it) — both violations exit 2.
- **The exit code still reflects the findings.** `scan --fix --write` on a tree
  with error-severity findings exits 1 even though it just repaired them: CI
  should see that the violations existed. Re-run to get a clean 0.
- A fixed file no longer matches its rule, so a second `--fix --write` run is a
  no-op.

### Pre-commit hook

```sh
#!/bin/sh
# .git/hooks/pre-commit
nodeseek scan -r rules/ . || {
  echo "nodeseek found error-severity issues; commit aborted."
  exit 1
}
```

### Counting, not failing

`scan` always exits 1 on error findings. To collect results without failing:

```sh
nodeseek scan -r rules/ --format json . > findings.jsonl || true
jq -r '.severity' findings.jsonl | sort | uniq -c
```

### Piping search results

```sh
# Every file containing a bare unwrap, deduplicated.
nodeseek search -p '$X.unwrap()' --json . | jq -r '.file' | sort -u

# What did each match capture?
nodeseek search -p 'fmt.Println($$$ARGS)' --json . \
  | jq -r '"\(.file):\(.span.start_row + 1)\t\(.bindings[0].text)"'
```

## Performance flags

| Flag | Effect |
|---|---|
| `-l, --lang <LANG>` | Only read files of that language. The cheapest speedup available: it skips files instead of parsing them. |
| `-j, --threads <N>` | Worker threads. Defaults to the number of cores. |
| `--no-ignore` | Also read gitignored files. Slower, and usually not what you want. |
| `--stats` | Print files scanned, files skipped as binary, files with syntax errors, and elapsed time. |

nodeseek respects `.gitignore`, `.ignore`, and global git excludes by default, skips
hidden files unless `--hidden` is passed, and skips any file with a NUL byte in
its first 8 KiB as binary.

`NO_COLOR` is honored, and color is disabled automatically when stdout is not a
terminal. `--color always` forces it back on for piping into a pager.

## Shell completions

```sh
nodeseek completions zsh > "${fpath[1]}/_nodeseek"     # zsh
nodeseek completions bash > /etc/bash_completion.d/nodeseek
nodeseek completions fish > ~/.config/fish/completions/nodeseek.fish
```

`bash`, `zsh`, `fish`, `elvish`, and `powershell` are supported.

## Reading a rule file

See [PATTERNS.md](PATTERNS.md#patterns-in-rule-files) for the schema. The
operationally important part: **rules are validated when they load**, not when
they run. A broken pattern, a `fix` referencing an unbound metavariable, a bad
glob, or a duplicate rule id all exit 2 before a single source file is read.

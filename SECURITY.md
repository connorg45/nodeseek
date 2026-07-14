# Security Policy

## Supported versions

NodeSeek is pre-1.0. Security fixes land on `main` and in the next release; older
versions are not backported.

## Reporting a vulnerability

Please **do not open a public issue** for a security problem.

Use GitHub's private vulnerability reporting
([Security → Report a vulnerability](https://github.com/connorg45/nodeseek/security/advisories/new))
so the report stays private until there is a fix.

Please include what you did, what happened, what you expected, and the smallest
input that reproduces it. You should get an acknowledgement within a few days.

## Threat model

Being clear about this matters, because nodeseek's inputs are exactly the things an
attacker controls in a CI pipeline.

**nodeseek reads untrusted input by design.** It parses whatever source files it is
pointed at, and it loads rule files as YAML. A hostile repository is a realistic
scenario: you might run `nodeseek scan` over a pull request from a stranger.

What that means in practice:

- **nodeseek does not execute the code it reads.** It parses it with tree-sitter and
  compares syntax trees. There is no evaluation, no macro expansion, no plugin
  system, and no shell-out.
- **`nodeseek rewrite --write` modifies files in place.** That is its purpose, but it
  is worth being deliberate: dry-run is the default, and `--write` is the only
  thing that touches disk. Review the diff first, and keep your work in version
  control.
- **Rule files are code-adjacent.** A rule file controls what gets matched and,
  with `fix`, what gets substituted. Treat `rules/` with the same care as any
  other executable configuration: a malicious rule cannot run commands, but it can
  make a `--write` rewrite do something you did not intend. Do not run
  `nodeseek rewrite --write` driven by rule files you have not read.
- **YAML is parsed with `serde_yaml_ng`**, which does not support arbitrary type
  tags or object instantiation. There is no YAML deserialization gadget here.

### In scope

- A crafted **source file** that causes nodeseek to crash, hang, consume unbounded
  memory, or write outside the files it was asked to rewrite.
- A crafted **pattern** or **rule file** that does the same.
- A rewrite that corrupts a file in a way that is not a documented limitation —
  incorrect byte offsets, mangled UTF-8, edits applied outside their match span.
- Path traversal, or nodeseek reading or writing files outside the paths it was given.

### Out of scope

- **False positives and false negatives.** nodeseek is a syntactic tool with known
  limits — it cannot see inside macro bodies, it has no type information, and
  `exclude_paths` is a path filter, not a semantic one. These are documented
  tradeoffs, not vulnerabilities. See the
  [README](README.md#correctness-model-and-current-tradeoffs).
- Crashes in a tree-sitter grammar itself. Please report those upstream to the
  relevant grammar repository; tell us too, and we will pin or drop the grammar if
  it is exploitable.
- Resource use proportional to input size. Parsing a 2 GB file will use a lot of
  memory. That is arithmetic, not a bug.

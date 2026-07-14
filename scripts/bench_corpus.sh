#!/usr/bin/env bash
#
# Corpus benchmark: run a representative structural search over a real,
# mid-size codebase and report files/sec and MB/sec.
#
# The corpus is a pinned shallow clone of ripgrep, so the numbers are
# reproducible. If the network is unavailable, a deterministic synthetic corpus
# is generated instead and the report says so.
#
# A `grep -rn` timing is included for CONTEXT, NOT as a fair fight: grep answers
# a different question. `grep -rn 'unwrap()'` matches the seven characters
# "unwrap()" anywhere — in a comment, in a string, in `checked_unwrap()`. nodeseek
# parses every file and matches `$X.unwrap()` against the syntax tree. grep is
# doing strictly less work and will usually be faster; the point of printing it
# is to show the cost of understanding the code, not to declare a winner.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORPUS_DIR="${ROOT}/target/bench-corpus"
NODESEEK="${ROOT}/target/release/nodeseek"

# A well-known mid-size Rust codebase, pinned to a tag for reproducibility.
REPO_URL="https://github.com/BurntSushi/ripgrep.git"
REPO_TAG="14.1.1"
CORPUS="${CORPUS_DIR}/ripgrep"

PATTERN='$X.unwrap()'
GREP_PATTERN='unwrap()'
LANG=rust

say() { printf '%s\n' "$*"; }
rule() { printf '%s\n' "------------------------------------------------------------"; }

# --------------------------------------------------------------- build

if [[ ! -x "${NODESEEK}" ]]; then
  say "building nodeseek (release)..."
  (cd "${ROOT}" && cargo build --release --quiet)
fi

# -------------------------------------------------------------- corpus

CORPUS_KIND="ripgrep ${REPO_TAG} (pinned shallow clone)"

fetch_corpus() {
  if [[ -d "${CORPUS}/.git" ]]; then
    return 0
  fi
  mkdir -p "${CORPUS_DIR}"
  git clone --quiet --depth 1 --branch "${REPO_TAG}" "${REPO_URL}" "${CORPUS}" 2>/dev/null
}

# A deterministic stand-in when there is no network. Same shape every run, so
# the numbers mean something across runs on the same machine.
generate_synthetic() {
  local files=400
  mkdir -p "${CORPUS}/src"
  for ((i = 0; i < files; i++)); do
    cat > "${CORPUS}/src/module_${i}.rs" <<EOF
// Synthetic corpus file ${i}, generated deterministically by bench_corpus.sh.
use std::collections::HashMap;

pub struct Store${i} {
    cache: HashMap<String, String>,
}

impl Store${i} {
    pub fn load(&mut self, key: &str) -> String {
        let raw = fetch(key).unwrap();
        let parsed = parse(&raw, ${i}).unwrap();
        self.cache.insert(key.to_string(), parsed.clone());
        parsed
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        self.cache.get(key)
    }
}

fn fetch(key: &str) -> Result<String, String> {
    if key.is_empty() {
        return Err("empty".to_string());
    }
    Ok(format!("value-{key}"))
}

fn parse(raw: &str, n: usize) -> Result<String, String> {
    Ok(format!("{raw}-{n}"))
}
EOF
  done
}

if ! fetch_corpus; then
  CORPUS_KIND="synthetic (network unavailable; corpus generated deterministically)"
  if [[ ! -d "${CORPUS}/src" ]]; then
    say "network unavailable — generating a synthetic corpus instead"
    generate_synthetic
  fi
fi

# ------------------------------------------------------------- measure

FILE_COUNT=$(find "${CORPUS}" -name '*.rs' -not -path '*/.git/*' | wc -l | tr -d ' ')
BYTES=$(find "${CORPUS}" -name '*.rs' -not -path '*/.git/*' -exec cat {} + | wc -c | tr -d ' ')
MB=$(echo "scale=2; ${BYTES} / 1048576" | bc)

# Warm the page cache so we measure the tool, not the disk.
"${NODESEEK}" search -p "${PATTERN}" -l "${LANG}" "${CORPUS}" > /dev/null 2>&1 || true

# bash's `time` builtin, so nothing but the command itself is on the clock.
time_it() {
  local t
  TIMEFORMAT='%R'
  t=$( { time "$@" > /dev/null 2>&1; } 2>&1 )
  printf '%s' "${t}"
}

RUNS=10
best_nodeseek=""
for ((r = 0; r < RUNS; r++)); do
  t=$(time_it "${NODESEEK}" search -p "${PATTERN}" -l "${LANG}" "${CORPUS}")
  if [[ -z "${best_nodeseek}" ]] || (( $(echo "${t} < ${best_nodeseek}" | bc -l) )); then
    best_nodeseek="${t}"
  fi
done

best_grep=""
for ((r = 0; r < RUNS; r++)); do
  t=$(time_it grep -rn --include='*.rs' -F "${GREP_PATTERN}" "${CORPUS}")
  if [[ -z "${best_grep}" ]] || (( $(echo "${t} < ${best_grep}" | bc -l) )); then
    best_grep="${t}"
  fi
done

MATCHES=$("${NODESEEK}" search -p "${PATTERN}" -l "${LANG}" --json "${CORPUS}" 2>/dev/null | wc -l | tr -d ' ')
GREP_HITS=$(grep -rn --include='*.rs' -F "${GREP_PATTERN}" "${CORPUS}" 2>/dev/null | wc -l | tr -d ' ')

# nodeseek's own view of the time it spent walking, parsing, and matching — i.e.
# wall time minus process spawn and terminal I/O.
ENGINE=$("${NODESEEK}" search -p "${PATTERN}" -l "${LANG}" --stats --color never "${CORPUS}" 2>/dev/null \
  | tail -1 | sed -E 's/.*\| ([0-9.]+)s$/\1/')

FPS=$(echo "scale=0; ${FILE_COUNT} / ${best_nodeseek}" | bc)
MBPS=$(echo "scale=2; ${MB} / ${best_nodeseek}" | bc)
RATIO=$(echo "scale=1; ${best_nodeseek} / ${best_grep}" | bc)

# -------------------------------------------------------------- report

rule
say "nodeseek corpus benchmark"
rule
say "corpus:        ${CORPUS_KIND}"
say "files:         ${FILE_COUNT} Rust files"
say "size:          ${MB} MB"
say "pattern:       ${PATTERN}"
say "best of:       ${RUNS} runs"
say "machine:       $(uname -s) $(uname -m)"
rule
say "nodeseek search:   ${best_nodeseek}s wall  (${FPS} files/sec, ${MBPS} MB/sec)"
say "               ${ENGINE}s in-engine (walk + parse + match)"
say "               ${MATCHES} structural matches"
rule
say "grep -rn -F 'unwrap()':  ${best_grep}s"
say "               ${GREP_HITS} textual hits"
rule
say "nodeseek/grep wall-time ratio: ${RATIO}x"
say ""
say "Caveat: grep answers a DIFFERENT question. It matches the literal text"
say "'unwrap()' anywhere — including comments and strings — and counts LINES,"
say "not occurrences. nodeseek parses every file and matches \$X.unwrap() against"
say "the syntax tree, so it knows the receiver exists and the call is real code."
say "The two counts are not expected to agree, and neither is 'right'."
say ""
say "nodeseek also finds FEWER here, on purpose: tree-sitter parses Rust macro"
say "arguments as opaque token trees, so a .unwrap() inside assert_eq!(..) or"
say "println!(..) is invisible to structural matching. That is a real"
say "limitation, and it is documented in the README rather than hidden."
rule

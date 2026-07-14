//! CLI integration tests: every subcommand, the JSON shape, exit codes,
//! gitignore behaviour, and `--write` round-trips against real temp directories.

use assert_cmd::Command;
use predicates::prelude::*;
use std::path::PathBuf;
use tempfile::TempDir;

/// A `nodeseek` invocation with color suppressed, so assertions match plain text
/// whether or not the test runner has a terminal attached.
fn nodeseek() -> Command {
    let mut cmd = Command::cargo_bin("nodeseek").expect("binary");
    cmd.env("NO_COLOR", "1");
    cmd
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn rules() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules")
}

/// A temp directory seeded with one file.
fn sandbox(name: &str, contents: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(&path, contents).expect("write");
    (dir, path)
}

// ---------------------------------------------------------------- languages

#[test]
fn languages_lists_every_supported_language() {
    nodeseek()
        .arg("languages")
        .assert()
        .success()
        .stdout(predicate::str::contains("rust"))
        .stdout(predicate::str::contains(".rs"))
        .stdout(predicate::str::contains("typescript"))
        .stdout(predicate::str::contains("tsx"))
        .stdout(predicate::str::contains(".tsx"))
        .stdout(predicate::str::contains("c "))
        .stdout(predicate::str::contains(".h"));
}

// ------------------------------------------------------------------- search

#[test]
fn search_finds_matches_and_exits_zero() {
    nodeseek()
        .args(["search", "-p", "$X.unwrap()"])
        .arg(fixtures().join("rust"))
        .assert()
        .success()
        .stdout(predicate::str::contains("service.rs"))
        .stdout(predicate::str::contains("fetch(key).unwrap()"));
}

#[test]
fn search_without_matches_exits_one() {
    // grep's convention: a clean run that found nothing is exit 1, not 0.
    nodeseek()
        .args(["search", "-p", "definitely_not_here()"])
        .arg(fixtures().join("rust"))
        .assert()
        .code(1)
        .stdout(predicate::str::is_empty());
}

#[test]
fn a_broken_pattern_exits_two() {
    // The distinction that matters in a pipeline: a bad pattern must never look
    // like "no results".
    nodeseek()
        .args(["search", "-p", "fn fn fn ((", "-l", "rust"])
        .arg(fixtures().join("rust"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not valid rust syntax"));
}

#[test]
fn an_unknown_language_exits_two() {
    nodeseek()
        .args(["search", "-p", "f()", "-l", "cobol"])
        .arg(fixtures())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown language"));
}

#[test]
fn search_json_emits_one_object_per_match_with_bindings() {
    let output = nodeseek()
        .args(["search", "-p", "fmt.Println($$$ARGS)", "--json"])
        .arg(fixtures().join("go"))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(output).expect("utf8");
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 3, "one JSON object per match");

    let first: serde_json::Value = serde_json::from_str(lines[0]).expect("valid json");
    assert!(first["file"].as_str().expect("file").ends_with("worker.go"));
    assert_eq!(first["language"], "go");
    assert!(
        first["text"]
            .as_str()
            .expect("text")
            .starts_with("fmt.Println")
    );

    // The documented span shape.
    for key in [
        "start_byte",
        "end_byte",
        "start_row",
        "start_column",
        "end_row",
        "end_column",
    ] {
        assert!(
            first["span"][key].is_number(),
            "span.{key} must be a number"
        );
    }

    let binding = &first["bindings"][0];
    assert_eq!(binding["name"], "ARGS");
    assert_eq!(binding["kind"], "sequence");
    assert!(binding["text"].is_string());
}

#[test]
fn search_context_flag_shows_surrounding_lines() {
    nodeseek()
        .args(["search", "-p", "malloc($SIZE)", "-C", "2"])
        .arg(fixtures().join("c"))
        .assert()
        .success()
        // Two lines above the first malloc.
        .stdout(predicate::str::contains("struct buffer *buffer_new"));
}

#[test]
fn search_stats_reports_counters() {
    nodeseek()
        .args(["search", "-p", "$X.unwrap()", "--stats"])
        .arg(fixtures().join("rust"))
        .assert()
        .success()
        .stdout(predicate::str::contains("3 matches"))
        .stdout(predicate::str::contains("scanned"));
}

#[test]
fn language_flag_restricts_the_files_scanned() {
    // The whole fixture tree, but only Go files are read.
    nodeseek()
        .args(["search", "-p", "$X($$$A)", "-l", "go", "--stats"])
        .arg(fixtures())
        .assert()
        .success()
        .stdout(predicate::str::contains("worker.go"))
        .stdout(predicate::str::contains("service.rs").not());
}

// ------------------------------------------------------------------ rewrite

#[test]
fn rewrite_defaults_to_a_dry_run_and_leaves_the_file_alone() {
    let before = "fn m() { let v = f().unwrap(); }\n";
    let (_dir, path) = sandbox("src.rs", before);

    nodeseek()
        .args(["rewrite", "-p", "$X.unwrap()", "-r", "$X?"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "-fn m() { let v = f().unwrap(); }",
        ))
        .stdout(predicate::str::contains("+fn m() { let v = f()?; }"))
        .stdout(predicate::str::contains("re-run with --write to apply"));

    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        before,
        "a dry run must not touch the file"
    );
}

#[test]
fn rewrite_write_applies_edits() {
    let (_dir, path) = sandbox("src.rs", "fn m() { let v = f().unwrap(); }\n");

    nodeseek()
        .args(["rewrite", "-p", "$X.unwrap()", "-r", "$X?", "--write"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::contains("applied 1 edits"));

    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "fn m() { let v = f()?; }\n"
    );
}

#[test]
fn rewrite_is_idempotent() {
    // Running the same rewrite twice must be a no-op the second time, because
    // the output no longer matches the pattern.
    let (_dir, path) = sandbox("src.rs", "fn m() { let v = f().unwrap(); }\n");
    let dir = path.parent().expect("parent");

    nodeseek()
        .args(["rewrite", "-p", "$X.unwrap()", "-r", "$X?", "--write"])
        .arg(dir)
        .assert()
        .success();
    let once = std::fs::read_to_string(&path).expect("read");

    nodeseek()
        .args(["rewrite", "-p", "$X.unwrap()", "-r", "$X?", "--write"])
        .arg(dir)
        .assert()
        .success()
        .stdout(predicate::str::contains("applied 0 edits"));

    assert_eq!(std::fs::read_to_string(&path).expect("read"), once);
}

#[test]
fn rewrite_keeps_byte_offsets_correct_across_many_edits() {
    // Three edits of different lengths in one file: if edits were applied
    // front-to-back the later offsets would be wrong.
    let (_dir, path) = sandbox("src.rs", "fn m() { f(1); f(22); f(333); }\n");

    nodeseek()
        .args(["rewrite", "-p", "f($X)", "-r", "g($X, 0)", "--write"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success();

    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "fn m() { g(1, 0); g(22, 0); g(333, 0); }\n"
    );
}

#[test]
fn rewrite_reports_skipped_overlaps() {
    let (_dir, path) = sandbox("src.rs", "fn m() { f(f(1)); }\n");

    nodeseek()
        .args(["rewrite", "-p", "f($$$A)", "-r", "g($$$A)", "--write"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::contains("skipped 1 overlapping"));

    // The outermost match wins.
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "fn m() { g(f(1)); }\n"
    );
}

#[test]
fn a_replacement_referencing_an_unbound_metavariable_exits_two() {
    let (_dir, path) = sandbox("src.rs", "fn m() { f(1); }\n");

    nodeseek()
        .args(["rewrite", "-p", "f($X)", "-r", "g($NOPE)"])
        .arg(path.parent().expect("parent"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("NOPE"));
}

// --------------------------------------------------------------------- scan

#[test]
fn scan_reports_findings_and_exits_one_on_errors() {
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures())
        .assert()
        // Exit 1: the Python fixture has bare excepts, which are error severity.
        .code(1)
        .stdout(predicate::str::contains("python-no-bare-except"))
        .stdout(predicate::str::contains("error"))
        .stdout(predicate::str::contains("go-no-fmt-println"))
        .stdout(predicate::str::contains("warning"));
}

#[test]
fn scan_exits_zero_when_nothing_is_found() {
    // A tree with nothing to complain about.
    let (_dir, path) = sandbox("clean.rs", "fn m() -> Option<u8> { Some(1) }\n");

    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::is_empty());
}

#[test]
fn scan_warnings_alone_do_not_fail_the_build() {
    // The Go rule is `warning` severity, so a Go-only tree exits 0 despite
    // producing findings.
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures().join("go"))
        .assert()
        .success()
        .stdout(predicate::str::contains("go-no-fmt-println"));
}

#[test]
fn scan_github_format_emits_workflow_annotations() {
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures().join("python"))
        .args(["--format", "github"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("::error file="))
        .stdout(predicate::str::contains("line="))
        .stdout(predicate::str::contains("title=python-no-bare-except::"));
}

#[test]
fn scan_json_format_emits_findings() {
    let output = nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures().join("python"))
        .args(["--format", "json"])
        .assert()
        .code(1)
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(output).expect("utf8");
    let first = text.lines().next().expect("a finding");
    let value: serde_json::Value = serde_json::from_str(first).expect("valid json");

    assert_eq!(value["rule_id"], "python-no-bare-except");
    assert_eq!(value["severity"], "error");
    assert!(value["message"].is_string());
    assert!(value["span"]["start_row"].is_number());
}

#[test]
fn scan_exclude_paths_suppresses_a_rule() {
    // The rust rule excludes `**/tests/**`, and the fixture lives under
    // `tests/fixtures`, so it is deliberately silent here.
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures().join("rust"))
        .assert()
        .success()
        .stdout(predicate::str::contains("rust-no-unwrap").not());
}

#[test]
fn scan_fix_prints_a_diff_and_leaves_the_file_alone() {
    let before = "package worker\n\nimport \"fmt\"\n\nfunc a() {\n\tfmt.Println(\"x\")\n}\n";
    let (_dir, path) = sandbox("pkg.go", before);

    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(path.parent().expect("parent"))
        .arg("--fix")
        .assert()
        .success()
        .stdout(predicate::str::contains("-\tfmt.Println(\"x\")"))
        .stdout(predicate::str::contains("+\tlog.Println(\"x\")"))
        .stdout(predicate::str::contains(
            "would apply 1 fixes across 1 files",
        ));

    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        before,
        "--fix without --write must not touch the file"
    );
}

#[test]
fn scan_fix_write_applies_and_is_idempotent() {
    let (_dir, path) = sandbox(
        "pkg.go",
        "package worker\n\nimport \"fmt\"\n\nfunc a() {\n\tfmt.Println(\"x\")\n}\n",
    );
    let dir = path.parent().expect("parent");

    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(dir)
        .args(["--fix", "--write"])
        .assert()
        .success()
        .stdout(predicate::str::contains("applied 1 fixes across 1 files"));

    let after = std::fs::read_to_string(&path).expect("read");
    assert!(after.contains("log.Println(\"x\")"));
    assert!(!after.contains("fmt.Println"));

    // The rewritten source no longer matches the rule, so a second run is a
    // no-op.
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(dir)
        .args(["--fix", "--write"])
        .assert()
        .success()
        .stdout(predicate::str::contains("applied 0 fixes across 0 files"));
}

#[test]
fn scan_fix_with_a_machine_format_exits_two() {
    nodeseek()
        .args(["scan", "-r"])
        .arg(rules())
        .arg(fixtures().join("go"))
        .args(["--fix", "--format", "json"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--fix"));
}

#[test]
fn a_malformed_rule_file_exits_two() {
    let (_dir, path) = sandbox(
        "bad.yml",
        "id: broken\nlanguage: rust\npattern: \"fn fn ((\"\nmessage: no\nseverity: error\n",
    );

    nodeseek()
        .args(["scan", "-r"])
        .arg(&path)
        .arg(fixtures().join("rust"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not valid rust syntax"));
}

// -------------------------------------------------------------------- parse

#[test]
fn parse_dumps_a_syntax_tree() {
    nodeseek()
        .arg("parse")
        .arg(fixtures().join("rust/service.rs"))
        .assert()
        .success()
        .stdout(predicate::str::contains("source_file"))
        .stdout(predicate::str::contains("function_item"));
}

#[test]
fn parse_json_is_a_nested_tree() {
    let output = nodeseek()
        .arg("parse")
        .arg(fixtures().join("c/buffer.c"))
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let value: serde_json::Value = serde_json::from_slice(&output).expect("valid json");
    assert_eq!(value["kind"], "translation_unit");
    assert!(value["children"].as_array().expect("children").len() > 1);
}

#[test]
fn parse_of_an_unknown_extension_exits_two() {
    let (_dir, path) = sandbox("notes.txt", "hello\n");

    nodeseek()
        .arg("parse")
        .arg(&path)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot infer language"));
}

// -------------------------------------------------------------- completions

#[test]
fn completions_generate_for_every_supported_shell() {
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let output = nodeseek()
            .args(["completions", shell])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();

        let text = String::from_utf8(output).expect("utf8");
        assert!(
            text.contains("search") && text.contains("rewrite"),
            "{shell}: completion script should mention the subcommands"
        );
    }
}

// ------------------------------------------------------------------ walking

#[test]
fn gitignored_files_are_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    // `ignore` only applies gitignore rules inside a git repository.
    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::write(root.join(".gitignore"), "ignored/\n").expect("gitignore");

    std::fs::write(root.join("visible.rs"), "fn m() { f().unwrap(); }\n").expect("write");
    std::fs::create_dir_all(root.join("ignored")).expect("mkdir");
    std::fs::write(root.join("ignored/hidden.rs"), "fn m() { f().unwrap(); }\n").expect("write");

    nodeseek()
        .args(["search", "-p", "$X.unwrap()"])
        .arg(root)
        .assert()
        .success()
        .stdout(predicate::str::contains("visible.rs"))
        .stdout(predicate::str::contains("hidden.rs").not());
}

#[test]
fn no_ignore_flag_includes_gitignored_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::write(root.join(".gitignore"), "ignored/\n").expect("gitignore");
    std::fs::create_dir_all(root.join("ignored")).expect("mkdir");
    std::fs::write(root.join("ignored/hidden.rs"), "fn m() { f().unwrap(); }\n").expect("write");

    nodeseek()
        .args(["search", "-p", "$X.unwrap()", "--no-ignore"])
        .arg(root)
        .assert()
        .success()
        .stdout(predicate::str::contains("hidden.rs"));
}

#[test]
fn binary_files_are_skipped_not_parsed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    // A NUL byte makes this binary, despite the .rs extension.
    std::fs::write(root.join("blob.rs"), b"\x00\x01\x02binary\x00").expect("write");
    std::fs::write(root.join("real.rs"), "fn m() { f().unwrap(); }\n").expect("write");

    nodeseek()
        .args(["search", "-p", "$X.unwrap()", "--stats"])
        .arg(root)
        .assert()
        .success()
        .stdout(predicate::str::contains("real.rs"))
        .stdout(predicate::str::contains("1 skipped as binary"));
}

#[test]
fn a_line_with_two_matches_prints_once() {
    // Regression: rendering used to be match-oriented, so a line containing
    // two matches printed once per match.
    let (_dir, path) = sandbox("two.rs", "fn m() { f(1); f(2); }\n");

    let output = nodeseek()
        .args(["search", "-p", "f($X)"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(output).expect("utf8");
    let hits = text
        .lines()
        .filter(|line| line.contains("f(1); f(2);"))
        .count();
    assert_eq!(hits, 1, "the shared line must print exactly once:\n{text}");
}

#[test]
fn overlapping_context_windows_merge_without_duplicates() {
    // Regression: two matches whose -C windows overlapped re-printed the
    // shared lines, with line numbers going backwards.
    let (_dir, path) = sandbox(
        "ctx.rs",
        "fn a() {\n    one();\n}\nfn b() {\n    two();\n}\n",
    );

    let output = nodeseek()
        .args(["search", "-p", "$F()", "-C", "2"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(output).expect("utf8");
    let numbers: Vec<usize> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter_map(|(n, _)| n.parse().ok())
        .collect();

    let mut expected = numbers.clone();
    expected.sort_unstable();
    expected.dedup();
    assert_eq!(
        numbers, expected,
        "line numbers must be strictly increasing, each printed once:\n{text}"
    );
    assert_eq!(numbers, vec![1, 2, 3, 4, 5, 6]);
}

#[test]
fn extensions_are_case_insensitive() {
    // macOS and Windows filesystems are case-insensitive by default; UPPER.RS
    // is a Rust file.
    let (_dir, path) = sandbox("UPPER.RS", "fn m() { let v = f().unwrap(); }\n");

    nodeseek()
        .args(["search", "-p", "$X.unwrap()"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::contains("UPPER.RS"));
}

#[test]
fn a_directory_with_no_supported_files_exits_one_quietly() {
    // Regression: this used to exit 2 with the nonsense message "pattern is
    // empty". grep's behaviour is right: searched nothing, found nothing.
    let (_dir, path) = sandbox("notes.txt", "hello\n");

    nodeseek()
        .args(["search", "-p", "$X.unwrap()"])
        .arg(path.parent().expect("parent"))
        .assert()
        .code(1)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::is_empty());
}

#[test]
fn matching_ignores_formatting_and_comments() {
    // The headline claim, end to end: one pattern, three very differently
    // formatted call sites.
    let source = r#"
fn a() { let x = compute().unwrap(); }
fn b() {
    let y = compute()
        // a comment in the middle of the expression
        .unwrap();
}
fn c() {
    let z = compute(  ) . unwrap(  ) ;
}
"#;
    let (_dir, path) = sandbox("shapes.rs", source);

    nodeseek()
        .args(["search", "-p", "compute().unwrap()", "--stats"])
        .arg(path.parent().expect("parent"))
        .assert()
        .success()
        .stdout(predicate::str::contains("3 matches"));
}

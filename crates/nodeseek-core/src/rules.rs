//! The rule engine: YAML-defined lint rules built on the same pattern matcher.
//!
//! A rule is a pattern plus a message. Rules are validated eagerly at load time
//! — every pattern is compiled, every `fix` template is checked against its
//! pattern's bindings, and every glob is parsed — so a malformed rule file is a
//! usage error before any source file is read, rather than a surprise partway
//! through a scan.

use crate::error::{NodeSeekError, Result};
use crate::lang::Language;
use crate::matcher::{Span, parse_source, search_tree};
use crate::pattern::Pattern;
use crate::rewrite::Replacement;
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

/// How loudly a rule complains. Only `Error` affects the exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// A rule file's on-disk shape.
#[derive(Debug, Deserialize)]
struct RuleSpec {
    id: String,
    language: String,
    pattern: String,
    message: String,
    severity: Severity,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    note: Option<String>,
    /// Globs of paths this rule ignores.
    ///
    /// This is how "flag `.unwrap()` outside tests" is expressed. It is a path
    /// filter, not a semantic one — see the limitations section of the README.
    #[serde(default)]
    exclude_paths: Vec<String>,
}

/// A rule file holds either one rule or a list of them.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RuleFile {
    Many(Vec<RuleSpec>),
    One(Box<RuleSpec>),
}

/// A validated rule.
///
/// Holds only owned, thread-safe data: the pattern is compiled on demand via
/// [`Rule::compile`], because a tree-sitter tree is not worth sharing across
/// threads.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: String,
    pub language: Language,
    pub pattern: String,
    pub message: String,
    pub severity: Severity,
    pub fix: Option<String>,
    pub note: Option<String>,
    excludes: Option<GlobSet>,
}

impl Rule {
    /// Whether this rule should run against `path`.
    pub fn applies_to(&self, path: &Path) -> bool {
        if Language::from_path(path) != Some(self.language) {
            return false;
        }
        match &self.excludes {
            Some(set) => !set.is_match(path),
            None => true,
        }
    }

    /// Compile this rule's pattern (and fix template) ready to run.
    pub fn compile(&self) -> Result<CompiledRule<'_>> {
        let pattern = Pattern::compile(&self.pattern, self.language)?;
        let fix = match &self.fix {
            Some(template) => Some(Replacement::compile(template, &pattern)?),
            None => None,
        };
        Ok(CompiledRule {
            rule: self,
            pattern,
            fix,
        })
    }
}

/// A rule with its pattern compiled, ready to check sources.
pub struct CompiledRule<'r> {
    rule: &'r Rule,
    pattern: Pattern,
    fix: Option<Replacement>,
}

impl CompiledRule<'_> {
    pub fn rule(&self) -> &Rule {
        self.rule
    }

    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Run this rule over one source file, parsing it first.
    ///
    /// When several rules apply to the same file, parse once with
    /// [`parse_source`] and use [`CompiledRule::check_tree`] instead — parsing
    /// dominates the cost, and paying for it once per *rule* rather than once
    /// per *file* is a measured 2.7x slowdown on an 8-rule pack (see
    /// docs/BENCHMARKS.md).
    pub fn check(&self, source: &str) -> Result<Vec<Finding>> {
        let tree = parse_source(self.rule.language, source)?;
        self.check_tree(source, &tree)
    }

    /// Run this rule over an already-parsed file.
    ///
    /// `tree` must be `source` parsed as this rule's language.
    pub fn check_tree(&self, source: &str, tree: &tree_sitter::Tree) -> Result<Vec<Finding>> {
        let matches = search_tree(&self.pattern, source, tree);
        let mut findings = Vec::with_capacity(matches.len());

        for m in matches {
            let fix = match &self.fix {
                Some(replacement) => Some(replacement.render(&m, source)?),
                None => None,
            };
            findings.push(Finding {
                rule_id: self.rule.id.clone(),
                severity: self.rule.severity,
                message: self.rule.message.clone(),
                note: self.rule.note.clone(),
                matched: m.text(source).to_string(),
                span: m.span.clone(),
                fix,
            });
        }

        Ok(findings)
    }
}

/// One rule violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    pub note: Option<String>,
    pub span: Span,
    pub matched: String,
    /// The rendered replacement, when the rule carries a `fix`.
    pub fix: Option<String>,
}

/// A collection of rules loaded from disk.
#[derive(Debug, Clone, Default)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
}

impl RuleSet {
    /// Load rules from a YAML file, or from every `.yml`/`.yaml` file under a
    /// directory (searched recursively, in sorted order for determinism).
    pub fn load(path: &Path) -> Result<RuleSet> {
        let mut files = Vec::new();
        if path.is_dir() {
            collect_yaml(path, &mut files)?;
            files.sort();
        } else {
            files.push(path.to_path_buf());
        }

        let mut rules = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for file in files {
            let text = std::fs::read_to_string(&file).map_err(|e| NodeSeekError::io(&file, e))?;
            let parsed: RuleFile =
                serde_yaml_ng::from_str(&text).map_err(|source| NodeSeekError::RuleSyntax {
                    path: file.clone(),
                    source,
                })?;
            let specs = match parsed {
                RuleFile::One(spec) => vec![*spec],
                RuleFile::Many(specs) => specs,
            };

            for spec in specs {
                let rule = validate(spec)?;
                if !seen.insert(rule.id.clone()) {
                    return Err(NodeSeekError::InvalidRule {
                        id: rule.id,
                        message: "duplicate rule id".to_string(),
                    });
                }
                rules.push(rule);
            }
        }

        Ok(RuleSet { rules })
    }

    /// Rules that apply to `path`.
    pub fn for_path(&self, path: &Path) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(move |r| r.applies_to(path))
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }
}

/// Turn a spec into a validated rule, failing on anything that would only blow
/// up later.
fn validate(spec: RuleSpec) -> Result<Rule> {
    if spec.id.trim().is_empty() {
        return Err(NodeSeekError::InvalidRule {
            id: "<empty>".to_string(),
            message: "rule id must not be empty".to_string(),
        });
    }

    let language: Language = spec
        .language
        .parse()
        .map_err(|_| NodeSeekError::InvalidRule {
            id: spec.id.clone(),
            message: format!("unknown language `{}`", spec.language),
        })?;

    // Compile the pattern now so a broken rule is a load error, not a scan-time
    // surprise. The compiled form is discarded: it is rebuilt per thread.
    let pattern = Pattern::compile(&spec.pattern, language)?;
    if let Some(template) = &spec.fix {
        Replacement::compile(template, &pattern)?;
    }

    let excludes = if spec.exclude_paths.is_empty() {
        None
    } else {
        let mut builder = GlobSetBuilder::new();
        for glob in &spec.exclude_paths {
            let compiled = Glob::new(glob).map_err(|source| NodeSeekError::InvalidGlob {
                id: spec.id.clone(),
                glob: glob.clone(),
                source,
            })?;
            builder.add(compiled);
        }
        Some(
            builder
                .build()
                .map_err(|source| NodeSeekError::InvalidGlob {
                    id: spec.id.clone(),
                    glob: spec.exclude_paths.join(", "),
                    source,
                })?,
        )
    };

    Ok(Rule {
        id: spec.id,
        language,
        pattern: spec.pattern,
        message: spec.message,
        severity: spec.severity,
        fix: spec.fix,
        note: spec.note,
        excludes,
    })
}

fn collect_yaml(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| NodeSeekError::io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| NodeSeekError::io(dir, e))?;
        let path = entry.path();
        if path.is_dir() {
            collect_yaml(&path, out)?;
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yml" | "yaml")
        ) {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn rule_file(body: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::Builder::new()
            .suffix(".yml")
            .tempfile()
            .expect("tempfile");
        f.write_all(body.as_bytes()).expect("write");
        f
    }

    #[test]
    fn loads_a_single_rule_and_finds_a_violation() {
        let f = rule_file(
            r#"
id: rust-unwrap
language: rust
pattern: $X.unwrap()
message: avoid unwrap
severity: error
"#,
        );
        let set = RuleSet::load(f.path()).expect("load");
        assert_eq!(set.len(), 1);

        let compiled = set.rules[0].compile().expect("compile");
        let findings = compiled
            .check("fn m() { let v = f().unwrap(); }")
            .expect("check");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, "rust-unwrap");
        assert_eq!(findings[0].severity, Severity::Error);
        assert_eq!(findings[0].matched, "f().unwrap()");
        assert!(findings[0].fix.is_none());
    }

    #[test]
    fn loads_a_list_of_rules() {
        let f = rule_file(
            r#"
- id: a
  language: rust
  pattern: f()
  message: no f
  severity: warning
- id: b
  language: rust
  pattern: g()
  message: no g
  severity: info
"#,
        );
        let set = RuleSet::load(f.path()).expect("load");
        assert_eq!(set.len(), 2);
        assert_eq!(set.rules[0].severity, Severity::Warning);
        assert_eq!(set.rules[1].severity, Severity::Info);
    }

    #[test]
    fn a_fix_template_renders_into_the_finding() {
        let f = rule_file(
            r#"
id: rust-unwrap
language: rust
pattern: $X.unwrap()
message: avoid unwrap
severity: warning
fix: '$X.expect("explain why")'
"#,
        );
        let set = RuleSet::load(f.path()).expect("load");
        let compiled = set.rules[0].compile().expect("compile");
        let findings = compiled
            .check("fn m() { let v = f().unwrap(); }")
            .expect("check");
        assert_eq!(
            findings[0].fix.as_deref(),
            Some(r#"f().expect("explain why")"#)
        );
    }

    /// A YAML gotcha worth pinning down: an unquoted scalar containing `: `
    /// is a mapping, not a string, so such patterns must be quoted. Documented
    /// in docs/PATTERNS.md.
    #[test]
    fn a_pattern_containing_a_colon_must_be_quoted() {
        let unquoted = rule_file(
            r#"
id: py-bare-except
language: python
pattern: except: $$$BODY
message: nope
severity: error
"#,
        );
        assert!(matches!(
            RuleSet::load(unquoted.path()),
            Err(NodeSeekError::RuleSyntax { .. })
        ));

        let quoted = rule_file(
            r#"
id: py-bare-except
language: python
pattern: |
  except:
      $$$BODY
message: bare except swallows every exception
severity: error
"#,
        );
        let set = RuleSet::load(quoted.path()).expect("load");
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn exclude_paths_filter_by_glob() {
        let f = rule_file(
            r#"
id: rust-unwrap
language: rust
pattern: $X.unwrap()
message: avoid unwrap
severity: error
exclude_paths:
  - "**/tests/**"
  - "**/*_test.rs"
"#,
        );
        let set = RuleSet::load(f.path()).expect("load");
        let rule = &set.rules[0];

        assert!(rule.applies_to(Path::new("src/lib.rs")));
        assert!(!rule.applies_to(Path::new("crates/a/tests/it.rs")));
        assert!(!rule.applies_to(Path::new("src/parser_test.rs")));
        // Wrong language entirely.
        assert!(!rule.applies_to(Path::new("src/main.py")));
    }

    #[test]
    fn a_broken_pattern_fails_at_load_time() {
        let f = rule_file(
            r#"
id: bad
language: rust
pattern: "fn fn fn (("
message: nope
severity: error
"#,
        );
        assert!(matches!(
            RuleSet::load(f.path()),
            Err(NodeSeekError::PatternSyntax { .. })
        ));
    }

    #[test]
    fn a_fix_referencing_an_unbound_metavariable_fails_at_load_time() {
        let f = rule_file(
            r#"
id: bad-fix
language: rust
pattern: f($X)
message: nope
severity: error
fix: g($Y)
"#,
        );
        assert!(matches!(
            RuleSet::load(f.path()),
            Err(NodeSeekError::UnboundMetavariable { .. })
        ));
    }

    #[test]
    fn an_unknown_language_fails_at_load_time() {
        let f = rule_file(
            r#"
id: bad-lang
language: cobol
pattern: f()
message: nope
severity: error
"#,
        );
        assert!(matches!(
            RuleSet::load(f.path()),
            Err(NodeSeekError::InvalidRule { .. })
        ));
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let f = rule_file(
            r#"
- id: dup
  language: rust
  pattern: f()
  message: a
  severity: error
- id: dup
  language: rust
  pattern: g()
  message: b
  severity: error
"#,
        );
        assert!(matches!(
            RuleSet::load(f.path()),
            Err(NodeSeekError::InvalidRule { ref message, .. }) if message.contains("duplicate")
        ));
    }

    #[test]
    fn severity_ordering_lets_error_dominate() {
        assert!(Severity::Error > Severity::Warning);
        assert!(Severity::Warning > Severity::Info);
    }
}

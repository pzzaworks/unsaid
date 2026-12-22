//! Reads the decisions out of a finished attempt: numbers it picked, packages
//! it added, statuses it answers, what it does when something goes wrong.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;

use ignore::WalkBuilder;
use regex::Regex;
use similar::{ChangeTag, TextDiff};

/// Questions and one attempt's answers to them.
pub type Answers = BTreeMap<String, String>;

/// What one attempt's code decided.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub stated: Answers,
    /// Every number it chose, under the name it gave it.
    pub numbers: BTreeMap<String, BTreeSet<String>>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

// `MAX_RETRIES = 3`, `timeoutMs: 5_000`, `limit: usize = 20`, `retries=3`.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\b([A-Za-z_][\w-]*)\s*(?::\s*[A-Za-z_][\w<>]*\s*)?[:=]\s*(-?\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)\s*(?:[,;)}\n]|$)")
});
// `envInt("MAX_TRIES", 5)`, `process.env.MAX_TRIES ?? 5`, `args.get("limit", 5)`.
static DEFAULT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"([A-Za-z_]\w{2,})(?:["'],\s*|["']?\]?\)?\s*(?:\?\?|\|\|)\s*)(\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)"#)
});
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?:status(?:Code)?\s*[(:=]+\s*|writeHead\(|StatusCode::|HTTPException\(\s*(?:status_code\s*=\s*)?|sendStatus\()([1-5]\d\d|[A-Z][A-Z_]+)\b")
});
static ENV: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?:process\.env\.|env::var(?:_os)?\("|os\.environ(?:\.get)?[\[(]["']|os\.getenv\(["']|os\.Getenv\(")([A-Z][A-Z0-9_]+)"#)
});
static THROWS: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:throw\s+new\s+|raise\s+)([A-Z]\w+)"));
static EMPTY: LazyLock<Regex> = LazyLock::new(|| regex(r"\breturn\s+(null|undefined|None|nil|false|NaN)\b"));
static RUST_ERROR: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:return\s+)?Err\(|\bbail!\(|\.ok_or"));
static DEPENDENCY: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\s*"?(@?[\w./-]+)"?\s*[:=]\s*[{"]"#));
static ASSUMED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?://|#|\*|--)\s*(.*\b(?:assum|we treat|treated as|by design|intentionally|note:)\w*.*)"));
static ROUNDING: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(Math\.(?:round|floor|ceil|trunc)|toFixed|ROUND_[A-Z_]+|\.round\(|\.floor\(|\.ceil\(|\bround\()"));

fn is_test(path: &str) -> bool {
    path.split(['/', '.', '_', '-']).any(|part| matches!(part, "test" | "tests" | "spec" | "__tests__"))
}

/// `maxRetries`, `MAX_RETRIES` and `max-retries` are one question.
fn question(name: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in name.chars() {
        if matches!(c, '_' | '-') || (c.is_uppercase() && lower) {
            out.push(' ');
        }
        if !matches!(c, '_' | '-') {
            out.extend(c.to_lowercase());
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `5_000` and `5 * 1000` are one answer.
fn number(text: &str) -> String {
    let product = text.split('*').map(|part| part.trim().replace('_', "").parse::<f64>()).try_fold(1.0, |total, part| part.map(|part| total * part));
    product.map_or_else(|_| text.to_owned(), |value| value.to_string())
}

/// Folders that hold no decision: what tools build, and what agents leave behind for themselves.
fn aside(name: &str) -> bool {
    const AGENTS: [&str; 18] = [
        "claude", "codex", "opencode", "gemini", "qwen", "pi", "kilo", "kilocode", "crush", "kimi", "goose", "codebuddy", "factory", "forge", "letta", "vibe", "grok", "junie",
    ];
    matches!(name, ".git" | "node_modules" | "target" | "__pycache__")
        || name.starts_with(".aider.")
        || name.strip_prefix('.').is_some_and(|name| AGENTS.contains(&name))
}

fn files(root: &Path) -> BTreeMap<String, String> {
    WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|entry| !entry.file_name().to_str().is_some_and(aside))
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let path = entry.path().strip_prefix(root).ok()?.to_string_lossy().into_owned();
            Some((path, std::fs::read_to_string(entry.path()).ok()?))
        })
        .collect()
}

fn added(before: &str, after: &str) -> String {
    let diff = TextDiff::from_lines(before, after);
    diff.iter_all_changes().filter(|change| change.tag() == ChangeTag::Insert).map(|change| change.to_string_lossy().into_owned()).collect()
}

/// The decisions one attempt made on top of `base`.
pub fn facts(base: &Path, dir: &Path) -> Facts {
    let before = files(base);
    let mut sets: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut numbers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut tests = false;
    for (path, text) in files(dir) {
        let old = before.get(&path);
        if old == Some(&text) || path.contains("lock") {
            continue;
        }
        let new = added(old.map_or("", String::as_str), &text);
        if new.trim().is_empty() {
            continue;
        }
        if is_test(&path) {
            tests = true;
            continue;
        }
        if old.is_none() {
            sets.entry("new files").or_default().insert(path.clone());
        }
        let name = path.rsplit('/').next().unwrap_or(&path);
        if matches!(name, "package.json" | "Cargo.toml" | "pyproject.toml") {
            let names = dependencies(&text).difference(&dependencies(old.map_or("", String::as_str))).cloned().collect::<Vec<_>>();
            sets.entry("new dependencies").or_default().extend(names);
            continue;
        }
        if matches!(name.rsplit('.').next(), Some("md" | "txt" | "json" | "toml" | "yml" | "yaml" | "css" | "svg")) {
            continue;
        }
        for line in new.lines() {
            if let Some(note) = ASSUMED.captures(line) {
                sets.entry("written assumptions").or_default().insert(note[1].trim().to_owned());
            }
        }
        for hit in NUMBER.captures_iter(&new).chain(DEFAULT.captures_iter(&new)) {
            let question = question(&hit[1]);
            // Counters start at zero everywhere; that decides nothing.
            let counter = matches!(&hit[2], "0" | "1") && question.split(' ').count() == 1;
            if question.len() > 1 && !counter {
                numbers.entry(question).or_default().insert(number(&hit[2]));
            }
        }
        let mut collect = |key, pattern: &Regex| sets.entry(key).or_default().extend(pattern.captures_iter(&new).map(|hit| hit[1].to_owned()));
        collect("status codes", &STATUS);
        collect("environment variables", &ENV);
        collect("rounding", &ROUNDING);
        let failure = sets.entry("on bad input or failure").or_default();
        failure.extend(THROWS.captures_iter(&new).map(|hit| format!("throws {}", &hit[1])));
        failure.extend(EMPTY.captures_iter(&new).map(|hit| format!("returns {}", &hit[1])));
        if RUST_ERROR.is_match(&new) {
            failure.insert("returns an error".into());
        }
    }
    let join = |set: BTreeSet<String>| set.into_iter().collect::<Vec<_>>().join(", ");
    let mut stated: Answers = sets.into_iter().filter(|(_, set)| !set.is_empty()).map(|(key, set)| (key.to_owned(), join(set))).collect();
    stated.insert("tests".into(), if tests { "added" } else { "none" }.into());
    Facts { stated, numbers }
}

fn dependencies(manifest: &str) -> BTreeSet<String> {
    let mut inside = false;
    let mut out = BTreeSet::new();
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') || trimmed.ends_with('{') && trimmed.contains(':') {
            inside = trimmed.to_lowercase().contains("dependencies");
            continue;
        }
        if trimmed.starts_with('}') {
            inside = false;
        }
        if let Some(hit) = DEPENDENCY.captures(line).filter(|_| inside) {
            out.insert(hit[1].to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(files: &[(&str, &str)]) -> Facts {
        let (base, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(base.path().join("old.js"), "const LIMIT = 9;\n").unwrap();
        std::fs::write(dir.path().join("old.js"), "const LIMIT = 9;\n").unwrap();
        for (path, text) in files {
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        facts(base.path(), dir.path())
    }

    fn numbers(facts: &Facts, name: &str) -> Vec<String> {
        facts.numbers[name].iter().cloned().collect()
    }

    #[test]
    fn what_an_agent_leaves_for_itself_is_no_decision() {
        let found = attempt(&[(".aider.chat.history.md", "hello\n"), ("retry.mjs", "export const TRIES = 3;\n")]);
        assert_eq!(found.stated["new files"], "retry.mjs");
        assert!(aside(".letta") && aside(".crush") && !aside(".github") && !aside("letta"));
    }

    #[test]
    fn reads_defaults_behind_settings() {
        let found = attempt(&[("a.ts", "const a = envInt(\"MAX_TRIES\", 5);\nconst b = Number(process.env.LOCK_MS ?? 15 * 60_000);\n")]);
        assert_eq!(numbers(&found, "max tries"), ["5"]);
        assert_eq!(numbers(&found, "lock ms"), ["900000"]);
    }

    #[test]
    fn reads_numbers_failures_and_statuses() {
        let found = attempt(&[("a.ts", "export const MAX_RETRIES = 3;\nfunction f(timeoutMs = 5 * 1000) {\n  let i = 0;\n  if (!x) throw new RangeError('x');\n  res.status(429);\n}\n")]);
        assert_eq!(numbers(&found, "max retries"), ["3"]);
        assert_eq!(numbers(&found, "timeout ms"), ["5000"]);
        assert_eq!(found.stated["on bad input or failure"], "throws RangeError");
        assert_eq!(found.stated["status codes"], "429");
        assert_eq!(found.stated["tests"], "none");
        assert!(!found.numbers.contains_key("i") && !found.numbers.contains_key("limit"), "only what the attempt added");
    }

    #[test]
    fn reads_new_dependencies() {
        let found = attempt(&[("package.json", "{\n  \"name\": \"x\",\n  \"dependencies\": {\n    \"zod\": \"4\"\n  }\n}\n"), ("a.test.js", "const N = 7;\n")]);
        assert_eq!(found.stated["new dependencies"], "zod");
        assert_eq!(found.stated["tests"], "added");
        assert!(found.numbers.is_empty(), "numbers in tests are not decisions");
    }
}

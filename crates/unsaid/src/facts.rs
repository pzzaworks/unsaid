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

// `MAX_RETRIES = 3  # why`, `timeoutMs: 5_000`, `limit: usize = 20`, `"retries": 3`, `tries := 3`,
// `const tries int = 3`, `lockMs = 900_000L`, `${TRIES:-3}`.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"\b([A-Za-z_][\w-]*)["']?(?:\s+(?:u?int|float)\d*)?\s*(?::\s*[A-Za-z_][\w<>]*\s*)?(?::=|:-|[:=])\s*(-?\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)(?:[uif](?:8|16|32|64|128|size)|[LlFfDdn])?\s*(?:[,;)}\]#\n]|//|/\*|$)"#,
    )
});
// `LOCK: Duration = Duration::from_secs(900)`, `.timeout(Duration.ofSeconds(30))`,
// `lock := 15 * time.Minute`, `lock = timedelta(minutes=15)`.
static DURATION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"\b([A-Za-z_][\w-]*)["']?\s*(?::\s*[A-Za-z_][\w:.]*\s*)?(?::=|[:=(])\s*(?:(?:\w+(?:::|\.))*Duration(?:::|\.)(?:from_|of)([A-Za-z]+)(?:_f32|_f64)?\((-?\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)\)|(-?\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)\s*\*\s*time\.([A-Z]\w+)|(?:\w+\.)?timedelta\((\w+)=(-?\d[\d_]*(?:\.\d+)?(?:\s*\*\s*\d[\d_]*)*)\))"#,
    )
});
/// `#[test]`, `#[tokio::test(flavor = "multi_thread")]`, `#[rstest]`.
static TEST: LazyLock<Regex> = LazyLock::new(|| regex(r"#\[(?:\w+::)*(?:test|rstest|test_case|wasm_bindgen_test)\b"));
static TEST_ONLY: LazyLock<Regex> = LazyLock::new(|| regex(r"^#\[cfg\((?:test|all\(test\b[^\]]*\))\)\]\s*"));
static MODULE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{$"));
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
static ASSUMES: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?://+|#|^\s*\*)\s*(.*\bassum(?:e|es|ed|ing|ption)\b.*)"));
// `catch (e) {}` and `catch { return null; }`, a comment inside or not.
static CAUGHT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"\bcatch\s*(?:\([^)]*\))?\s*\{\s*(?:(?://[^\n]*|/\*[^*]*\*/)\s*)*(?:return\s*(null|undefined|false|\[\]|\{\}|""|'')?\s*;?\s*)?\}"#)
});
static PROMISE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"\.catch\(\s*(?:\(\w*\)|\w+)\s*=>\s*(?:\{\s*\}|(null|undefined|false|\[\]|\(\{\}\)|""|''))\s*\)"#)
});
static EXCEPT: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?m)^[ \t]*except\b[^\n:]*:\s*(?:#[^\n]*\s*)*(?:pass\b|continue\b|return\s+(None|False|\[\]|\{\}|""|''))"#));
// `"httpx>=0.27"` in a list of a pyproject.toml.
static REQUIREMENT: LazyLock<Regex> = LazyLock::new(|| regex(r#""([A-Za-z][\w.-]*)(?:\[[^\]]*\])?\s*[<>=~!]=[^"]*""#));
static INSTALL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\b(?:(?:npm|pnpm|yarn|bun)\s+(?:add|install|i)|cargo\s+add|(?:uv|poetry)\s+add|pip3?\s+install)\b([^\n;&|]*)")
});

/// A number under the name the code gives it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pick {
    pub question: String,
    pub answer: String,
}

/// Every number a piece of code chose, with the line it stands on. An example
/// in a comment chooses nothing.
pub fn placed(code: &str) -> Vec<(Pick, usize)> {
    numbers(code).into_iter().filter(|(_, at)| !commented(code, *at)).map(|(pick, at)| (pick, code[..at].matches('\n').count() + 1)).collect()
}

/// Every number under a name, comments included.
pub fn picks(code: &str) -> Vec<Pick> {
    numbers(code).into_iter().map(|(pick, _)| pick).collect()
}

/// How many milliseconds a unit has, in the words of any language.
fn milliseconds(unit: &str) -> Option<f64> {
    Some(match unit.to_lowercase().as_str() {
        "nanos" | "nanosecond" | "nanoseconds" => 0.000_001,
        "micros" | "microsecond" | "microseconds" => 0.001,
        "ms" | "millis" | "millisecond" | "milliseconds" => 1.0,
        "s" | "sec" | "secs" | "second" | "seconds" => 1000.0,
        "mins" | "minute" | "minutes" => 60_000.0,
        "hour" | "hours" => 3_600_000.0,
        "day" | "days" => 86_400_000.0,
        "weeks" => 604_800_000.0,
        _ => return None,
    })
}

/// A name without the unit at its end, and that unit.
pub fn unit(question: &str) -> (&str, Option<&str>) {
    question.rsplit_once(' ').filter(|(_, last)| milliseconds(last).is_some()).map_or((question, None), |(name, last)| (name, Some(last)))
}

/// Whether this place is inside a comment.
fn commented(code: &str, at: usize) -> bool {
    // A block that opens a line and has not closed yet. `src/*` opens nothing.
    let opens = code[..at].match_indices("/*").filter(|(slash, _)| code[..*slash].lines().next_back().is_none_or(|line| code[..*slash].ends_with('\n') || line.trim().is_empty())).last();
    if opens.is_some_and(|(open, _)| !code[open..at].contains("*/")) {
        return true;
    }
    let start = code[..at].rfind('\n').map_or(0, |end| end + 1);
    let line = code[start..].lines().next().unwrap_or_default().trim_start();
    let before = &code[start..at];
    // `#[arg(default_value_t = 3)]` is code, and so is what follows `https://`.
    line.starts_with("* ") || (line.starts_with('#') && !line.starts_with("#[")) || before.match_indices("//").any(|(slashes, _)| !before[..slashes].ends_with(':'))
}

fn numbers(code: &str) -> Vec<(Pick, usize)> {
    let mut out = Vec::new();
    let mut spans = Vec::new();
    for hit in DURATION.captures_iter(code) {
        // `Some(` and `new(` around a time are no name for it, and how long a
        // loop sleeps between two looks is no rule.
        let name = question(&hit[1]);
        let [value, size] = [(3, 2), (4, 5), (7, 6)].into_iter().find_map(|(value, size)| Some([hit.get(value)?.as_str(), hit.get(size)?.as_str()])).unwrap_or_default();
        let amount = number(value).parse::<f64>().ok().zip(milliseconds(size)).map(|(value, size)| value * size);
        if let Some(amount) = amount.filter(|_| !matches!(name.as_str(), "some" | "ok" | "new" | "from" | "return" | "sleep")) {
            spans.push(hit.get(0).map(|all| all.range()).unwrap_or_default());
            let question = format!("{} ms", unit(&name).0);
            out.push((Pick { question, answer: amount.to_string() }, hit.get(1).map_or(0, |name| name.start())));
        }
    }
    let hits = NUMBER.captures_iter(code).chain(DEFAULT.captures_iter(code));
    out.extend(hits.filter_map(|hit| {
        let question = question(&hit[1]);
        // Counters start at zero everywhere; that decides nothing.
        let counter = matches!(&hit[2], "0" | "1") && question.split(' ').count() == 1;
        let at = hit.get(1)?.start();
        // `timedelta(minutes=15)` is one time, not also a number of minutes.
        let new = !spans.iter().any(|span: &std::ops::Range<usize>| span.contains(&at));
        (question.len() > 1 && !counter && new).then(|| (Pick { question, answer: number(&hit[2]) }, at))
    }));
    out.sort_by_key(|(_, at)| *at);
    out
}

/// Code that meets an error and hides it, with what it does instead and where.
pub fn hidden_failures(code: &str) -> Vec<(String, usize)> {
    let hits = CAUGHT.captures_iter(code).chain(PROMISE.captures_iter(code)).chain(EXCEPT.captures_iter(code));
    let mut out: Vec<(String, usize)> = hits
        .filter_map(|hit| {
            let does = hit.get(1).map_or_else(|| "ignored".to_owned(), |value| format!("returns {}", value.as_str().trim_matches(['(', ')'])));
            Some((does, code[..hit.get(0)?.start()].matches('\n').count() + 1))
        })
        .collect();
    out.sort_by_key(|(_, line)| *line);
    out
}

/// Comments in which the code says that it assumes something.
pub fn assumptions(code: &str) -> Vec<(String, usize)> {
    code.lines().enumerate().filter_map(|(at, line)| Some((ASSUMES.captures(line)?[1].trim().to_owned(), at + 1))).collect()
}

pub fn is_manifest(path: &str) -> bool {
    matches!(path.rsplit('/').next(), Some("package.json" | "Cargo.toml" | "pyproject.toml"))
}

/// Packages a manifest takes from outside, each with its line.
pub fn packages(manifest: &str) -> BTreeMap<String, usize> {
    let own = |line: &str| ["workspace", "path =", "file:", "link:"].iter().any(|mark| line.contains(mark));
    let names = dependencies(manifest);
    let mut out = BTreeMap::new();
    for (at, line) in manifest.lines().enumerate() {
        if let Some(name) = DEPENDENCY.captures(line).map(|hit| hit[1].to_owned()).filter(|name| names.contains(name) && !own(line)) {
            out.entry(name).or_insert(at + 1);
        }
        // `dependencies = ["httpx>=0.27"]` in a pyproject.toml.
        for hit in REQUIREMENT.captures_iter(line).filter(|_| !line.contains(" = {")) {
            out.entry(hit[1].to_owned()).or_insert(at + 1);
        }
    }
    out
}

/// The packages a shell command installs into a project.
pub fn installs(command: &str) -> Vec<String> {
    const VALUED: [&str; 11] = ["-F", "--filter", "--features", "-p", "--package", "-C", "--prefix", "--dir", "--cwd", "--index-url", "--group"];
    let mut out = Vec::new();
    for hit in INSTALL.captures_iter(command) {
        let mut words = hit[1].split_whitespace();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                if VALUED.contains(&word) {
                    words.next();
                }
                continue;
            }
            let word = word.trim_matches(['"', '\'']);
            let bare = match word.char_indices().skip(1).find(|(_, c)| matches!(c, '@' | '<' | '>' | '=' | '~' | '!' | '[')) {
                Some((at, _)) => &word[..at],
                None => word,
            };
            let named = bare.starts_with('@') || !bare.contains('/');
            if named && !bare.starts_with('.') && bare.chars().all(|c| c.is_ascii_alphanumeric() || "@/-_.".contains(c)) && !bare.is_empty() {
                out.push(bare.to_owned());
            }
        }
    }
    out
}

/// Whether a file holds code that decides something, rather than text or a test.
pub fn is_code(path: &str) -> bool {
    !is_test(path) && !is_lockfile(path) && !is_text(path)
}

/// `Cargo.lock` and `package-lock.json`, but not `lockout.ts`.
fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.contains(".lock") || name.contains("-lock.")
}

fn is_text(name: &str) -> bool {
    matches!(name.rsplit('.').next(), Some("md" | "txt" | "json" | "toml" | "yml" | "yaml" | "css" | "svg"))
}

/// Whether a piece of code holds a test of its own.
pub fn holds_test(code: &str) -> bool {
    TEST.is_match(code)
}

/// The code with its Rust test modules left blank, so that every line keeps
/// its number.
pub fn outside_tests(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut marked = false;
    // The line that closes the module: a brace as far in as the module starts.
    let mut end: Option<String> = None;
    for line in code.lines() {
        let marker = TEST_ONLY.find(line.trim()).map_or(0, |marker| marker.end());
        let text = &line.trim()[marker..];
        marked |= marker > 0;
        if end.is_none() && marked && MODULE.is_match(text) {
            end = Some(format!("{}}}", &line[..line.len() - line.trim_start().len()]));
        }
        marked &= text.starts_with("#[") || text.is_empty();
        match &end {
            None => out.push_str(line),
            // `} // mod tests` closes it too.
            Some(brace) if line.strip_prefix(brace.as_str()).is_some_and(|rest| rest.trim().is_empty() || rest.trim_start().starts_with("//")) => end = None,
            Some(_) => {}
        }
        out.push('\n');
    }
    out
}

pub fn is_test(path: &str) -> bool {
    let test = |word: &str| matches!(word, "test" | "tests" | "spec" | "specs" | "__tests__");
    // `LoginTest.java`; a `SpeedTest.tsx` may well be a part of the product.
    let joined = [".java", ".kt", ".cs", ".swift", ".scala", ".php", ".groovy"].iter().any(|end| path.ends_with(end));
    path.split(['/', '.', '_', '-']).any(|part| test(&part.to_lowercase()) || (joined && question(part).split(' ').any(test)))
}

/// `maxRetries`, `MAX_RETRIES` and `max-retries` are one question.
pub fn question(name: &str) -> String {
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
pub fn number(text: &str) -> String {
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
        // A result may lie in a folder that the repository around it ignores.
        .parents(false)
        .require_git(false)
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

/// What code decides, each with how often it says so.
#[derive(Default)]
struct Tally {
    picks: BTreeMap<Pick, i64>,
    stated: BTreeMap<(&'static str, String), i64>,
}

impl Tally {
    /// Adds what `code` decides, or takes it away again.
    fn count(&mut self, code: &str, by: i64) {
        let code = &outside_tests(code);
        for pick in picks(code) {
            *self.picks.entry(pick).or_default() += by;
        }
        let mut state = |key, what: String| *self.stated.entry((key, what)).or_default() += by;
        code.lines().filter_map(|line| ASSUMED.captures(line)).for_each(|note| state("written assumptions", note[1].trim().to_owned()));
        for (key, pattern) in [("status codes", &STATUS), ("environment variables", &ENV), ("rounding", &ROUNDING)] {
            pattern.captures_iter(code).for_each(|hit| state(key, hit[1].to_owned()));
        }
        let failure = "on bad input or failure";
        THROWS.captures_iter(code).for_each(|hit| state(failure, format!("throws {}", &hit[1])));
        EMPTY.captures_iter(code).for_each(|hit| state(failure, format!("returns {}", &hit[1])));
        RUST_ERROR.find_iter(code).for_each(|_| state(failure, "returns an error".into()));
    }
}

/// The decisions one attempt made on top of `base`. Code that only moved, was
/// wrapped in a loop or went to another file decides nothing anew, so what
/// counts is what the whole project says more often than before.
pub fn facts(base: &Path, dir: &Path) -> Facts {
    let (before, after) = (files(base), files(dir));
    let mut sets: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut tally = Tally::default();
    let mut tests = false;
    for (path, text) in &after {
        let old = before.get(path).map(String::as_str);
        if old == Some(text) || is_lockfile(path) {
            continue;
        }
        let written = added(old.unwrap_or_default(), text);
        tests |= holds_test(&written) || (is_test(path) && !written.trim().is_empty());
        if is_test(path) {
            continue;
        }
        if old.is_none() && !outside_tests(text).trim().is_empty() {
            sets.entry("new files").or_default().insert(path.clone());
        }
        if is_manifest(path) {
            let names = dependencies(text).difference(&dependencies(old.unwrap_or_default())).cloned().collect::<Vec<_>>();
            sets.entry("new dependencies").or_default().extend(names);
        } else if is_code(path) {
            tally.count(text, 1);
            tally.count(old.unwrap_or_default(), -1);
        }
    }
    let gone = before.iter().filter(|(path, _)| !after.contains_key(*path) && is_code(path));
    gone.for_each(|(_, text)| tally.count(text, -1));
    for ((key, what), _) in tally.stated.into_iter().filter(|(_, count)| *count > 0) {
        sets.entry(key).or_default().insert(what);
    }
    let mut numbers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (pick, _) in tally.picks.into_iter().filter(|(_, count)| *count > 0) {
        numbers.entry(pick.question).or_default().insert(pick.answer);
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

    #[test]
    fn an_example_in_a_comment_is_no_choice() {
        let code = "/**\n * new Queue({retry: 2, timeout: 5000})\n */\n# limit = 7\n// size = 9\nf(); // depth: 4\n#[arg(default_value_t = 3)]\nconst u = \"https://a.b\"; const maxTries = 6;\n";
        let found: Vec<String> = placed(code).into_iter().map(|(pick, line)| format!("{} {} {line}", pick.question, pick.answer)).collect();
        assert_eq!(found, ["default value t 3 7", "max tries 6 8"]);
        // A block without a star on every line, and code behind a closed one.
        let code = "\t/**\n\tExample:\n\tky({failureThreshold: 3})\n\t*/\n\tresetTimeout = 9;\n/* why */ const maxHosts = 4;\nglob(\"src/*\"); const maxFiles = 8;\n";
        let found: Vec<String> = placed(code).into_iter().map(|(pick, line)| format!("{} {} {line}", pick.question, pick.answer)).collect();
        assert_eq!(found, ["reset timeout 9 5", "max hosts 4 6", "max files 8 7"]);
    }

    #[test]
    fn hidden_errors_are_found_and_handled_ones_are_not() {
        let hidden = hidden_failures("try { a() } catch (e) {}\ntry { b() } catch {\n  // gone\n  return null;\n}\nc().catch(() => []);\ntry { d() } catch (e) { log(e); }\n");
        assert_eq!(hidden, [("ignored".into(), 1), ("returns null".into(), 2), ("returns []".into(), 6)]);
        assert_eq!(hidden_failures("try:\n    a()\nexcept KeyError:\n    pass\nexcept ValueError as e:\n    raise X from e\n"), [("ignored".into(), 3)]);
    }

    #[test]
    fn installed_packages_are_named_without_versions_and_flags() {
        assert_eq!(installs("cd web && pnpm --version; pnpm add -D zod@4 @scope/kit@1.2 --filter web && npm install"), ["zod", "@scope/kit"]);
        assert_eq!(installs("cargo add serde --features derive; pip install \"httpx>=0.27\" ./local"), ["serde", "httpx"]);
    }

    #[test]
    fn a_manifest_lists_what_comes_from_outside() {
        let cargo = "[dependencies]\nregex = \"1\"\nown = { path = \"../own\" }\n[package]\nname = \"x\"\n";
        assert_eq!(packages(cargo), BTreeMap::from([("regex".into(), 2)]));
        assert_eq!(packages("[project]\ndependencies = [\n  \"httpx>=0.27\",\n]\n"), BTreeMap::from([("httpx".into(), 3)]));
    }

    #[test]
    fn only_test_modules_are_left_blank() {
        let kept = |code: &str| outside_tests(code).lines().filter(|line| !line.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        for start in ["#[cfg(test)]\nmod tests {", "#[cfg(test)] mod tests {", "#[cfg(all(test, feature = \"std\"))]\nmod tests {", "#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod fakes {"] {
            for end in ["}", "} // mod tests"] {
                let left = kept(&format!("{start}\n    const MAX_FAKES: u8 = 3;\n{end}\nconst MAX_JOBS: u8 = 4;\n"));
                assert!(left.last().is_some_and(|line| line.contains("MAX_JOBS")) && !left.concat().contains("FAKES"), "{start} {end}: {left:?}");
            }
        }
        assert!(kept("#[cfg(not(test))]\nmod real {\n    const MAX: u8 = 3;\n}\n").concat().contains("MAX"));
    }

    #[test]
    fn a_test_counts_whatever_its_attribute_is() {
        for attribute in ["test", "tokio::test(flavor = \"multi_thread\")", "rstest"] {
            assert!(holds_test(&format!("#[{attribute}]\nfn works() {{}}")), "{attribute}");
        }
        assert!(!holds_test("#[cfg(test)]"));
        let found = attempt(&[("tests.rs", "#[cfg(test)]\nmod tests {\n    #[quickcheck]\n    fn works() {}\n}\n")]);
        assert_eq!(found.stated["tests"], "added");
    }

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
    fn reads_numbers_the_way_each_language_writes_them() {
        let read = |code: &str| placed(code).into_iter().map(|(pick, _)| format!("{} {}", pick.question, pick.answer)).collect::<Vec<_>>();
        assert_eq!(read("MAX_ATTEMPTS = 5  # per account\nLOCK_SECONDS = 15 * 60  # 15 minutes\nSETTINGS = {\"max_retries\": 3, 'timeout': 30}\n"), ["max attempts 5", "lock seconds 900", "max retries 3", "timeout 30"]);
        assert_eq!(read("const maxTries = 5 // per account\nconst lockMs = 900000 /* why */\n"), ["max tries 5", "lock ms 900000"]);
        assert_eq!(read("const maxAttempts int = 5\nmaxTries := 7\nlockFor := 15 * time.Minute\n"), ["max attempts 5", "max tries 7", "lock for ms 900000"]);
        assert_eq!(read("const LOCK: Duration = Duration::from_secs(900);\nconst MAX_BYTES: u64 = 5_000u64;\n"), ["lock ms 900000", "max bytes 5000"]);
        assert_eq!(read("private static final long LOCK_MS = 900_000L;\nDuration TIMEOUT = Duration.ofSeconds(30);\n"), ["lock ms 900000", "timeout ms 30000"]);
        assert_eq!(read("WINDOW = timedelta(minutes=15)\nLOCK_SECONDS = timedelta(hours=1)\n"), ["window ms 900000", "lock ms 3600000"]);
        assert_eq!(read("MAX=\"${MAX_TRIES:-5}\"\n"), ["max tries 5"]);
        assert_eq!(read("client.timeout(std::time::Duration::from_secs(30));\nstd::thread::sleep(std::time::Duration::from_millis(100));\n"), ["timeout ms 30000"]);
        assert!(read("if (tries == 5) {}\nlet n = 5px;\nlet v = 1.2.3;\nlet total = 5 + x;\n").is_empty());
    }

    #[test]
    fn code_that_only_moved_decides_nothing() {
        let own = "  if (!req.id) return res.status(404).end();\n  const key = process.env.API_KEY;\n  const maxTries = 5;\n  throw new TypeError('no');\n";
        let (base, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(base.path().join("a.js"), own).unwrap();
        std::fs::write(base.path().join("b.js"), own).unwrap();
        // One file wraps it in a loop, the other one has another name.
        std::fs::write(dir.path().join("a.js"), format!("for (;;) {{\n{}}}\nconst lockMs = 9000;\n", own.replace("  ", "    "))).unwrap();
        std::fs::write(dir.path().join("c.js"), own).unwrap();
        let found = facts(base.path(), dir.path());
        assert_eq!(found.stated.keys().collect::<Vec<_>>(), ["new files", "tests"]);
        assert_eq!(found.numbers.keys().collect::<Vec<_>>(), ["lock ms"]);
    }

    #[test]
    fn knows_a_test_by_its_folder_or_its_class() {
        assert!(["Tests/AppTests/Login.swift", "App.Tests/Login.cs", "src/LoginTest.java", "a.spec.ts", "tests/x.rs"].iter().all(|path| is_test(path)));
        assert!(!["src/SpeedTest.tsx", "src/latest.ts", "contest/a.rs", "src/Attestation.java"].iter().any(|path| is_test(path)));
    }

    #[test]
    fn a_lockout_is_not_a_lockfile() {
        assert!(is_code("src/lockout.ts") && is_code("lock.rs"));
        assert!(!is_code("Cargo.lock") && !is_code("web/pnpm-lock.yaml") && !is_code("bun.lockb"));
    }

    #[test]
    fn reads_new_dependencies() {
        let found = attempt(&[("package.json", "{\n  \"name\": \"x\",\n  \"dependencies\": {\n    \"zod\": \"4\"\n  }\n}\n"), ("a.test.js", "const N = 7;\n")]);
        assert_eq!(found.stated["new dependencies"], "zod");
        assert_eq!(found.stated["tests"], "added");
        assert!(found.numbers.is_empty(), "numbers in tests are not decisions");
    }
}

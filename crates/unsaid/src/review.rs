//! Reads one finished session: which values in the code came from you, which
//! were in the project already, and which the agent picked by itself.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::{Action, EventKind, Session, actions};
use anyhow::Context;
use regex::Regex;
use serde::Serialize;

use crate::facts::{self, Pick};
use crate::split::said;

/// The file in a repository that holds the decisions you already made.
const SETTLED: &str = ".unsaid";

/// What sort of decision a choice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A number under a name.
    Value,
    /// A package the project did not have.
    Package,
    /// An error that is caught and hidden.
    Failure,
    /// Something the code says it takes for granted.
    Assumption,
}

/// A decision the agent put into the code without having it from anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub kind: Kind,
    pub question: String,
    pub answer: String,
    /// The answer in words, where the name gives a unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
    pub file: String,
    pub line: usize,
    /// The agent named it in a message after it wrote it.
    pub mentioned: bool,
    /// What you decided earlier, when the code says something else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled: Option<String>,
    /// The name says that this is a rule rather than a detail.
    pub rule: bool,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.kind {
            Kind::Value => write!(f, "{} = {}", self.question, self.answer)?,
            Kind::Package => write!(f, "new {}", self.question)?,
            Kind::Failure if self.answer == "ignored" => write!(f, "an error is ignored")?,
            Kind::Failure => write!(f, "an error {}", self.answer)?,
            Kind::Assumption => write!(f, "{}", self.answer)?,
        }
        self.meaning.as_ref().map_or(Ok(()), |meaning| write!(f, " ({meaning})"))
    }
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub agent: String,
    pub session: String,
    pub at: Option<String>,
    pub choices: Vec<Choice>,
    /// How many values came from your messages or instruction files.
    pub told: usize,
    /// How many were in the project or in something the agent looked up.
    pub read: usize,
    /// Whether the session wrote a test beside the code.
    pub tested: bool,
}

/// Names of limits, times and money: values that change what users meet.
fn limits(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "max", "min", "maximum", "minimum", "limit", "limits", "timeout", "ttl", "retry", "retries", "attempt", "attempts", "tries", "window", "expiry", "expires", "expiration", "lock", "lockout",
        "rate", "fee", "fees", "tax", "price", "discount", "delay", "interval", "backoff", "threshold", "quota", "budget", "cost", "concurrency", "batch", "cooldown", "grace", "retention", "age",
        "rounds", "iterations", "deadline", "capacity", "tolerance",
    ];
    WORDS.contains(&word)
}

/// Words that say how a value is measured, but not what it is for.
fn measures(word: &str) -> bool {
    matches!(word, "length" | "size" | "duration" | "days" | "hours" | "minutes" | "seconds" | "ms")
}

/// Whether the name says that the value is a rule. `size` alone may be of
/// anything, and `icon size` is a matter of looks. `avatar size bytes` and
/// `text length` are not.
fn rule(question: &str) -> bool {
    const LOOKS: &[&str] = &[
        "animation", "avatar", "border", "corner", "dash", "dot", "fade", "font", "glyph", "icon", "label", "line", "logo", "marker", "shadow", "stagger",
        "stroke", "text", "tick", "transition",
    ];
    let words = || question.split(' ');
    let has = |list: &[&str]| words().any(|word| list.contains(&word));
    let looks = has(LOOKS) && !has(&["bytes", "kb", "mb", "gb", "days", "hours", "minutes"]) && !(has(&["text", "label"]) && has(&["length"]));
    words().any(limits) || (words().any(measures) && words().count() > 1 && !looks)
}

/// `900000` under a name in milliseconds, as an amount and a unit.
fn amounts(pick: &Pick) -> Vec<(f64, &'static [&'static str])> {
    const TIME: [(f64, &[&str]); 5] = [
        (86400.0, &["day", "days", "d"]),
        (3600.0, &["hour", "hours", "hr", "hrs", "h"]),
        (60.0, &["minute", "minutes", "min", "mins", "m"]),
        (1.0, &["second", "seconds", "sec", "secs", "s"]),
        (0.001, &["millisecond", "milliseconds", "ms"]),
    ];
    const BYTES: [(f64, &[&str]); 3] = [(1_073_741_824.0, &["gb", "gib"]), (1_048_576.0, &["mb", "mib"]), (1024.0, &["kb", "kib"])];
    let Ok(value) = pick.answer.parse::<f64>() else { return Vec::new() };
    let last = pick.question.split(' ').next_back().unwrap_or_default();
    let base = match last {
        "ms" | "millis" | "milliseconds" => Some(0.001),
        "s" | "sec" | "secs" | "seconds" => Some(1.0),
        "minutes" | "mins" => Some(60.0),
        "hours" => Some(3600.0),
        "days" => Some(86400.0),
        // `TIMEOUT = 5000` leaves the unit open, and is milliseconds or seconds.
        _ => None,
    };
    let whole = |amount: f64| amount >= 1.0 && (amount - amount.round()).abs() < 1e-9;
    let mut out = Vec::new();
    let time = |base: f64, out: &mut Vec<(f64, &'static [&'static str])>| {
        out.extend(TIME.iter().map(|(size, names)| (value * base / size, *names)).filter(|(amount, _)| whole(*amount)));
    };
    if let Some(base) = base {
        time(base, &mut out);
    } else if pick.question.split(' ').any(|word| limits(word) || measures(word)) {
        time(1.0, &mut out);
        time(0.001, &mut out);
        out.extend(BYTES.iter().map(|(size, names)| (value / size, *names)).filter(|(amount, _)| whole(*amount)));
    }
    out
}

fn meaning(pick: &Pick) -> Option<String> {
    let last = pick.question.split(' ').next_back()?;
    if !matches!(last, "ms" | "millis" | "milliseconds" | "s" | "sec" | "secs" | "seconds") {
        return None;
    }
    let (amount, names) = amounts(pick).into_iter().next()?;
    // "250 ms" needs no "250 milliseconds" beside it.
    if amount.to_string() == pick.answer {
        return None;
    }
    Some(format!("{amount} {}", if amount == 1.0 { names[0] } else { names.get(1).unwrap_or(&names[0]) }))
}

static AMOUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)[\s-]*([a-z]+)").expect("a valid pattern"));

static SPACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{1,3}(?:\s\d{3})+\b").expect("a valid pattern"));

/// Whether the words around a number are about what the name is about.
fn about(around: &str, question: &str) -> bool {
    const SAME: [&[&str]; 4] = [
        &["attempt", "attempts", "try", "tries", "retry", "retries", "retried", "failure", "failures", "failed", "fails", "times", "wrong"],
        &["max", "maximum", "limit", "limits", "most", "up", "cap", "than"],
        &["min", "minimum", "least"],
        &["concurrency", "concurrent", "parallel", "workers", "jobs", "once"],
    ];
    around.split(|c: char| !c.is_alphanumeric()).filter(|word| word.len() > 1).any(|word| {
        question.split(' ').any(|own| {
            let stem = own.len().min(word.len()) >= 4 && own.bytes().zip(word.bytes()).take_while(|(a, b)| a == b).count() >= 4;
            own == word || stem || SAME.iter().any(|group| group.contains(&own) && group.contains(&word))
        })
    })
}

/// How a text has to give a value for it to count.
#[derive(Clone, Copy, PartialEq)]
enum Trust {
    /// The request itself: any number in it may be the answer.
    Bare,
    /// Any other text: "5 files" says nothing about how many attempts.
    Near,
}

/// A message, made ready once to be searched for many values.
#[derive(Default)]
pub struct Prose {
    lower: String,
    /// Without the separators in `5,000`, `5_000` and `5 000`.
    plain: String,
    amounts: Vec<(f64, String)>,
}

impl Prose {
    pub fn new(text: &str) -> Self {
        let lower = text.to_lowercase();
        let mut plain = lower.replace(['_', ','], "");
        // "400 413" can be two numbers, so the text also stays as it was.
        let joined = SPACED.replace_all(&plain, |hit: &regex::Captures| hit[0].split_whitespace().collect::<String>()).into_owned();
        if joined != plain {
            plain = format!("{plain}\n{joined}");
        }
        let amounts = AMOUNT.captures_iter(&plain).filter_map(|hit| Some((hit[1].parse().ok()?, hit[2].to_owned()))).collect();
        Self { lower, plain, amounts }
    }

    /// Whether this request gives the value, in digits, words or a unit.
    pub fn answers(&self, pick: &Pick) -> bool {
        gives(self, pick, Trust::Bare)
    }
}

/// What the project settled for this question. `lock = 15 minutes` is about
/// `lock ms` too.
fn settlement<'a>(settled: &'a BTreeMap<String, String>, question: &str) -> Option<(&'a str, &'a String)> {
    let exact = settled.get_key_value(question);
    let name = facts::unit(question).0;
    exact.or_else(|| settled.iter().find(|(other, _)| facts::unit(other).0 == name)).map(|(question, answer)| (question.as_str(), answer))
}

/// Whether a value is what was settled, in whatever words: `5`, `five`,
/// `900000 (15 minutes)` or `15 minutes`.
fn keeps(pick: &Pick, question: &str, answer: &str) -> bool {
    let unit = facts::unit(question).1.filter(|_| question != pick.question && answer.parse::<f64>().is_ok());
    let prose = Prose::new(&unit.map_or_else(|| answer.to_owned(), |unit| format!("{answer} {unit}")));
    let wanted = amounts(pick);
    // A unit in the answer decides: 15 milliseconds are not "15 minutes".
    let timed = |unit: &str| ["s", "m", "h", "d", "ms", "kb", "mb", "gb", "kib", "mib", "gib"].contains(&unit) || ["sec", "min", "hour", "hr", "day", "milli"].iter().any(|start| unit.starts_with(start));
    if !wanted.is_empty() && prose.amounts.iter().any(|(_, unit)| timed(unit)) {
        return prose.amounts.iter().any(|(amount, unit)| wanted.iter().any(|(value, names)| (value - amount).abs() < 1e-9 && names.contains(&unit.as_str())));
    }
    pick.answer == answer || prose.answers(pick)
}

/// Up to `reach` characters on both sides of a place in the text.
fn around(text: &str, from: usize, to: usize, reach: usize) -> &str {
    let start = text[..from].char_indices().rev().take(reach).last().map_or(from, |(at, _)| at);
    let end = text[to..].char_indices().nth(reach).map_or(text.len(), |(at, _)| to + at);
    &text[start..end]
}

/// The numbers people write out, each at its own place.
pub const WORDS: [&str; 13] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];

/// Whether prose gives this value, as a digit, a word or an amount with a unit.
fn gives(prose: &Prose, pick: &Pick, trust: Trust) -> bool {
    const AROUND: usize = 48;
    let plain = &prose.plain;
    let holds = |needle: &str| {
        said(plain, needle)
            && (trust == Trust::Bare
                || plain.match_indices(needle).any(|(at, _)| {
                    let near = around(plain, at, at + needle.len(), AROUND);
                    said(near, needle) && about(near, &pick.question)
                }))
    };
    if holds(&pick.answer.to_lowercase()) || pick.answer.parse::<usize>().ok().and_then(|value| WORDS.get(value)).is_some_and(|word| holds(word)) {
        return true;
    }
    let wanted = amounts(pick);
    !wanted.is_empty()
        && prose.amounts.iter().any(|(amount, unit)| wanted.iter().any(|(value, names)| (value - amount).abs() < 1e-9 && names.contains(&unit.as_str())))
}

/// Whether the agent told you about a choice in this message.
fn mentions(prose: &Prose, kind: Kind, pick: &Pick) -> bool {
    let any = |words: &[&str]| words.iter().any(|word| prose.lower.contains(word));
    match kind {
        Kind::Value => gives(prose, pick, Trust::Near),
        Kind::Package => said(&prose.lower, package(pick)),
        Kind::Failure => any(&["error", "fail", "exception"]) && any(&["ignor", "swallow", "silent", "suppress", "fall back", "falls back", "returns null", "returns none", "returns false"]),
        Kind::Assumption => any(&["assum"]),
    }
}

/// A package is asked about under its own name, as it is written.
fn package(pick: &Pick) -> &str {
    pick.question.strip_prefix("package ").unwrap_or(&pick.question)
}

/// The manifest an install run in `cwd` writes to, with `cd web` followed.
fn manifests(repo: &Path, cwd: &Path, command: &str) -> Vec<String> {
    let moved = command.split(['&', ';', '\n']).filter_map(|part| part.trim().strip_prefix("cd ")).map(|dir| cwd.join(dir.trim().trim_matches(['"', '\''])));
    let starts = moved.chain([cwd.to_path_buf()]);
    let dirs = starts.flat_map(|dir| dir.ancestors().map(Path::to_path_buf).collect::<Vec<_>>()).filter(|dir| dir.starts_with(repo));
    dirs.flat_map(|dir| ["package.json", "Cargo.toml", "pyproject.toml"].map(|name| dir.join(name)))
        .filter(|file| file.is_file())
        .filter_map(|file| relative(repo, cwd, &file.to_string_lossy()))
        .collect()
}

/// Whether a tool's answer held this value under a name that is about the same.
/// `max width` and `max tries` share a word and have nothing in common.
fn shows(found: &[Pick], pick: &Pick) -> bool {
    const MEASURES: [&str; 20] =
        ["max", "min", "maximum", "minimum", "limit", "default", "size", "count", "number", "total", "value", "ms", "seconds", "minutes", "hours", "days", "bytes", "kb", "mb", "gb"];
    let words: HashSet<&str> = pick.question.split(' ').collect();
    found.iter().filter(|other| other.answer == pick.answer).any(|other| {
        let theirs: HashSet<&str> = other.question.split(' ').collect();
        theirs.intersection(&words).any(|word| !MEASURES.contains(word)) || theirs.is_subset(&words) || words.is_subset(&theirs)
    })
}

/// `path` as seen from the repository root, when it lies inside it.
fn relative(repo: &Path, cwd: &Path, path: &str) -> Option<String> {
    if path.contains('$') {
        return None;
    }
    let absolute = match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()?.join(rest),
        None => cwd.join(path),
    };
    let mut clean = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    Some(clean.strip_prefix(repo).ok()?.to_string_lossy().into_owned())
}

/// The instruction files an agent is given before the first message.
pub fn instructions(repo: &Path) -> Vec<String> {
    ["CLAUDE.md", "AGENTS.md", "GEMINI.md", ".cursorrules", ".github/copilot-instructions.md"].iter().filter_map(|name| std::fs::read_to_string(repo.join(name)).ok()).collect()
}

#[derive(Clone, Copy)]
enum From {
    You,
    Project,
    Agent { mentioned: bool },
}

/// Every event of a conversation and its subagents, in the order it happened.
/// The flag marks a subagent's, whose orders came from the agent, not from you.
fn timeline<'a>(session: &'a Session, side: &'a [Session]) -> Vec<(&'a Session, usize, bool)> {
    let mut all = Vec::new();
    for (own, sub) in [(session, false)].into_iter().chain(side.iter().map(|own| (own, true))) {
        let mut at = None;
        for (index, event) in own.events.iter().enumerate() {
            at = event.at.as_deref().or(at);
            all.push((at, own, index, sub));
        }
    }
    if !side.is_empty() {
        all.sort_by(|a, b| a.0.cmp(&b.0));
    }
    all.into_iter().map(|(_, own, index, sub)| (own, index, sub)).collect()
}

/// Whether an edit stands nowhere but in a Rust test module of its file.
fn only_in_tests(file: &Path, added: &str) -> bool {
    let added = added.trim();
    // Text that brings a module of its own may bring other code as well.
    let part = !added.is_empty() && file.extension().is_some_and(|ending| ending == "rs") && facts::outside_tests(added).trim_end() == added;
    part && std::fs::read_to_string(file).is_ok_and(|code| code.contains(added) && !facts::outside_tests(&code).contains(added))
}

/// Everything a piece of code decided, without a line.
fn decided(code: &str) -> Vec<(Kind, Pick)> {
    placed(code).into_iter().map(|(kind, pick, _)| (kind, pick)).collect()
}

fn placed(code: &str) -> Vec<(Kind, Pick, usize)> {
    let named = |kind, question: &str| {
        let question = question.to_owned();
        move |(answer, line)| (kind, Pick { question: question.clone(), answer }, line)
    };
    let mut out: Vec<_> = facts::placed(code).into_iter().map(|(pick, line)| (Kind::Value, pick, line)).collect();
    out.extend(facts::hidden_failures(code).into_iter().map(named(Kind::Failure, "on error")));
    out.extend(facts::assumptions(code).into_iter().map(named(Kind::Assumption, "assumption")));
    out
}

/// Reads one session with its subagents. `None` when nothing it decided is still in the code.
pub fn review(session: &Session, side: &[Session], repo: &Path, given: &[String], settled: &BTreeMap<String, String>) -> Option<Review> {
    let mut told: Vec<Prose> = given.iter().map(|text| Prose::new(text)).collect();
    // What you asked for last. Its numbers count even far from a matching word.
    let mut asked = Prose::default();
    let mut looked: Vec<Vec<Pick>> = Vec::new();
    // Tool answers nobody had to look into yet. Most conversations never write here.
    let mut unread: Vec<&str> = Vec::new();
    // Packages a manifest already had when the agent read it.
    let mut had: BTreeSet<String> = BTreeSet::new();
    let mut found: BTreeMap<(String, Kind, Pick), From> = BTreeMap::new();
    let mut tested = false;
    for (own, at, sub) in timeline(session, side) {
        match &own.events[at].kind {
            EventKind::User(text) if !sub => {
                told.push(std::mem::replace(&mut asked, Prose::new(text)));
            }
            EventKind::Result { text, .. } => unread.push(text),
            EventKind::Agent(text) if !sub && !found.is_empty() => {
                let prose = Prose::new(text);
                for ((_, kind, pick), from) in &mut found {
                    if let From::Agent { mentioned } = from {
                        *mentioned |= mentions(&prose, *kind, pick);
                    }
                }
            }
            EventKind::User(_) | EventKind::Agent(_) | EventKind::Compaction => {}
            EventKind::Call { name, input, .. } => {
                let done = actions(name, input);
                // A refused write put nothing in the file. A script may write
                // first and fail later, so its writes still count.
                let script = done.iter().any(|action| matches!(action, Action::Shell { .. }));
                if !script && own.result_of(at).is_some_and(|(_, error)| error) {
                    continue;
                }
                let cwd = own.cwd_at(at).map_or(repo, PathBuf::as_path);
                let mut add = |file: &str, kind: Kind, pick: Pick| {
                    for text in unread.drain(..) {
                        looked.push(facts::picks(text));
                        if text.contains("dependencies") {
                            had.extend(facts::packages(&unnumbered(text)).into_keys());
                        }
                    }
                    let yours = match kind {
                        Kind::Value => gives(&asked, &pick, Trust::Bare) || told.iter().any(|text| gives(text, &pick, Trust::Near)),
                        Kind::Package => told.iter().chain([&asked]).any(|text| said(&text.lower, package(&pick))),
                        Kind::Failure | Kind::Assumption => false,
                    };
                    let project = match kind {
                        Kind::Value => looked.iter().any(|picks| shows(picks, &pick)),
                        Kind::Package => had.contains(package(&pick)),
                        Kind::Failure | Kind::Assumption => false,
                    };
                    let from = if yours { From::You } else if project { From::Project } else { From::Agent { mentioned: false } };
                    found.entry((file.to_owned(), kind, pick)).or_insert(from);
                };
                let added_package = |name: &str| Pick { question: format!("package {name}"), answer: "added".into() };
                for action in done {
                    match action {
                        Action::Shell { command } => {
                            for name in facts::installs(&command) {
                                manifests(repo, cwd, &command).iter().for_each(|file| add(file, Kind::Package, added_package(&name)));
                            }
                        }
                        Action::Write { path, added, removed } => {
                            let Some(file) = relative(repo, cwd, &path) else { continue };
                            tested |= facts::is_test(&file) || facts::holds_test(&added);
                            if facts::is_manifest(&file) {
                                let now = std::fs::read_to_string(repo.join(&file)).unwrap_or_default();
                                let new = facts::packages(&now).into_keys().filter(|name| said(&added, name) && !said(&removed, name));
                                new.for_each(|name| add(&file, Kind::Package, added_package(&name)));
                            } else if facts::is_code(&file) && !only_in_tests(&repo.join(&file), &added) {
                                // An edit that repeats a line did not decide it anew.
                                let before: BTreeSet<(Kind, Pick)> = decided(&removed).into_iter().collect();
                                let new = decided(&added).into_iter().filter(|decision| !before.contains(decision));
                                new.for_each(|(kind, pick)| add(&file, kind, pick));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    let mut files: BTreeMap<String, Vec<(Kind, Pick, usize)>> = BTreeMap::new();
    let mut out = Review {
        agent: session.agent.clone(),
        session: session.id.clone(),
        at: session.events.iter().rev().find_map(|event| event.at.clone()),
        choices: Vec::new(),
        told: 0,
        read: 0,
        tested,
    };
    let mut known = HashSet::new();
    for ((file, kind, pick), from) in found {
        let standing = files.entry(file.clone()).or_insert_with(|| {
            let code = std::fs::read_to_string(repo.join(&file)).unwrap_or_default();
            if facts::is_manifest(&file) {
                let row = |(name, line)| (Kind::Package, Pick { question: format!("package {name}"), answer: "added".into() }, line);
                return facts::packages(&code).into_iter().map(row).collect();
            }
            placed(&facts::outside_tests(&code))
        });
        // Only what the code still says is worth your time.
        let lines: Vec<usize> = standing.iter().filter(|(other, own, _)| (*other, own) == (kind, &pick)).map(|(_, _, line)| *line).collect();
        let Some(&line) = lines.first() else { continue };
        let earlier = if kind == Kind::Value { settlement(settled, &facts::question(&pick.question)) } else { settled.get_key_value(&facts::question(&pick.question)).map(|(question, answer)| (question.as_str(), answer)) };
        let earlier = earlier.filter(|_| kind != Kind::Assumption);
        if earlier.is_some_and(|(question, answer)| if kind == Kind::Value { keeps(&pick, question, answer) } else { *answer == pick.answer }) {
            out.told += 1;
            continue;
        }
        // A value copied from elsewhere in the project can still be another
        // one than you settled on.
        let from = if matches!(from, From::Project) && earlier.is_some() { From::Agent { mentioned: false } } else { from };
        match from {
            From::You => out.told += 1,
            From::Project => out.read += 1,
            From::Agent { mentioned } => {
                // One name with one value is one decision, in however many files.
                // An error hidden twice is two.
                let place = if kind == Kind::Failure { file.clone() } else { String::new() };
                if known.insert((place, pick.clone())) {
                    // Zero is where things start, or how they are switched off.
                    let rule = kind != Kind::Value || (pick.answer != "0" && rule(&pick.question));
                    let meaning = if kind == Kind::Value { meaning(&pick) } else { None };
                    out.choices.push(Choice { kind, meaning, rule, file, line, mentioned, settled: earlier.map(|(_, answer)| answer.clone()), question: pick.question, answer: pick.answer });
                }
            }
        }
    }
    let order = |choice: &Choice| (choice.settled.is_none(), !choice.rule, choice.mentioned, choice.kind, choice.file.clone(), choice.line);
    out.choices.sort_by_key(order);
    (out.told + out.read + out.choices.len() > 0).then_some(out)
}

/// A file as a tool printed it, without the line numbers in front.
fn unnumbered(text: &str) -> String {
    let bare = |line: &str| line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['\t', '→', ':']).to_owned();
    text.lines().map(|line| bare(line) + "\n").collect()
}

/// The decisions kept in the repository, by question.
pub fn settled(repo: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let file = repo.join(SETTLED);
    match std::fs::read_to_string(&file) {
        Ok(text) => Ok(text.lines().filter(|line| !line.trim_start().starts_with('#')).filter_map(entry).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// `maxAttempts = 5` as a question and an answer.
pub fn entry(line: &str) -> Option<(String, String)> {
    let (question, answer) = line.split_once('=')?;
    let (question, answer) = (facts::question(question.trim()), facts::number(answer.trim()));
    (!question.is_empty() && !answer.is_empty()).then_some((question, answer))
}

/// Adds decisions to the file, each in place of an earlier answer to the same
/// question. What people wrote around them stays.
pub fn settle(repo: &Path, new: impl IntoIterator<Item = (String, String)>) -> anyhow::Result<PathBuf> {
    let file = repo.join(SETTLED);
    let mut lines: Vec<String> = match std::fs::read_to_string(&file) {
        Ok(text) => text.lines().map(str::to_owned).collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec!["# Decisions the code should keep. `unsaid review` reports values that differ.".to_owned()],
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    for (question, answer) in new {
        let line = format!("{question} = {answer}");
        let same = |line: &String| !line.trim_start().starts_with('#') && entry(line).is_some_and(|(other, _)| other == question);
        match lines.iter().position(same) {
            Some(at) => lines[at] = line,
            None => lines.push(line),
        }
    }
    std::fs::write(&file, lines.join("\n") + "\n").with_context(|| format!("cannot write {}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_sessions::Event;
    use serde_json::json;

    fn write(content: &str) -> EventKind {
        EventKind::Call { id: "w".into(), name: "Write".into(), input: json!({ "file_path": "a.ts", "content": content }) }
    }

    fn run(kinds: Vec<EventKind>, code: &str, settled: &[(&str, &str)]) -> Review {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.ts"), code).unwrap();
        let cwd = Some(repo.path().to_path_buf());
        let events = kinds.into_iter().map(|kind| Event { cwd: cwd.clone(), at: None, kind }).collect();
        let session = Session { agent: "x".into(), id: "s".into(), cwd: cwd.clone(), sidechain: false, conversation: None, events };
        let settled = settled.iter().map(|(question, answer)| ((*question).into(), (*answer).into())).collect();
        review(&session, &[], repo.path(), &[], &settled).expect("a review")
    }

    fn pick(question: &str, answer: &str) -> Pick {
        Pick { question: question.into(), answer: answer.into() }
    }

    const CODE: &str = "const MAX_ATTEMPTS = 5;\nconst LOCK_MS = 15 * 60_000;\nconst PORT = 8080;\n";

    #[test]
    fn tells_your_values_from_the_projects_and_the_agents() {
        let config = EventKind::Result { call: "r".into(), text: "server: { port: 8080 }".into(), error: false };
        let found = run(vec![EventKind::User("Lock the account for 15 minutes".into()), config, write(CODE)], CODE, &[]);
        assert_eq!((found.told, found.read), (1, 1));
        let [only] = &found.choices[..] else { panic!("{:?}", found.choices) };
        assert_eq!((only.question.as_str(), only.answer.as_str(), only.line, only.mentioned), ("max attempts", "5", 1, false));
    }

    #[test]
    fn a_value_the_agent_told_you_about_is_marked() {
        let found = run(vec![EventKind::User("Add a lockout".into()), write(CODE), EventKind::Agent("Locks for 15 minutes.".into())], CODE, &[]);
        let mentioned: Vec<_> = found.choices.iter().filter(|choice| choice.mentioned).map(|choice| choice.question.as_str()).collect();
        assert_eq!(mentioned, ["lock ms"]);
        assert_eq!(found.choices.iter().find(|choice| choice.question == "lock ms").unwrap().meaning.as_deref(), Some("15 minutes"));
    }

    #[test]
    fn what_was_changed_since_is_left_out() {
        let found = run(vec![EventKind::User("x".into()), write(CODE)], "const MAX_ATTEMPTS = 7;\nconst PORT = 8080;\n", &[]);
        assert_eq!(found.choices.iter().map(|choice| choice.question.as_str()).collect::<Vec<_>>(), ["port"]);
    }

    #[test]
    fn a_settled_value_is_silent_until_the_code_differs() {
        let kinds = || vec![EventKind::User("x".into()), write(CODE)];
        assert!(run(kinds(), CODE, &[("max attempts", "5")]).choices.iter().all(|choice| choice.question != "max attempts"));
        assert_eq!(run(kinds(), CODE, &[("max attempts", "3")]).choices[0].settled.as_deref(), Some("3"));
    }

    #[test]
    fn a_settled_answer_may_be_in_any_words() {
        let lock = pick("lock ms", "900000");
        for (question, answer) in [("lock ms", "900000 (15 minutes)"), ("lock ms", "15 minutes"), ("lock", "15 minutes"), ("lock minutes", "15"), ("lock ms", "900000")] {
            assert!(keeps(&lock, question, answer), "{question} = {answer}");
        }
        for (question, answer) in [("lock ms", "10 minutes"), ("lock minutes", "900000"), ("lock ms", "5")] {
            assert!(!keeps(&lock, question, answer), "{question} = {answer}");
        }
        assert!(!keeps(&pick("lock ms", "15"), "lock ms", "15 minutes"), "15 milliseconds");
        assert!(keeps(&pick("max tries", "5"), "max tries", "five") && !keeps(&pick("max tries", "15"), "max tries", "5"));
        let settled = BTreeMap::from([("lock".to_owned(), "15 minutes".to_owned())]);
        assert_eq!(settlement(&settled, "lock ms").map(|(question, _)| question), Some("lock"));
        assert!(settlement(&settled, "lock size").is_none());
    }

    #[test]
    fn a_value_copied_from_the_project_is_still_held_to_what_you_settled() {
        let read = [EventKind::Call { id: "r".into(), name: "Read".into(), input: json!({ "file_path": "old.ts" }) }, EventKind::Result { call: "r".into(), text: "const MAX_ATTEMPTS = 5;".into(), error: false }];
        let kinds = || [EventKind::User("Add the lockout".into())].into_iter().chain(read.clone()).chain([write(CODE)]).collect::<Vec<_>>();
        assert!(run(kinds(), CODE, &[]).choices.iter().all(|choice| choice.question != "max attempts"));
        assert_eq!(run(kinds(), CODE, &[("max attempts", "3")]).choices[0].settled.as_deref(), Some("3"));
    }

    #[test]
    fn a_measure_in_common_does_not_make_it_the_projects_value() {
        let own = pick("description max", "155");
        assert!(!shows(&[pick("max width", "155")], &own));
        assert!(!shows(&[pick("description max", "160")], &own));
        for name in ["description max", "description length", "max"] {
            assert!(shows(&[pick(name, "155")], &own), "{name}");
        }
    }

    #[test]
    fn settling_leaves_the_rest_of_the_file_alone() {
        let repo = tempfile::tempdir().unwrap();
        let file = repo.path().join(SETTLED);
        std::fs::write(&file, "# Agreed with support\nmaxTries = 5\n\n# Ask legal first\nlock ms = 900000\n").unwrap();
        settle(repo.path(), [("max tries".to_owned(), "3".to_owned()), ("page size".to_owned(), "20".to_owned())]).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Agreed with support\nmax tries = 3\n\n# Ask legal first\nlock ms = 900000\npage size = 20\n");
    }

    #[test]
    fn a_starting_value_is_not_a_rule() {
        let code = "const state = { windowStart: 0, retryLimit: 4 };\n";
        let found = run(vec![EventKind::User("x".into()), write(code)], code, &[]);
        assert_eq!(found.choices.iter().map(|choice| (choice.question.as_str(), choice.rule)).collect::<Vec<_>>(), [("retry limit", true), ("window start", false)]);
    }

    #[test]
    fn a_measure_needs_something_it_measures() {
        for name in ["max files", "lock ms", "chunk size", "session days", "threshold", "max font size", "avatar size bytes", "text length", "duration seconds", "transition days"] {
            assert!(rule(name), "{name}");
        }
        for name in ["size", "minutes", "icon size", "text size", "stroke length", "fade ms", "port"] {
            assert!(!rule(name), "{name}");
        }
        assert!(gives(&Prose::new("at most 10 MB"), &pick("size", "10485760"), Trust::Near), "still an amount");
    }

    #[test]
    fn a_value_in_a_test_module_decides_nothing() {
        let code = "const MAX_ROWS: usize = 50;\n\n#[cfg(test)]\nmod tests {\n    const MAX_WAIT: u64 = 9;\n    #[test]\n    fn it() {}\n}\n\nconst MAX_JOBS: usize = 4;\n";
        let found = run(vec![EventKind::User("x".into()), write(code)], code, &[]);
        assert!(found.tested);
        assert_eq!(found.choices.iter().map(|choice| (choice.question.as_str(), choice.line)).collect::<Vec<_>>(), [("max rows", 1), ("max jobs", 10)]);
    }

    #[test]
    fn an_edit_in_a_test_module_did_not_decide_the_code_above() {
        let repo = tempfile::tempdir().unwrap();
        let file = repo.path().join("a.rs");
        let test = "        let few = Options { max_rows: 50 };\n";
        std::fs::write(&file, format!("fn new() -> Self {{\n    Self {{ max_rows: 50 }}\n}}\n\n#[cfg(test)]\nmod tests {{\n    fn it() {{\n{test}    }}\n}}\n")).unwrap();
        assert!(only_in_tests(&file, test) && !only_in_tests(&file, "    Self { max_rows: 50 }\n"));
        assert!(!only_in_tests(&file, &std::fs::read_to_string(&file).unwrap()), "the whole file holds other code too");
    }

    #[test]
    fn a_failed_write_decided_nothing() {
        let refused = EventKind::Result { call: "w".into(), text: "no".into(), error: true };
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.ts"), CODE).unwrap();
        let events = [write(CODE), refused].into_iter().map(|kind| Event { cwd: None, at: None, kind }).collect();
        let session = Session { agent: "x".into(), id: "s".into(), cwd: Some(repo.path().into()), sidechain: false, conversation: None, events };
        assert!(review(&session, &[], repo.path(), &[], &BTreeMap::new()).is_none());
    }

    #[test]
    fn an_unrelated_number_from_earlier_is_not_your_answer() {
        let kinds = |first: &str| vec![EventKind::User(first.into()), EventKind::User("Now add the lockout".into()), write(CODE)];
        let picked = |found: Review| found.choices.iter().any(|choice| choice.question == "max attempts");
        assert!(picked(run(kinds("Look at these 5 files"), CODE, &[])));
        assert!(!picked(run(kinds("Block after 5 wrong passwords"), CODE, &[])));
    }

    #[test]
    fn new_packages_and_hidden_errors_are_decisions_too() {
        let repo = tempfile::tempdir().unwrap();
        let code = "// Assumes the clock never goes back.\ntry { save() } catch {}\n";
        std::fs::write(repo.path().join("a.ts"), code).unwrap();
        std::fs::write(repo.path().join("package.json"), "{\n  \"dependencies\": {\n    \"left-pad\": \"1\",\n    \"react\": \"19\",\n    \"zod\": \"4\"\n  }\n}\n").unwrap();
        let shell = EventKind::Call { id: "i".into(), name: "Bash".into(), input: json!({ "command": "npm install zod left-pad" }) };
        let events: Vec<_> = [EventKind::User("Validate it, left-pad is fine".into()), shell, write(code), EventKind::Agent("Errors while saving are ignored.".into())]
            .into_iter()
            .map(|kind| Event { cwd: None, at: None, kind })
            .collect();
        let session = Session { agent: "x".into(), id: "s".into(), cwd: Some(repo.path().into()), sidechain: false, conversation: None, events };
        let found = review(&session, &[], repo.path(), &[], &BTreeMap::new()).unwrap();
        let said: Vec<_> = found.choices.iter().map(|choice| (choice.to_string(), choice.line, choice.mentioned)).collect();
        assert_eq!(said, [("new package zod".into(), 5, false), ("Assumes the clock never goes back.".into(), 1, false), ("an error is ignored".into(), 2, true)]);
        assert!(!found.tested && found.told == 1);
        let no = BTreeMap::from([("package zod".to_owned(), "no".to_owned())]);
        assert_eq!(review(&session, &[], repo.path(), &[], &no).unwrap().choices[0].settled.as_deref(), Some("no"));
    }

    #[test]
    fn a_subagents_orders_did_not_come_from_you() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.ts"), CODE).unwrap();
        let session = |sidechain, kinds: Vec<(&str, EventKind)>| Session {
            agent: "claude".into(),
            id: "s".into(),
            cwd: Some(repo.path().into()),
            sidechain,
            conversation: None,
            events: kinds.into_iter().map(|(at, kind)| Event { cwd: None, at: Some(at.into()), kind }).collect(),
        };
        let main = session(false, vec![("1", EventKind::User("Serve on port 8080, lock for 15 minutes".into())), ("5", EventKind::Agent("Locked.".into()))]);
        let helper = session(true, vec![("2", EventKind::User("Allow max 5 attempts".into())), ("3", write(CODE)), ("4", EventKind::Agent("5 attempts.".into()))]);
        let found = review(&main, &[helper], repo.path(), &[], &BTreeMap::new()).unwrap();
        assert_eq!((found.told, found.choices.len()), (2, 1));
        assert!(found.choices[0].question == "max attempts" && !found.choices[0].mentioned);
    }

    #[test]
    fn prose_gives_a_value_in_many_ways() {
        assert!(gives(&Prose::new("retry three times"), &pick("max retries", "3"), Trust::Near));
        assert!(gives(&Prose::new("a 10MB upload"), &pick("max size", "10485760"), Trust::Near));
        assert!(gives(&Prose::new("wait 5s"), &pick("timeout", "5000"), Trust::Near) && gives(&Prose::new("a 30-second limit"), &pick("limit seconds", "30"), Trust::Near));
        assert!(gives(&Prose::new("up to 5,000 rows"), &pick("max rows", "5000"), Trust::Near));
        assert!(gives(&Prose::new("`windowMs` (default 60 000)"), &pick("default window ms", "60000"), Trust::Near));
        assert!(gives(&Prose::new("fails with status 400 413"), &pick("fail status", "413"), Trust::Near));
        assert!(!gives(&Prose::new("15 files"), &pick("lock ms", "900000"), Trust::Near) && !gives(&Prose::new("version 3.5"), &pick("max retries", "3"), Trust::Near));
    }

    #[test]
    fn decisions_are_kept_under_one_name() {
        let repo = tempfile::tempdir().unwrap();
        settle(repo.path(), entry("MAX_ATTEMPTS = 5")).unwrap();
        settle(repo.path(), entry("lockMs=15 * 60_000")).unwrap();
        let kept = settled(repo.path()).unwrap();
        assert_eq!((kept["max attempts"].as_str(), kept["lock ms"].as_str()), ("5", "900000"));
    }
}

//! Reads one finished session: which values in the code came from you, which
//! were in the project already, and which the agent picked by itself.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use agent_sessions::{Action, EventKind, Session, actions, hook};
use regex::Regex;
use serde::Serialize;

use crate::amount::{self, Amount, WORDS};
use crate::facts::{self, Pick};
use crate::{git, packages};
use crate::settled::Settled;
use crate::split::{apart, said};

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
    /// A file the project does not want.
    File,
}

/// A decision that nobody asked for, or that is not what the project settled.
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
    /// You wrote again after the agent had named it, so you know of it.
    #[serde(skip)]
    pub answered: bool,
    /// The name says that this is a rule rather than a detail.
    pub rule: bool,
    /// The session it comes from, where several were read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl Choice {
    pub fn new(kind: Kind, pick: Pick, file: String, line: usize, settled: Option<String>) -> Self {
        Self {
            kind,
            meaning: if kind == Kind::Value { meaning(&pick) } else { None },
            // Zero is where things start, or how they are switched off.
            rule: kind != Kind::Value || (pick.answer != "0" && rule(&pick.question)),
            question: pick.question,
            answer: pick.answer,
            file,
            line,
            mentioned: false,
            settled,
            answered: false,
            session: None,
        }
    }

    pub fn pick(&self) -> Pick {
        Pick { question: self.question.clone(), answer: self.answer.clone() }
    }

    /// How soon someone has to look at it; the lowest first.
    pub fn rank(&self) -> u8 {
        // What people run into, or pay.
        const FELT: &[&str] = &[
            "retry", "retries", "attempt", "attempts", "tries", "ttl", "expiry", "expires", "expiration", "lock", "lockout", "fee", "fees", "tax", "price", "discount", "quota", "retention", "deadline",
            "cooldown", "budget",
        ];
        const PLACES: &[&str] = &["width", "height", "zoom", "px", "cols", "rows", "ratio", "opacity", "alpha", "radius", "scale"];
        let words = || self.question.split(' ');
        let has = |list: &[&str]| words().any(|word| list.contains(&word));
        match self.kind {
            Kind::Value if words().count() == 1 || has(PLACES) || words().any(|word| word.len() == 1) => 2,
            Kind::Value if !has(FELT) => 1,
            _ => 0,
        }
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.kind {
            Kind::Value => write!(f, "{} = {}", self.question, self.answer)?,
            Kind::Package if self.settled.is_none() => write!(f, "new {}", self.question)?,
            Kind::Package | Kind::File => write!(f, "{}", self.question)?,
            Kind::Failure if self.answer == "ignored" => write!(f, "an error is ignored")?,
            Kind::Failure => write!(f, "an error {}", self.answer)?,
            Kind::Assumption => write!(f, "{}", self.answer)?,
        }
        self.meaning.as_ref().map_or(Ok(()), |meaning| write!(f, " ({meaning})"))
    }
}

/// What a review looked at.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Source {
    Session {
        agent: String,
        session: String,
        at: Option<String>,
        /// How far the answer reaches, when the work went on after it.
        #[serde(skip_serializing_if = "Option::is_none")]
        covers: Option<Covers>,
    },
    Change {
        since: Since,
    },
}

/// The day a session ended, and what it cannot know about.
#[derive(Debug, Serialize)]
pub struct Covers {
    pub day: String,
    /// Commits made after it that hold more than its own work.
    pub later_commits: usize,
}

/// The change since a commit, and who can say something about it.
#[derive(Debug, Serialize)]
pub struct Since {
    pub commit: String,
    pub commits: usize,
    /// Files that differ from the last commit.
    pub uncommitted: usize,
    pub sessions: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub source: Source,
    pub choices: Vec<Choice>,
    /// Decisions in the change that no session on this machine explains.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unexplained: Vec<Choice>,
    /// How many values came from your messages or instruction files.
    pub told: usize,
    /// How many were in the project or in something the agent looked up.
    pub read: usize,
    /// Whether a test was written beside the code.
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
pub fn rule(question: &str) -> bool {
    const LOOKS: &[&str] = &[
        "animation", "avatar", "border", "corner", "dash", "dot", "fade", "font", "glyph", "icon", "label", "line", "logo", "marker", "shadow", "stagger",
        "stroke", "text", "tick", "transition",
    ];
    // How a number is written, not how much of it is allowed.
    if question.ends_with("fraction digits") {
        return false;
    }
    let words = || question.split(' ');
    let has = |list: &[&str]| words().any(|word| list.contains(&word));
    let looks = has(LOOKS) && !has(&["bytes", "kb", "mb", "gb", "days", "hours", "minutes"]) && !(has(&["text", "label"]) && has(&["length"]));
    // `day ms` and `seconds per year` are how time is counted.
    let conversion = words().all(|word| matches!(word, "per" | "in" | "a" | "one") || amount::is_unit(word));
    words().any(limits) || (words().any(measures) && words().count() > 1 && !looks && !conversion)
}

/// `900000` under a name in milliseconds, as the largest unit it fills.
fn meaning(pick: &Pick) -> Option<String> {
    const TIME: [(f64, &str); 5] = [(86_400_000.0, "day"), (3_600_000.0, "hour"), (60_000.0, "minute"), (1000.0, "second"), (1.0, "millisecond")];
    let size = match pick.question.split(' ').next_back()? {
        "ms" | "millis" | "milliseconds" => 1.0,
        "s" | "sec" | "secs" | "seconds" => 1000.0,
        _ => return None,
    };
    let value = pick.answer.parse::<f64>().ok()? * size;
    let (amount, name) = TIME.iter().map(|(size, name)| (value / size, name)).find(|(amount, _)| *amount >= 1.0 && (amount - amount.round()).abs() < 1e-9)?;
    // "250 ms" needs no "250 milliseconds" beside it.
    (amount.to_string() != pick.answer).then(|| format!("{amount} {name}{}", if amount == 1.0 { "" } else { "s" }))
}

static AMOUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(\d+(?:\.\d+)?|\b(?:{})\b)[\s-]*([a-z]+|%)", WORDS.join("|"))).expect("a valid pattern"));

/// "2 4 and 8 seconds": the last number of a row has the unit of them all.
static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d+(?:\.\d+)?(?:(?:\s*[-–/]\s*|\s+(?:(?:and|or|to|then)\s+)?)\d+(?:\.\d+)?)+)[\s-]*([a-z]+|%)").expect("a valid pattern"));
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:\.\d+)?").expect("a valid pattern"));

/// The hours in `10:00-18:00` are no amount of anything.
static CLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{1,2}:\d{2}(?::\d{2})?\b").expect("a valid pattern"));

static SPACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{1,3}(?:\s\d{3})+\b").expect("a valid pattern"));

/// Words that many names share. `max width` and `max tries` have nothing in common.
const MEASURES: [&str; 20] =
    ["max", "min", "maximum", "minimum", "limit", "default", "size", "count", "number", "total", "value", "ms", "seconds", "minutes", "hours", "days", "bytes", "kb", "mb", "gb"];

/// Whether the words around a number are about what the name is about. A
/// strict reader takes a word that many names share only where the name has no other.
fn about(around: &str, question: &str, strict: bool) -> bool {
    const SAME: [&[&str]; 4] = [
        &["attempt", "attempts", "try", "tries", "retry", "retries", "retried", "failure", "failures", "failed", "fails", "times", "wrong"],
        &["max", "maximum", "limit", "limits", "most", "up", "cap", "than"],
        &["min", "minimum", "least"],
        &["concurrency", "concurrent", "parallel", "workers", "jobs", "once"],
    ];
    let strict = strict && question.split(' ').any(|own| !MEASURES.contains(&own));
    // "Four files run at a time": none of these words says it alone.
    if SAME[3].iter().any(|word| question.split(' ').any(|own| own == *word)) && ["at a time", "at the same time", "side by side"].iter().any(|phrase| around.contains(phrase)) {
        return true;
    }
    // `limit` alone does not say of what, so "100 per second" may be it.
    if !strict && matches!(question, "limit" | "rate limit") && ["throttle", " per ", " a second", " a minute", " an hour", " a day", "at once", "concurrent"].iter().any(|phrase| around.contains(phrase)) {
        return true;
    }
    around.split(|c: char| !c.is_alphanumeric()).filter(|word| word.len() > 1).any(|word| {
        question.split(' ').filter(|own| !(strict && MEASURES.contains(own))).any(|own| {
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
    /// An instruction file. It speaks of many things, so "every 20 minutes"
    /// says nothing about how long a lock lasts.
    Strict,
}

/// A message, made ready once to be searched for many values.
#[derive(Default)]
pub struct Prose {
    lower: String,
    /// Without the separators in `5,000`, `5_000` and `5 000`.
    plain: String,
    /// Numbers with a unit, each with its place in `plain`.
    amounts: Vec<(Amount, std::ops::Range<usize>)>,
    /// The numbers of a row such as "2, 4 and 8 seconds", which share its unit.
    rows: Vec<Amount>,
}

impl Prose {
    pub fn new(text: &str) -> Self {
        let lower = text.to_lowercase();
        let mut plain = CLOCK.replace_all(&lower, " ").replace(['_', ','], "");
        // "400 413" can be two numbers, so the text also stays as it was.
        let joined = SPACED.replace_all(&plain, |hit: &regex::Captures| hit[0].split_whitespace().collect::<String>()).into_owned();
        if joined != plain {
            plain = format!("{plain}\n{joined}");
        }
        let amounts = AMOUNT.captures_iter(&plain).filter_map(|hit| Some((Amount::new(&hit[1], &hit[2])?, hit.get(0)?.range()))).collect();
        let rows = ROW.captures_iter(&plain).flat_map(|hit| DIGITS.find_iter(hit.get(1).map_or("", |row| row.as_str())).filter_map(|number| Amount::new(number.as_str(), &hit[2])).collect::<Vec<_>>()).collect();
        Self { lower, plain, amounts, rows }
    }

    /// Whether one of a row of numbers is this value.
    fn lists(&self, pick: &Pick) -> bool {
        let timed = is_timed(pick);
        self.rows.iter().any(|amount| amount.is(pick, timed))
    }

    /// Whether this request gives the value, in digits, words or a unit.
    pub fn answers(&self, pick: &Pick) -> bool {
        gives(self, pick, Trust::Bare)
    }

    /// Whether it gives a number that this value could be: a time for a time, a plain one for a count.
    pub fn gives_like(&self, pick: &Pick) -> bool {
        if self.amounts.is_empty() { amount::unit(&pick.question).1.is_none() && DIGITS.is_match(&self.plain) } else { is_timed(pick) }
    }

    /// The places where the text has the value as an amount with a unit.
    fn names(&self, pick: &Pick) -> impl Iterator<Item = std::ops::Range<usize>> {
        let timed = is_timed(pick);
        self.amounts.iter().filter(move |(amount, _)| amount.is(pick, timed)).map(|(_, place)| place.clone())
    }

    /// The places where the text has the value as a number of its own.
    fn counts(&self, pick: &Pick) -> impl Iterator<Item = std::ops::Range<usize>> {
        let word = pick.answer.parse::<usize>().ok().and_then(|value| WORDS.get(value)).map(|word| (*word).to_owned());
        let needles = [Some(pick.answer.to_lowercase()), word].into_iter().flatten();
        needles.flat_map(|needle| {
            let places: Vec<_> = self.plain.match_indices(&needle).filter(|(at, _)| apart(&self.plain, *at, needle.len())).map(|(at, _)| at..at + needle.len()).collect();
            places
        })
    }
}

/// Whether a value may be a time or a size: "wait 3 seconds" is no number of retries.
fn is_timed(pick: &Pick) -> bool {
    let counts = pick.question.ends_with("ries") || pick.question.ends_with("attempts") || pick.question.ends_with("count");
    !counts && pick.question.split(' ').any(|word| limits(word) || measures(word))
}

/// Up to `reach` characters on both sides of a place in the text.
fn around(text: &str, from: usize, to: usize, reach: usize) -> &str {
    let start = text[..from].char_indices().rev().take(reach).last().map_or(from, |(at, _)| at);
    let end = text[to..].char_indices().nth(reach).map_or(text.len(), |(at, _)| to + at);
    &text[start..end]
}

/// How far a text around a number may still be about it.
const AROUND: usize = 48;

/// Whether prose gives this value, as a digit, a word or an amount with a unit.
fn gives(prose: &Prose, pick: &Pick, trust: Trust) -> bool {
    let near = |place: std::ops::Range<usize>| about(around(&prose.plain, place.start, place.end, AROUND), &pick.question, trust == Trust::Strict);
    prose.counts(pick).any(|place| trust == Trust::Bare || near(place)) || prose.names(pick).any(|place| trust != Trust::Strict || near(place))
}

/// The sentence around a place, cut there: what comes before it and after.
fn sentence(text: &str, place: std::ops::Range<usize>) -> (&str, &str) {
    let ends = |text: &str, at: usize, c: char| matches!(c, '\n' | ';' | '!' | '?') || (c == '.' && text[at + 1..].chars().next().is_none_or(char::is_whitespace));
    let (before, after) = (&text[..place.start], &text[place.end..]);
    let start = before.char_indices().rev().find(|(at, c)| ends(text, *at, *c)).map_or(0, |(at, c)| at + c.len_utf8());
    let end = after.char_indices().find(|(at, c)| ends(after, *at, *c)).map_or(after.len(), |(at, _)| at);
    (&before[start..], &after[..end])
}

/// Whether prose gives this value for this very thing: "fix the 3 bugs and add
/// retries" says nothing about how many. It takes that much to outweigh what
/// was settled.
fn means(prose: &Prose, pick: &Pick) -> bool {
    const LABELS: [&str; 22] = [
        "bug", "issue", "step", "phase", "part", "item", "point", "task", "ticket", "pr", "version", "option", "line", "page", "chapter", "section", "sprint", "level", "round", "test", "node", "python",
    ];
    let words = |text: &str| text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    // Behind one of these the number has nothing more to count.
    const ENDS: [&str; 22] = ["and", "or", "for", "in", "on", "if", "when", "then", "but", "with", "as", "is", "to", "at", "so", "per", "should", "must", "instead", "please", "because", "not"];
    let related = |text: &str| about(text, &pick.question, true);
    let near = |(before, after): (&str, &str)| related(around(before, before.len(), before.len(), AROUND)) || related(around(after, 0, 0, AROUND));
    let counted = |before: &str, after: &str| {
        // "bug 3" and "#3" are names, and "3 open bugs" counts bugs.
        let label = before.ends_with('#') || words(before).last().is_some_and(|word| LABELS.contains(&word.as_str()));
        let phrase = after.split([',', ':', '(', ')', '"', '`']).next().unwrap_or_default();
        let many = |word: &String| word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") && word != "times" && word != "this";
        let next = words(phrase).into_iter().take(3).take_while(|word| !related(word) && !ENDS.contains(&word.as_str())).any(|word| many(&word));
        !label && !next
    };
    let split = |place| sentence(&prose.plain, place);
    prose.counts(pick).map(split).any(|(before, after)| counted(before, after) && near((before, after))) || prose.names(pick).map(split).any(near)
}

/// Whether prose asks for a package: "no zod" names it too.
fn wants(prose: &Prose, package: &str) -> bool {
    const AGAINST: [&str; 10] = ["no", "not", "don't", "dont", "never", "without", "avoid", "remove", "drop", "instead"];
    prose.lower.match_indices(package).filter(|(at, _)| apart(&prose.lower, *at, package.len())).any(|(at, _)| {
        let (before, _) = sentence(&prose.lower, at..at + package.len());
        let clause = before.rsplit(',').next().and_then(|clause| clause.rsplit(" but ").next()).unwrap_or(before);
        !clause.split(|c: char| !c.is_alphanumeric() && c != '\'').any(|word| AGAINST.contains(&word))
    })
}

/// Whether the agent told you about a choice in this message.
fn mentions(prose: &Prose, kind: Kind, pick: &Pick) -> bool {
    let any = |words: &[&str]| words.iter().any(|word| prose.lower.contains(word));
    match kind {
        Kind::Value => gives(prose, pick, Trust::Near) || prose.lists(pick),
        Kind::Package => said(&prose.lower, package(pick)),
        Kind::Failure => any(&["error", "fail", "exception"]) && any(&["ignor", "swallow", "silent", "suppress", "fall back", "falls back", "returns null", "returns none", "returns false"]),
        Kind::Assumption => any(&["assum"]),
        Kind::File => said(&prose.lower, &pick.question),
    }
}

/// A package is asked about under its own name, as it is written.
fn package(pick: &Pick) -> &str {
    pick.question.strip_prefix("package ").unwrap_or(&pick.question)
}

/// Whether a tool's answer held this value under a name that is about the same.
fn shows(found: &[Pick], pick: &Pick) -> bool {
    let words: HashSet<&str> = pick.question.split(' ').collect();
    found.iter().filter(|other| other.answer == pick.answer).any(|other| {
        let theirs: HashSet<&str> = other.question.split(' ').collect();
        theirs.intersection(&words).any(|word| !MEASURES.contains(word)) || theirs.is_subset(&words) || words.is_subset(&theirs)
    })
}

/// A path from a session, without the dots in it.
fn absolute(cwd: &Path, path: &str) -> Option<PathBuf> {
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
    Some(clean)
}

/// An instruction file, made ready to be searched.
struct Given {
    prose: Prose,
    /// The text of a file that is not about this project alone.
    outside: Option<Outside>,
}

/// Rules for all of someone's work. "Stop a command after 3 attempts" is about
/// how the agent works, so such a file has to call a thing by its name.
struct Outside {
    text: String,
    /// Every line with a number in it, also as words alone.
    lines: Vec<(String, Prose)>,
}

/// A text as words alone, however names in it are written.
fn spaced(text: &str) -> String {
    let words = facts::question(text);
    let words: Vec<&str> = words.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    format!(" {} ", words.join(" "))
}

impl Given {
    fn inside(text: &str) -> Self {
        Self { prose: Prose::new(text), outside: None }
    }

    fn outside(text: String) -> Self {
        let counts = |line: &&str| line.contains(|c: char| c.is_ascii_digit()) || WORDS.iter().any(|word| line.to_lowercase().contains(word));
        let lines = text.lines().filter(counts).map(|line| (spaced(line), Prose::new(line))).collect();
        Self { prose: Prose::default(), outside: Some(Outside { text, lines }) }
    }

    /// Whether the file gives this value.
    fn gives(&self, pick: &Pick) -> bool {
        let Some(outside) = &self.outside else { return gives(&self.prose, pick, Trust::Strict) };
        let name = amount::unit(&pick.question).0;
        // One word, such as "timeout", is the name of many things.
        name.contains(' ') && outside.lines.iter().any(|(words, prose)| words.contains(&format!(" {name} ")) && gives(prose, pick, Trust::Near))
    }

    /// Whether the file asks for this package. One that is not about this
    /// project has to name it: "TypeScript projects" there is no `typescript`.
    fn names(&self, package: &str) -> bool {
        let Some(Outside { text, .. }) = &self.outside else { return said(&self.prose.lower, package) };
        let mut letters = package.chars();
        let titled: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        said(text, package) || said(text, &titled)
    }
}

/// The instruction files an agent is given before the first message: those of
/// the project, those in the folders above it, and the ones for every project.
fn instructions(folder: &Path) -> Vec<Given> {
    const OWN: [&str; 5] = ["CLAUDE.md", "AGENTS.md", "GEMINI.md", ".cursorrules", ".github/copilot-instructions.md"];
    let top = hook::project(folder);
    let mut files: Vec<PathBuf> = folder.ancestors().take_while(|dir| dir.starts_with(&top)).flat_map(|dir| OWN.map(|name| dir.join(name))).collect();
    if let Some(home) = std::env::home_dir().and_then(|home| home.canonicalize().ok()) {
        files.extend(top.ancestors().skip(1).take_while(|dir| dir.starts_with(&home)).flat_map(|dir| [OWN[0], OWN[1]].map(|name| dir.join(name))));
        let moved = |variable: &str, usual: &str| std::env::var_os(variable).filter(|dir| !dir.is_empty()).map_or_else(|| home.join(usual), PathBuf::from);
        files.extend([moved("CLAUDE_CONFIG_DIR", ".claude").join(OWN[0]), moved("CODEX_HOME", ".codex").join(OWN[1]), moved("GEMINI_CLI_HOME", "").join(".gemini").join(OWN[2])]);
    }
    let read = |file: &PathBuf| {
        let text = facts::read(file)?;
        Some(if file.starts_with(&top) { Given::inside(&text) } else { Given::outside(text) })
    };
    files.iter().filter_map(read).collect()
}

/// A project, with what holds in it before anyone says a word.
pub struct Project {
    /// The repository, or a folder in it when only that is looked at.
    root: PathBuf,
    /// The way from the top of the repository to `root`, as in `web/`.
    inside: String,
    pub settled: Settled,
    given: Vec<Given>,
    /// What `.gitattributes` says about who made a file. Asked for once it matters.
    marked: OnceLock<HashMap<String, bool>>,
    /// The files that would have been read if a tool had not made them.
    skipped: Mutex<BTreeSet<String>>,
}

impl Project {
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        Ok(Self::new(root, Settled::open(&hook::project(root))?))
    }

    /// The same for a hook, where one file that cannot be read must not
    /// silence the rest.
    pub fn open_anyway(root: &Path) -> Self {
        let settled = Settled::open(&hook::project(root)).unwrap_or_else(|error| {
            eprintln!("unsaid: {error:#}");
            Settled::default()
        });
        Self::new(root, settled)
    }

    fn new(root: &Path, settled: Settled) -> Self {
        let inside = root.strip_prefix(hook::project(root)).map(|way| way.join("").to_string_lossy().into_owned()).unwrap_or_default();
        Self { root: root.to_owned(), inside, settled, given: instructions(root), marked: OnceLock::new(), skipped: Mutex::default() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The top of the repository, which paths in `.unsaid` start from.
    pub fn top(&self) -> PathBuf {
        hook::project(&self.root)
    }

    /// A file of the folder that is looked at, as seen from the top.
    pub fn path(&self, file: &str) -> String {
        format!("{}{file}", self.inside)
    }

    /// Whether nobody decided what is in a file, named as seen from the top:
    /// a tool made it, or it was taken from elsewhere.
    pub fn made(&self, file: &str, code: &str) -> bool {
        let marked = || self.marked.get_or_init(|| git::marked(&self.top()).unwrap_or_default());
        let made = !packages::is_list(file) && marked().get(file).copied().unwrap_or_else(|| facts::is_made(file, code));
        if made && let Ok(mut skipped) = self.skipped.lock() {
            skipped.insert(file.to_owned());
        }
        made
    }

    /// The files that `made` was true for, so that nothing is left out in silence.
    pub fn skipped(&self) -> Vec<String> {
        self.skipped.lock().map(|skipped| skipped.iter().cloned().collect()).unwrap_or_default()
    }

    /// The way back: `None` for a file outside that folder.
    pub fn below(&self, file: &str) -> Option<String> {
        file.strip_prefix(&self.inside).map(str::to_owned)
    }
}

/// The projects a session wrote to.
pub struct Projects {
    open: Vec<Arc<Project>>,
    /// The one each folder belongs to, so that every folder is looked at once.
    known: HashMap<PathBuf, Option<usize>>,
    /// Whether files outside the first one count.
    wide: bool,
}

/// Whether a repository is another working tree of this one.
fn is_worktree(top: &Path, of: &Path) -> bool {
    let link = std::fs::read_to_string(top.join(".git")).unwrap_or_default();
    link.strip_prefix("gitdir: ").is_some_and(|dir| Path::new(dir.trim()).starts_with(of.join(".git")))
}

impl Projects {
    /// This one alone, whatever else the session wrote.
    pub fn one(project: Arc<Project>) -> Self {
        Self { open: vec![project], known: HashMap::new(), wide: false }
    }

    /// The one the session began in, and every repository it wrote to.
    pub fn around(first: Project) -> Self {
        Self { wide: true, ..Self::one(Arc::new(first)) }
    }

    /// The project a folder belongs to: the nearest repository above it.
    fn of(&mut self, folder: &Path) -> Option<usize> {
        let first = folder.starts_with(&self.open[0].root).then_some(0);
        if !self.wide {
            return first;
        }
        if let Some(known) = self.known.get(folder) {
            return *known;
        }
        let own = match folder.ancestors().find(|dir| dir.join(".git").exists()) {
            None => first,
            Some(top) => top.canonicalize().ok().and_then(|top| self.enter(&top)),
        };
        self.known.insert(folder.to_owned(), own);
        own
    }

    /// The repository at `top`. One outside the folder the session began in
    /// may be there only to try something, unless it keeps decisions.
    fn enter(&mut self, top: &Path) -> Option<usize> {
        if let Some(at) = self.open.iter().position(|project| project.root == top) {
            return Some(at);
        }
        let project = Project::open_anyway(top);
        let start = &self.open[0].root;
        if !top.starts_with(start) && project.settled.is_empty() && !is_worktree(top, start) {
            return None;
        }
        self.open.push(Arc::new(project));
        Some(self.open.len() - 1)
    }

    /// The project a file belongs to, and its path in there.
    fn place(&mut self, file: &Path) -> Option<(usize, String)> {
        let at = self.of(file.parent()?)?;
        let root = &self.open[at].root;
        // The session may have come here through a link.
        let path = file.strip_prefix(root).ok().map(Path::to_owned).or_else(|| Some(file.parent()?.canonicalize().ok()?.join(file.file_name()?).strip_prefix(root).ok()?.to_owned()));
        path.map(|path| (at, path.to_string_lossy().into_owned()))
    }

    /// The manifests an install run in `cwd` writes to, with `cd web` followed.
    fn manifests(&mut self, cwd: &Path, command: &str) -> Vec<(usize, String)> {
        let moved = command.split(['&', ';', '\n']).filter_map(|part| part.trim().strip_prefix("cd ")).filter_map(|dir| absolute(cwd, dir.trim().trim_matches(['"', '\''])));
        let mut out = Vec::new();
        for start in moved.chain([cwd.to_path_buf()]) {
            let Some(at) = self.of(&start) else { continue };
            let root = self.open[at].root.clone();
            let files = start.ancestors().take_while(|dir| dir.starts_with(&root)).flat_map(|dir| packages::MANIFESTS.into_iter().chain(["requirements.txt", "Pipfile"]).map(|name| dir.join(name)).collect::<Vec<_>>());
            out.extend(files.filter(|file| file.is_file()).filter_map(|file| Some((at, file.strip_prefix(&root).ok()?.to_string_lossy().into_owned()))));
        }
        out
    }
}

/// Where a value came from, the weakest claim first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum From {
    Project,
    Agent,
    /// The instruction files, which hold for more than this one task.
    Files,
    /// Your messages. `clear` when one is about this very value, and does not
    /// only hold the same number.
    You { clear: bool },
}

/// A value the session wrote.
#[derive(Debug, Clone, Copy)]
struct Found {
    from: From,
    /// The agent named it in a message after it wrote it.
    mentioned: bool,
    /// It did so as it finished, and you wrote again after that.
    answered: bool,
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

/// Everything a piece of a file decided, without a line.
fn decided(file: &str, code: &str) -> Vec<(Kind, Pick)> {
    placed(file, code).into_iter().map(|(kind, pick, _)| (kind, pick)).collect()
}

pub fn added_package(name: &str) -> Pick {
    Pick { question: format!("package {name}"), answer: "added".into() }
}

/// Everything a file decides, each with its line. Tests in it do not count.
pub fn decisions(file: &str, code: &str) -> Vec<(Kind, Pick, usize)> {
    if packages::is_list(file) {
        return packages::packages(file, code).into_iter().map(|(name, line)| (Kind::Package, added_package(&name), line)).collect();
    }
    placed(file, &facts::outside_tests(code))
}

fn placed(file: &str, code: &str) -> Vec<(Kind, Pick, usize)> {
    let named = |kind, question: &str| {
        let question = question.to_owned();
        move |(answer, line)| (kind, Pick { question: question.clone(), answer }, line)
    };
    let mut out: Vec<_> = facts::placed(file, code).into_iter().map(|(pick, line)| (Kind::Value, pick, line)).collect();
    out.extend(facts::hidden_failures(file, code).into_iter().map(named(Kind::Failure, "on error")));
    out.extend(facts::assumptions(code).into_iter().map(named(Kind::Assumption, "assumption")));
    out
}

/// How the stop hook begins what it sends back to the agent.
pub const UNHEARD: &str = "You made these choices and the user has not heard about them.";

/// Whether a text is what a helper has to say.
fn reports(text: &str) -> bool {
    let start = text.trim_start();
    ["<task-notification>", "<subagent_notification>"].iter().any(|mark| start.starts_with(mark)) || (start.starts_with("<retrieval_status>") && start.contains("<task_type>local_agent"))
}

/// Whether a note only repeats what an agent said: a helper's report, or our
/// own stop hook. That shows nothing about the project.
fn echoes(note: &str) -> bool {
    reports(note) || note.contains(UNHEARD)
}

/// What a tool's answer is worth, told by who gave it.
#[derive(Debug, PartialEq)]
enum Reply {
    /// Something in the project, or that the agent looked up.
    Shown,
    /// An agent's own words.
    Echo,
    /// Yours: a message in place of the answer.
    Typed(String),
    /// Yours: what you chose when the agent asked.
    Chosen(Vec<String>),
}

fn reply(tool: &str, text: &str, error: bool) -> Reply {
    const HELPERS: [&str; 7] = ["task", "agent", "subagent", "spawnagent", "waitagent", "wait", "workflow"];
    const QUESTIONS: [&str; 5] = ["askuserquestion", "requestuserinput", "question", "askuser", "askfollowupquestion"];
    // The words you typed when you turned a call down.
    if error && text.starts_with("The user doesn't want to") {
        return text.split_once("the user said:").map_or(Reply::Echo, |(_, typed)| Reply::Typed(typed.trim().to_owned()));
    }
    // A tool of a server may be called the same and be something else.
    let name = if tool.contains("__") { String::new() } else { tool.to_lowercase().replace(['_', '-'], "") };
    if QUESTIONS.contains(&name.as_str()) {
        return Reply::Chosen(chosen(text));
    }
    if HELPERS.contains(&name.as_str()) || reports(text) { Reply::Echo } else { Reply::Shown }
}

/// The answers you gave, each before the question it is about. The numbers in
/// the question are the agent's.
fn chosen(text: &str) -> Vec<String> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?s)"([^"]*)"="(.*?)"(?:, "|\.(?:\s|$)| (?:user notes|selected)|$)"#).expect("a valid pattern"));
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)\d[\d_,.]*|\b(?:{})\b", WORDS.join("|"))).expect("a valid pattern"));
    static NOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"user notes: ([^\n]+)").expect("a valid pattern"));
    // Codex answers in JSON, under a name for each question.
    if let Ok(answer) = serde_json::from_str::<serde_json::Value>(text) {
        let answers = answer["answers"].as_object().into_iter().flatten();
        return answers.flat_map(|(name, own)| own["answers"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).map(move |own| format!("{own} ({})", name.replace(['_', '-'], " ")))).collect();
    }
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(hit) = PAIR.captures_at(text, at) {
        out.push(format!("{} ({})", &hit[2], NUMBERS.replace_all(&hit[1], "")));
        // The mark behind an answer may open the next question.
        at = hit.get(2).map_or(text.len(), |answer| answer.end() + 1);
    }
    out.extend(NOTES.captures_iter(text).map(|hit| hit[1].to_owned()));
    out
}

/// How Codex hands over the instruction files: as a message in your name.
pub fn is_instructions(text: &str) -> bool {
    ["# AGENTS.md instructions", "<user_instructions>"].iter().any(|start| text.trim_start().starts_with(start))
}

/// What was said and shown so far in a session.
#[derive(Default)]
struct Heard<'a> {
    told: Vec<Prose>,
    /// What you asked for last. Its numbers count even far from a matching word.
    asked: Prose,
    looked: Vec<Vec<Pick>>,
    /// Tool answers nobody had to look into yet. Most conversations never write here.
    unread: Vec<&'a str>,
    /// Packages a manifest already had when the agent read it.
    had: BTreeSet<String>,
    /// Instruction files as the log has them.
    given: Vec<Given>,
}

impl Heard<'_> {
    /// Takes in a message of yours.
    fn hear(&mut self, text: &str) {
        self.told.push(std::mem::replace(&mut self.asked, Prose::new(text)));
    }

    /// Where a value that is written now comes from.
    fn origin(&mut self, kind: Kind, pick: &Pick, given: &[Given]) -> From {
        for text in self.unread.drain(..) {
            self.looked.push(facts::picks(text));
            if text.contains("dependencies") {
                self.had.extend(packages::mentioned(&unnumbered(text)));
            }
        }
        let asked = |text: &Prose| match kind {
            Kind::Value => gives(text, pick, Trust::Near),
            Kind::Package => wants(text, package(pick)),
            Kind::Failure | Kind::Assumption | Kind::File => false,
        };
        let holds = |file: &Given| match kind {
            Kind::Value => file.gives(pick),
            Kind::Package => file.names(package(pick)),
            Kind::Failure | Kind::Assumption | Kind::File => false,
        };
        let shown = match kind {
            Kind::Value => self.looked.iter().any(|picks| shows(picks, pick)),
            Kind::Package => self.had.contains(package(pick)),
            Kind::Failure | Kind::Assumption | Kind::File => false,
        };
        if (kind == Kind::Value && gives(&self.asked, pick, Trust::Bare)) || self.told.iter().chain([&self.asked]).any(asked) {
            From::You { clear: kind == Kind::Package || self.told.iter().chain([&self.asked]).any(|text| means(text, pick)) }
        } else if given.iter().chain(&self.given).any(holds) {
            From::Files
        } else if shown {
            From::Project
        } else {
            From::Agent
        }
    }
}

/// What a session left in one project.
#[derive(Default)]
pub struct Trace {
    /// Every value it wrote, with where that came from.
    found: BTreeMap<(String, Kind, Pick), Found>,
    tested: bool,
    pub files: BTreeSet<String>,
    /// A mark for every line it wrote, to know its work again in a commit.
    lines: HashSet<u64>,
}

fn mark(line: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.trim().hash(&mut hasher);
    hasher.finish()
}

impl Trace {
    /// Whether the session wrote this line.
    pub fn wrote(&self, line: &str) -> bool {
        self.lines.contains(&mark(line))
    }

    /// Whether this line of a list names a package that the session put there.
    pub fn installed(&self, line: &str) -> bool {
        self.found.keys().any(|(_, kind, pick)| *kind == Kind::Package && said(line, package(pick)))
    }
}

/// Follows a session with its subagents through everything it wrote, for each
/// of the projects in turn.
pub fn trace(session: &Session, side: &[Session], projects: &mut Projects) -> Vec<Trace> {
    let mut heard = Heard::default();
    let mut out: Vec<Trace> = Vec::new();
    let mut tools: HashMap<&str, &str> = HashMap::new();
    // What the agent said last, when it did nothing after it.
    let mut closing: Option<Prose> = None;
    let start = projects.open[0].root.clone();
    for (own, at, sub) in timeline(session, side) {
        match &own.events[at].kind {
            EventKind::User(text) if !sub && is_instructions(text) => heard.given.push(Given::outside(text.clone())),
            EventKind::User(text) if !sub => {
                // You have read what the agent said as it finished.
                if let Some(last) = closing.take() {
                    traces(&mut out).for_each(|((_, kind, pick), found)| found.answered |= mentions(&last, *kind, pick));
                }
                heard.hear(text);
            }
            EventKind::Result { call, text, error } => match reply(tools.get(call.as_str()).copied().unwrap_or_default(), text, *error) {
                Reply::Shown => heard.unread.push(text),
                Reply::Echo => {}
                // A helper's log cannot hold your words.
                Reply::Typed(text) if !sub => heard.hear(&text),
                Reply::Chosen(answers) if !sub => heard.told.extend(answers.iter().map(|answer| Prose::new(answer))),
                Reply::Typed(_) | Reply::Chosen(_) => {}
            },
            EventKind::Notice(text) if !echoes(text) => heard.unread.push(text),
            EventKind::Agent(text) if !sub && out.iter().any(|trace| !trace.found.is_empty()) => {
                let prose = Prose::new(text);
                traces(&mut out).for_each(|((_, kind, pick), found)| found.mentioned |= mentions(&prose, *kind, pick));
                closing = Some(prose);
            }
            EventKind::User(_) | EventKind::Notice(_) | EventKind::Agent(_) | EventKind::Compaction { .. } => {}
            EventKind::Call { id, name, input } => {
                tools.insert(id, name);
                if !sub {
                    closing = None;
                }
                let done = actions(name, input);
                // A refused write put nothing in the file. A script may write
                // first and fail later, so its writes still count.
                let script = done.iter().any(|action| matches!(action, Action::Shell { .. }));
                if !script && own.result_of(at).is_some_and(|(_, error)| error) {
                    continue;
                }
                let cwd = own.cwd_at(at).map_or(start.as_path(), PathBuf::as_path);
                let new: Vec<_> = done.into_iter().flat_map(|action| written(action, cwd, projects)).collect();
                for (at, file, new) in new {
                    out.resize_with(projects.open.len().max(out.len()), Trace::default);
                    let trace = &mut out[at];
                    for (kind, pick) in new.decisions {
                        // What it wrote again it had decided before.
                        if let Entry::Vacant(new) = trace.found.entry((file.clone(), kind, pick)) {
                            let from = heard.origin(kind, &new.key().2, &projects.open[at].given);
                            new.insert(Found { from, mentioned: false, answered: false });
                        }
                    }
                    trace.tested |= new.test;
                    trace.lines.extend(new.text.lines().map(mark));
                    trace.files.insert(file);
                }
            }
        }
    }
    out
}

/// Everything that was written so far, in any of the projects.
fn traces(all: &mut [Trace]) -> impl Iterator<Item = (&(String, Kind, Pick), &mut Found)> {
    all.iter_mut().flat_map(|trace| &mut trace.found)
}

/// What one action put into a file.
#[derive(Default)]
struct New {
    decisions: Vec<(Kind, Pick)>,
    test: bool,
    text: String,
}

fn written(action: Action, cwd: &Path, projects: &mut Projects) -> Vec<(usize, String, New)> {
    match action {
        Action::Shell { command } => {
            let decisions: Vec<_> = packages::installs(&command).iter().map(|name| (Kind::Package, added_package(name))).collect();
            if decisions.is_empty() {
                return Vec::new();
            }
            projects.manifests(cwd, &command).into_iter().map(|(at, file)| (at, file, New { decisions: decisions.clone(), ..New::default() })).collect()
        }
        Action::Write { path, added, removed } => {
            let Some((at, file)) = absolute(cwd, &path).and_then(|path| projects.place(&path)) else { return Vec::new() };
            let whole = projects.open[at].root.join(&file);
            let decisions = if packages::is_list(&file) {
                let now = facts::read(&whole).unwrap_or_default();
                let new = packages::packages(&file, &now).into_keys().filter(|name| said(&added, name) && !said(&removed, name));
                new.map(|name| (Kind::Package, added_package(&name))).collect()
            } else if facts::is_code(&file) && !only_in_tests(&whole, &added) {
                // An edit that repeats a line did not decide it anew.
                let before: BTreeSet<(Kind, Pick)> = decided(&file, &removed).into_iter().collect();
                decided(&file, &added).into_iter().filter(|decision| !before.contains(decision)).collect()
            } else {
                Vec::new()
            };
            vec![(at, file.clone(), New { decisions, test: facts::is_test(&file) || facts::holds_test(&added), text: added })]
        }
        _ => Vec::new(),
    }
}

/// What a value turns out to be, once it is known where it came from.
enum Verdict {
    Told,
    Read,
    Open(Choice),
}

/// Holds a value to what the project settled, and to where it came from.
fn judge(project: &Project, file: &str, line: usize, kind: Kind, pick: &Pick, found: Found) -> Verdict {
    let earlier = project.settled.about(kind, pick, &project.path(file));
    if earlier.is_some_and(|rule| rule.keeps(pick)) {
        return Verdict::Told;
    }
    match found.from {
        // A value from elsewhere in the project, from what holds for many, or
        // from a number about something else is still not what was settled.
        From::You { clear } if clear || earlier.is_none() => Verdict::Told,
        From::Files if earlier.is_none() => Verdict::Told,
        From::Project if earlier.is_none() => Verdict::Read,
        _ => {
            let choice = Choice::new(kind, pick.clone(), file.to_owned(), line, earlier.map(|rule| rule.answer.clone()));
            Verdict::Open(Choice { mentioned: found.mentioned, answered: found.answered, ..choice })
        }
    }
}

/// What is listed once: one name with one value is one decision, in however
/// many files. An error hidden twice is two.
fn once(file: &str, kind: Kind, pick: &Pick) -> (String, Pick) {
    (if kind == Kind::Failure { file.to_owned() } else { String::new() }, pick.clone())
}

/// Those that need you first come first.
fn sort(choices: &mut [Choice]) {
    choices.sort_by_key(|choice| (choice.settled.is_none(), !choice.rule, choice.mentioned, choice.kind, choice.file.clone(), choice.line));
}

/// What is left of a session's decisions in the code. `None` when nothing is.
fn standing(session: &Session, trace: &Trace, project: &Project) -> Option<Review> {
    let mut files: BTreeMap<&str, Vec<(Kind, Pick, usize)>> = BTreeMap::new();
    let mut out = Review {
        source: Source::Session { agent: session.agent.clone(), session: session.id.clone(), at: ended(session), covers: None },
        choices: Vec::new(),
        unexplained: Vec::new(),
        told: 0,
        read: 0,
        tested: trace.tested,
    };
    let mut known = HashSet::new();
    for ((file, kind, pick), found) in &trace.found {
        let now = files.entry(file).or_insert_with(|| {
            let code = facts::read(&project.root.join(file)).unwrap_or_default();
            let found = decisions(file, &code);
            if !found.is_empty() && project.made(&project.path(file), &code) { Vec::new() } else { found }
        });
        // Only what the code still says is worth your time.
        let Some(line) = now.iter().find(|(other, own, _)| (other, own) == (kind, pick)).map(|(_, _, line)| *line) else { continue };
        let verdict = judge(project, file, line, *kind, pick, *found);
        // The other lists of packages are only held to what was settled.
        if *kind == Kind::Package && !packages::is_manifest(file) && !matches!(&verdict, Verdict::Open(choice) if choice.settled.is_some()) {
            continue;
        }
        match verdict {
            Verdict::Told => out.told += 1,
            Verdict::Read => out.read += 1,
            Verdict::Open(choice) => {
                if known.insert(once(file, *kind, pick)) {
                    out.choices.push(choice);
                }
            }
        }
    }
    sort(&mut out.choices);
    (out.told + out.read + out.choices.len() > 0).then_some(out)
}

/// When the last thing in a session happened.
pub fn ended(session: &Session) -> Option<String> {
    session.events.iter().rev().find_map(|event| event.at.clone())
}

/// Reads one session with its subagents. `None` when nothing it decided is still in the code.
pub fn review(session: &Session, side: &[Session], projects: &mut Projects) -> Option<(Review, Trace)> {
    let trace = trace(session, side, projects).into_iter().next()?;
    standing(session, &trace, &projects.open[0]).map(|review| (review, trace))
}

/// The same for every project the session wrote to, each with its folder.
pub fn reviews(session: &Session, side: &[Session], projects: &mut Projects) -> Vec<(PathBuf, Review)> {
    let traces = trace(session, side, projects);
    projects.open.iter().zip(&traces).filter_map(|(project, trace)| Some((project.root.clone(), standing(session, trace, project)?))).collect()
}

/// A session that may explain a change.
pub struct Witness {
    pub session: String,
    pub trace: Trace,
    /// Whether it went on after the change began. An older one counts only for
    /// a file that still has what it wrote: a branch that was moved onto a
    /// younger commit is older than its start.
    pub recent: bool,
}

/// Where a value came from, whether that was named, and in which session.
type Claim<'a> = (From, bool, &'a str);

/// Explains a change by the sessions on this machine. What none of them wrote
/// is listed apart: somebody or something else put it there.
pub fn explain(project: &Project, mut since: Since, tested: bool, fresh: Vec<(String, Kind, Pick, usize)>, witnesses: &[Witness]) -> Review {
    let mut choices = Vec::new();
    let mut unexplained = Vec::new();
    let (mut told, mut read) = (0, 0);
    // One name with one value may have moved to another file since.
    let mut anywhere: BTreeMap<(Kind, &Pick), Claim> = BTreeMap::new();
    let mut exact: BTreeMap<(&str, Kind, &Pick), Claim> = BTreeMap::new();
    for witness in witnesses {
        for ((file, kind, pick), found) in &witness.trace.found {
            // The strongest claim counts: what you said in one session, another only read.
            let claim = (found.from, found.mentioned, witness.session.as_str());
            let known = exact.entry((file, *kind, pick)).or_insert(claim);
            *known = claim.max(*known);
            if witness.recent && !matches!(kind, Kind::Failure | Kind::Assumption) {
                let known = anywhere.entry((*kind, pick)).or_insert(claim);
                *known = claim.max(*known);
            }
        }
    }
    let mut sessions: BTreeSet<&str> = witnesses.iter().filter(|witness| witness.recent).map(|witness| witness.session.as_str()).collect();
    let mut known = HashSet::new();
    for (file, kind, pick, line) in fresh {
        let origin = exact.get(&(file.as_str(), kind, &pick)).or_else(|| anywhere.get(&(kind, &pick))).copied();
        if origin.is_none() && kind == Kind::Assumption {
            continue;
        }
        sessions.extend(origin.map(|(.., session)| session));
        let (from, mentioned) = origin.map_or((From::Agent, false), |(from, mentioned, _)| (from, mentioned));
        match judge(project, &file, line, kind, &pick, Found { from, mentioned, answered: false }) {
            Verdict::Told => told += 1,
            Verdict::Read => read += 1,
            Verdict::Open(choice) if known.insert(once(&file, kind, &pick)) => match origin {
                Some((.., session)) => choices.push(Choice { session: Some(session.to_owned()), ..choice }),
                None => unexplained.push(choice),
            },
            Verdict::Open(_) => {}
        }
    }
    sort(&mut choices);
    sort(&mut unexplained);
    since.sessions = sessions.into_iter().map(str::to_owned).collect();
    Review { source: Source::Change { since }, choices, unexplained, told, read, tested }
}

/// A file as a tool printed it, without the line numbers in front.
fn unnumbered(text: &str) -> String {
    let bare = |line: &str| line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['\t', '→', ':']).to_owned();
    text.lines().map(|line| bare(line) + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_a_number_is_written_is_no_rule() {
        assert!(!rule("maximum fraction digits") && !rule("minimum fraction digits") && rule("max digits"));
    }

    #[test]
    fn a_value_is_recognised_however_the_agent_words_it() {
        let told = |text: &str, question: &str, answer: &str| mentions(&Prose::new(text), Kind::Value, &Pick { question: question.into(), answer: answer.into() });
        assert!(told("It makes 5 attempts, waiting up to 2, 4, 8 and 16 seconds.", "delay", "2000"), "a row shares its unit");
        assert!(told("Waits 1-3 minutes between polls.", "poll interval ms", "60000"));
        assert!(!told("It makes 5 attempts, waiting up to 2, 4, 8 and 16 seconds.", "delay", "3000"));
        assert!(!told("It waits 2, 4 or 8 seconds.", "max retries", "2"), "a time is no number of retries");
        assert!(told("**Up to 20 files:** four files run at a time, with progress for each.", "concurrency", "4"));
        assert!(!told("The four files are read. One runs at a time.", "max turns", "4"));
        assert!(told("A shared throttle of 600 a minute covers all customers.", "limit", "600"));
        assert!(told("Each customer gets 5 steps at once.", "limit", "5"));
        assert!(!told("There are 5 typed events.", "limit", "5"));
    }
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
        read(&session, &[], repo.path(), &settled.iter().map(|(question, answer)| format!("{question} = {answer}\n")).collect::<String>()).expect("a review")
    }

    fn read(session: &Session, side: &[Session], repo: &Path, settled: &str) -> Option<Review> {
        let project = Project { root: repo.to_path_buf(), inside: String::new(), settled: Settled::read(settled, repo), given: Vec::new(), marked: OnceLock::new(), skipped: Mutex::default() };
        review(session, side, &mut Projects::one(Arc::new(project))).map(|(review, _)| review)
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
    fn a_starting_value_is_not_a_rule() {
        let code = "const state = { windowStart: 0, retryLimit: 4 };\n";
        let found = run(vec![EventKind::User("x".into()), write(code)], code, &[]);
        assert_eq!(found.choices.iter().map(|choice| (choice.question.as_str(), choice.rule)).collect::<Vec<_>>(), [("retry limit", true), ("window start", false)]);
    }

    #[test]
    fn a_measure_needs_something_it_measures() {
        for name in ["max files", "lock ms", "chunk size", "session days", "threshold", "max font size", "avatar size bytes", "text length", "duration seconds", "transition days", "min ms"] {
            assert!(rule(name), "{name}");
        }
        for name in ["size", "minutes", "icon size", "text size", "stroke length", "fade ms", "port", "day ms", "ms per day", "seconds per year", "bytes in a kb"] {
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
        assert!(read(&session, &[], repo.path(), "").is_none());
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
        let found = read(&session, &[], repo.path(), "").unwrap();
        let said: Vec<_> = found.choices.iter().map(|choice| (choice.to_string(), choice.line, choice.mentioned)).collect();
        assert_eq!(said, [("new package zod".into(), 5, false), ("Assumes the clock never goes back.".into(), 1, false), ("an error is ignored".into(), 2, true)]);
        assert!(!found.tested && found.told == 1);
        assert_eq!(read(&session, &[], repo.path(), "package zod = no").unwrap().choices[0].settled.as_deref(), Some("no"));
        assert!(read(&session, &[], repo.path(), "package zod = yes").unwrap().choices.iter().all(|choice| choice.kind != Kind::Package));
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
        let found = read(&main, &[helper], repo.path(), "").unwrap();
        assert_eq!((found.told, found.choices.len()), (2, 1));
        assert!(found.choices[0].question == "max attempts" && !found.choices[0].mentioned);
    }

    #[test]
    fn a_change_is_explained_by_the_strongest_claim() {
        let project = Project { root: PathBuf::from("/nowhere"), inside: String::new(), settled: Settled::default(), given: Vec::new(), marked: OnceLock::new(), skipped: Mutex::default() };
        let witness = |session: &str, recent, file: &str, from| {
            let found = [((file.to_owned(), Kind::Value, pick("max retries", "3")), Found { from, mentioned: false, answered: false })].into();
            Witness { session: session.into(), trace: Trace { found, ..Trace::default() }, recent }
        };
        let explained = |witnesses: &[Witness]| {
            let since = Since { commit: "main".into(), commits: 1, uncommitted: 0, sessions: Vec::new() };
            let review = explain(&project, since, true, vec![("a.ts".into(), Kind::Value, pick("max retries", "3"), 1)], witnesses);
            let by = review.choices.first().and_then(|choice| choice.session.clone());
            (review.told, review.read, by, review.unexplained.len())
        };
        let agent = From::Agent;
        // One session decided it, and the next one only read it.
        assert_eq!(explained(&[witness("one", true, "a.ts", agent), witness("two", true, "a.ts", From::Project)]), (0, 0, Some("one".into()), 0));
        assert_eq!(explained(&[witness("one", true, "a.ts", agent), witness("two", true, "a.ts", From::You { clear: true })]), (1, 0, None, 0));
        // The value moved to another file. An old session knows only its own.
        assert_eq!(explained(&[witness("one", true, "b.ts", agent)]), (0, 0, Some("one".into()), 0));
        assert_eq!(explained(&[witness("one", false, "a.ts", agent)]), (0, 0, Some("one".into()), 0));
        assert_eq!(explained(&[witness("one", false, "b.ts", agent)]), (0, 0, None, 1));
    }

    #[test]
    fn an_instruction_file_has_to_be_about_the_value() {
        let gives = |text: &str, question: &str, answer: &str| gives(&Prose::new(text), &pick(question, answer), Trust::Strict);
        assert!(gives("Always use max retries = 3.", "max retries", "3") && gives("Lock an account for 15 minutes.", "lock ms", "900000") && gives("The limit is 20.", "limit", "20"));
        assert!(!gives("Check on it at least every 20 minutes.", "default swap deadline seconds", "1200"));
        assert!(!gives("Never more than 2 at once.", "max depth", "2") && !gives("Never wait longer than 1 minute.", "max age ms", "60000"));
    }

    #[test]
    fn a_rule_for_all_work_has_to_name_the_value() {
        let gives = |text: &str, question: &str, answer: &str| Given::outside(text.to_owned()).gives(&pick(question, answer));
        assert!(gives("Always use max retries = 3.", "max retries", "3") && gives("Set `requestTimeout` to 1 minute.", "request timeout ms", "60000"));
        assert!(!gives("Stop retrying a failed command after 3 attempts.", "max retries", "3"));
        assert!(!gives("Never set a command timeout longer than 1 minute.", "request timeout ms", "60000"));
        // One word is not enough of a name, and a name elsewhere is no answer.
        assert!(!gives("A command timeout is 1 minute.", "timeout ms", "60000") && !gives("Keep max retries low.\nWait 3 seconds.", "max retries", "3"));
    }

    #[test]
    fn a_number_has_to_be_about_what_was_settled() {
        let clear = |text: &str| means(&Prose::new(text), &pick("max retries", "3"));
        for text in ["Retry 3 times.", "max retries 3 and log errors", "Use 3 retries, not 5", "set the retries to three", "3 attempts are enough", "Max retries: 3", "retry count = 3 please", "3 (How many retries?)", "let it retry (3 times)"] {
            assert!(clear(text), "{text}");
        }
        for text in ["Fix the 3 bugs in the client and add retries", "Fix bug 3 and add retries", "Close #3, it is about retries", "3 open issues are about retries", "3 of the tests for retries fail", "Add retries. Use 3 columns.", "wait 3 seconds and retry"] {
            assert!(!clear(text), "{text}");
        }
        let lock = |text: &str| means(&Prose::new(text), &pick("lock ms", "900000"));
        assert!(lock("Lock it for 15 minutes.") && !lock("Lock it. The build takes 15 minutes."));
    }

    #[test]
    fn a_package_that_is_turned_down_is_not_asked_for() {
        let wants = |text: &str| wants(&Prose::new(text), "zod");
        assert!(["Validate it with zod", "Use Zod, not joi", "Not joi but zod", "I have no idea, take zod"].iter().all(|text| wants(text)));
        assert!(!["Don't add zod", "Validate it without zod.", "Use joi, not zod"].iter().any(|text| wants(text)));
    }

    #[test]
    fn a_tools_answer_is_worth_what_its_giver_is() {
        assert_eq!(reply("Read", "MAX = 3", false), Reply::Shown);
        for (tool, text) in [("Task", "MAX = 3"), ("Agent", "x"), ("spawn_agent", "x"), ("TaskOutput", "<retrieval_status>success</retrieval_status>\n<task_type>local_agent</task_type>\nx")] {
            assert_eq!(reply(tool, text, false), Reply::Echo, "{tool}");
        }
        assert_eq!((reply("mcp__board__task", "limit: 3", false), reply("TaskOutput", "<retrieval_status>success</retrieval_status>\n<task_type>local_bash</task_type>", false)), (Reply::Shown, Reply::Shown));
        let refused = "The user doesn't want to proceed with this tool use. To tell you how to proceed, the user said:\nuse 3 retries";
        assert_eq!((reply("Write", refused, true), reply("Read", refused, false)), (Reply::Typed("use 3 retries".into()), Reply::Shown));
        let both = "Your questions have been answered: \"How many retries, 5 or three?\"=\"3 retries\", \"Where, in 2 files?\"=\"the \"client\"\" user notes: at most 7. You can now continue.";
        let Reply::Chosen(answers) = reply("AskUserQuestion", both, false) else { panic!("no answers") };
        assert_eq!(answers, ["3 retries (How many retries,  or ?)", "the \"client\" (Where, in  files?)", "at most 7. You can now continue."]);
        assert_eq!(reply("request_user_input", r#"{"answers":{"max_retries":{"answers":["3"]}}}"#, false), Reply::Chosen(vec!["3 (max retries)".into()]));
    }

    #[test]
    fn prose_gives_a_value_in_many_ways() {
        assert!(gives(&Prose::new("keep it for 2 weeks"), &pick("retention days", "14"), Trust::Near) && gives(&Prose::new("two weeks"), &pick("retention days", "14"), Trust::Near));
        assert!(gives(&Prose::new("sign out after 1.5 hours"), &pick("session minutes", "90"), Trust::Near) && gives(&Prose::new("add 20% tax"), &pick("tax rate", "0.2"), Trust::Near));
        assert!(gives(&Prose::new("up to 8k tokens"), &pick("max tokens", "8000"), Trust::Near));
        assert!(!gives(&Prose::new("wait 15 minutes"), &pick("columns", "900"), Trust::Near) && !gives(&Prose::new("I am 100% sure"), &pick("max tries", "1"), Trust::Bare));
        assert!(gives(&Prose::new("retry three times"), &pick("max retries", "3"), Trust::Near));
        assert!(gives(&Prose::new("a 10MB upload"), &pick("max size", "10485760"), Trust::Near));
        assert!(gives(&Prose::new("wait 5s"), &pick("timeout", "5000"), Trust::Near) && gives(&Prose::new("a 30-second limit"), &pick("limit seconds", "30"), Trust::Near));
        assert!(gives(&Prose::new("up to 5,000 rows"), &pick("max rows", "5000"), Trust::Near));
        assert!(gives(&Prose::new("`windowMs` (default 60 000)"), &pick("default window ms", "60000"), Trust::Near));
        assert!(gives(&Prose::new("fails with status 400 413"), &pick("fail status", "413"), Trust::Near));
        assert!(!gives(&Prose::new("commits of more than one file wait from 10:00 to 18:00"), &pick("max files", "18"), Trust::Near));
        assert!(!gives(&Prose::new("15 files"), &pick("lock ms", "900000"), Trust::Near) && !gives(&Prose::new("version 3.5"), &pick("max retries", "3"), Trust::Near));
    }
}

//! What the user said in earlier sessions of a project, word for word, so that
//! it holds in the next one without being said again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::words::{cut, hide, line as one_line, typed};
use agent_sessions::seek::{EMPTY, Request, heard, plain, stems};
use agent_sessions::{EventKind, Session, hook, pages};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::folder::{Projects, everywhere};
use crate::lasting::{because, days, sure};
use crate::review::is_instructions;

/// Agents cut a longer note from a hook, so what matters has to fit.
const ROOM: usize = 9_000;
/// What may be added to one request. It comes again with the next, so it is short.
const ASIDE: usize = 3_000;
/// And in how many messages. A longer list is not read.
const FEW: usize = 8;
/// More than this of one message is a paste, and a longer sentence is no rule.
const WHOLE: usize = 4_000;
const LONGEST: usize = 400;
/// Shorter than this is "ok" or "go on".
const SHORTEST: usize = 15;
/// A sentence this sure to hold is told as a session starts.
const HOLDS: f64 = 0.25;
/// And one this sure before all others.
pub const SURE: f64 = 0.65;
/// What the newest message has over the oldest where both are as sure.
const RECENT: f64 = 0.1;
/// Of two messages that share this much of what is special in them, the later one replaces the other.
const SAME: f64 = 0.24;
/// And with this much there is no doubt that it was meant to.
const CLEAR: f64 = 0.5;

/// One message of the user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saying {
    pub at: String,
    pub text: String,
    /// In a folder that holds several projects, those it was about.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub about: BTreeSet<String>,
    /// How often it had been said before.
    #[serde(skip)]
    pub again: usize,
}

/// The folders of one repository: its own and those of its worktrees.
fn roots(repo: &Path) -> Vec<PathBuf> {
    let link = std::fs::read_to_string(repo.join(".git")).ok();
    let main = link.as_deref().and_then(|text| {
        let dir = repo.join(text.trim().strip_prefix("gitdir:")?.trim());
        let git = dir.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "worktrees"))?.parent()?;
        git.parent()?.canonicalize().ok()
    });
    let main = main.unwrap_or_else(|| repo.to_path_buf());
    let trees = std::fs::read_dir(main.join(".git/worktrees")).into_iter().flatten().filter_map(Result::ok);
    let trees = trees.filter_map(|entry| PathBuf::from(std::fs::read_to_string(entry.path().join("gitdir")).ok()?.trim()).parent()?.canonicalize().ok());
    let mut out = vec![main.clone()];
    out.extend(trees.filter(|tree| *tree != main));
    out
}

/// Where a conversation stood, seen from a repository.
enum Place {
    Inside,
    /// Above it, with the ways its calls may name the repository.
    Above([String; 2]),
}

fn place(cwd: &Path, roots: &[PathBuf]) -> Option<Place> {
    roots.iter().find_map(|root| {
        if cwd.starts_with(root) {
            // A repository inside this one is a project of its own.
            return (!cwd.is_dir() || hook::project(cwd) == *root).then_some(Place::Inside);
        }
        let inner = root.strip_prefix(cwd).ok()?;
        Some(Place::Above([root.to_string_lossy().into_owned(), format!("{}/", inner.to_string_lossy())]))
    })
}

/// What the user typed in a conversation that concerns the repository. One that
/// was held above it may have been about several: there an errand counts only
/// when the agent then went into this one, and lasting words when it ever did.
fn sayings(session: &Session, roots: &[PathBuf], projects: Option<&Projects>) -> Vec<Saying> {
    let Some(place) = session.cwd.as_deref().and_then(|cwd| place(cwd, roots)) else { return Vec::new() };
    let mut out: Vec<(Saying, bool)> = Vec::new();
    let mut open = false;
    for event in &session.events {
        match &event.kind {
            EventKind::User(text) if !is_instructions(text) => {
                let said = tidy(text).map(|text| (Saying { at: event.at.clone().unwrap_or_default(), text, ..Saying::default() }, matches!(place, Place::Inside)));
                open = said.is_some();
                out.extend(said);
            }
            EventKind::Call { input, .. } if let (Place::Above(names), true, Some(last)) = (&place, open, out.last_mut()) && !last.1 => {
                let input = input.to_string();
                last.1 = names.iter().any(|name| input.contains(name));
            }
            EventKind::Call { input, .. } if let (Some(projects), true, Some((saying, _))) = (projects, open, out.last_mut()) => {
                saying.about.extend(projects.touched(&input.to_string()));
            }
            _ => {}
        }
    }
    let ever = out.iter().any(|(_, here)| *here);
    out.into_iter().filter(|(saying, here)| *here || ever && parts(&saying.text).iter().any(|part| part.sure > 0.5)).map(|(saying, _)| saying).collect()
}

/// A message as it is passed on: without what was pasted into it, and on one line.
fn tidy(text: &str) -> Option<String> {
    let own = one_line(&unpasted(&typed(text)));
    // After a command of the agent, such as `/plan`, come the words of the user.
    let own = if own.starts_with('/') { own.split_once(' ').map(|(_, rest)| rest.to_owned())? } else { own };
    if own.chars().count() < SHORTEST || own.starts_with(['<', '{']) {
        return None;
    }
    Some(cut(&hide(&own), WHOLE))
}

/// Without the lines that a terminal or a program wrote, and without a page
/// that someone else did: under a heading begins no message of a person.
fn unpasted(text: &str) -> String {
    static PRINTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\s*(?:[❯⏵⎿✻✽✢✶●⏺⚠↳│┃╭╰├└┌┐─━]|\$ |>>> |@@ |diff --git |[+-]{3} [ab]/|at \S+[:(]\S*\d+\)?$|at <|Traceback |npm (?:ERR|error)|error\[\w+\]: |",
            r"\w+(?:Error|Exception): |\[?\d{4}-\d\d-\d\d[T ]\d\d:\d\d|\S+@\S+[:~][^ ]*[$#%] ?)"
        ))
        .expect("a valid pattern")
    });
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:#{1,4} \S|\*\*[^*]+\*\*:?\s*$|- \*\*)").expect("a valid pattern"));
    let mut lines: Vec<&str> = text.lines().filter(|line| !PRINTED.is_match(line)).collect();
    if lines.iter().filter(|line| HEADING.is_match(line)).count() > 1 {
        let page = lines.iter().position(|line| HEADING.is_match(line)).unwrap_or(lines.len());
        lines.truncate(page);
    }
    lines.join("\n")
}

/// The messages the user does not want to be told again, in lower case.
fn forgotten(file: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Everything that may be told, oldest first. Said twice, it counts as said the last time.
fn order(sayings: Vec<Saying>, forgotten: &BTreeSet<String>) -> Vec<Saying> {
    let mut last: BTreeMap<String, Saying> = BTreeMap::new();
    let mut times: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for saying in sayings {
        let text = saying.text.to_lowercase();
        // A conversation that was gone on with holds its start once more.
        times.entry(text.clone()).or_default().insert(saying.at.clone());
        if !forgotten.contains(&text) && last.get(&text).is_none_or(|kept| kept.at < saying.at) {
            last.insert(text, saying);
        }
    }
    let mut out: Vec<Saying> = last.into_iter().map(|(text, saying)| Saying { again: times[&text].len() - 1, ..saying }).collect();
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

fn read_with(repo: &Path) -> (Vec<Saying>, PathBuf, BTreeSet<String>) {
    let roots = roots(repo);
    let file = pages::store("unsaid-forgotten", &roots[0]);
    let forgotten = forgotten(&file);
    let projects = Projects::inside(&roots[0]);
    let all = pages::read("unsaid-said", &roots, |session| sayings(session, &roots, projects.as_ref())).into_iter().flatten().collect();
    (order(all, &forgotten), file, forgotten)
}

/// Everything the user said in this project, oldest first.
pub fn read(repo: &Path) -> Vec<Saying> {
    read_with(repo).0
}

/// Stops telling every message that holds these words. Returns the messages.
pub fn forget(repo: &Path, words: &str) -> anyhow::Result<Vec<Saying>> {
    let (mut all, file, mut forgotten) = read_with(repo);
    let words = words.to_lowercase();
    all.retain(|saying| saying.text.to_lowercase().contains(&words));
    forgotten.extend(all.iter().map(|saying| saying.text.to_lowercase()));
    pages::write(&file, &serde_json::to_string(&forgotten)?)?;
    Ok(all)
}

/// The sentences of a message. A dot inside `6.90` or `a.ts` ends none.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut signs = text.char_indices().peekable();
    while let Some((at, sign)) = signs.next() {
        let ends = matches!(sign, '。' | '！' | '？') || matches!(sign, '.' | '!' | '?' | ';') && signs.peek().is_none_or(|(_, next)| next.is_whitespace());
        if ends {
            out.push(text[from..at + sign.len_utf8()].trim());
            from = at + sign.len_utf8();
        }
    }
    out.push(text[from..].trim());
    out.retain(|sentence| !sentence.is_empty());
    out
}

/// A sentence, and how sure it is that it holds beyond the day it was said.
struct Part<'a> {
    text: &'a str,
    sure: f64,
    /// It was said for a while, and that is over.
    over: bool,
}

/// The day of a time as the logs have it, counted from the first of 1970.
fn day(at: &str) -> Option<i64> {
    let number = |from: usize, to: usize| at.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    // March is the first month, so that a leap day is the last of its year.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    Some(year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + (month * 153 + 2) / 5 + day - 719_469)
}

fn today() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| (time.as_secs() / 86_400) as i64)
}

fn parts(text: &str) -> Vec<Part<'_>> {
    let list = sentences(text);
    let last = list.len().saturating_sub(1);
    // One that is longer than a rule was pasted.
    let judge = |(at, text): (usize, &'_ str)| if text.chars().count() > LONGEST { 0.0 } else { sure(text, at == 0, at == last) };
    list.iter().enumerate().map(|(at, text)| Part { text, sure: judge((at, text)), over: false }).collect()
}

/// Whether two texts say the same thing, one of them perhaps in more words. The
/// invoice export and the order export are two things, however alike the rest is.
pub fn same(one: &BTreeSet<String>, other: &BTreeSet<String>) -> bool {
    let (less, more) = if one.len() < other.len() { (one, other) } else { (other, one) };
    less.len() > 1 && less.len() * 3 >= more.len() * 2 && less.is_subset(more)
}

/// The words of a text that say what it is about, for `same`.
pub fn telling(text: &str) -> BTreeSet<String> {
    let mut words = stems(text);
    words.retain(|word| !EMPTY.contains(&word.as_str()));
    words
}

/// Everything the user said, by its words.
struct Past<'a> {
    all: &'a [Saying],
    parts: Vec<Vec<Part<'a>>>,
    words: Vec<BTreeSet<String>>,
    /// How often each message had been said before, in these words or nearly.
    again: Vec<usize>,
    /// What a word says about a message that holds it: more, the fewer do.
    worth: BTreeMap<String, f64>,
}

impl<'a> Past<'a> {
    fn new(all: &'a [Saying]) -> Self {
        let today = today();
        let mut parts: Vec<Vec<Part>> = all.iter().map(|saying| parts(&saying.text)).collect();
        for (parts, saying) in parts.iter_mut().zip(all) {
            let age = day(&saying.at).map_or(0, |day| today - day);
            for part in parts.iter_mut().filter(|part| days(part.text).is_some_and(|days| age >= days)) {
                (part.sure, part.over) = (0.0, true);
            }
        }
        let words: Vec<BTreeSet<String>> = all.iter().map(|saying| stems(&saying.text)).collect();
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for word in words.iter().flatten() {
            *count.entry(word.clone()).or_default() += 1;
        }
        let size = all.len().max(30) as f64;
        let worth = count.into_iter().map(|(word, count)| (word, (size / count as f64).ln())).collect();
        let mut past = Self { all, parts, words, again: all.iter().map(|saying| saying.again).collect(), worth };
        let lasting: Vec<(usize, BTreeSet<String>)> = (0..all.len()).filter(|at| past.lasting(*at).next().is_some()).map(|at| (at, telling(&all[at].text))).collect();
        for (place, (at, words)) in lasting.iter().enumerate() {
            past.again[*at] += lasting[..place].iter().filter(|(_, before)| same(before, words)).map(|(before, _)| 1 + all[*before].again).sum::<usize>();
        }
        past
    }

    /// How much two messages are about the same thing, from 0 to 1.
    fn alike(&self, one: usize, other: usize) -> f64 {
        let sum = |words: &mut dyn Iterator<Item = &String>| words.map(|word| self.worth.get(word).map_or(0.0, |worth| worth * worth)).sum::<f64>();
        let size = sum(&mut self.words[one].iter()) * sum(&mut self.words[other].iter());
        sum(&mut self.words[one].intersection(&self.words[other])) / size.sqrt().max(1e-9)
    }

    /// The sentences of a message that may hold.
    fn lasting(&self, at: usize) -> impl Iterator<Item = usize> {
        self.parts[at].iter().enumerate().filter(|(_, part)| part.sure >= HOLDS).map(|(part, _)| part)
    }

    /// The later message that most likely says something lasting about the same thing.
    fn later(&self, at: usize, least: f64) -> Option<usize> {
        let apart = |other: usize| {
            let (one, two) = (&self.all[at].about, &self.all[other].about);
            !one.is_empty() && !two.is_empty() && one.is_disjoint(two)
        };
        let lasting = (at + 1..self.all.len()).filter(|other| self.parts[*other].iter().any(|part| part.sure >= HOLDS) && !apart(*other));
        lasting.map(|other| (self.alike(at, other), other)).filter(|(alike, _)| *alike >= least).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, other)| other)
    }

    /// These sentences of each message, as far as the room allows: the first of them first.
    fn fit(&self, order: impl Iterator<Item = (usize, usize)>, room: usize) -> Vec<(usize, BTreeSet<usize>)> {
        let mut chosen: Vec<(usize, BTreeSet<usize>)> = Vec::new();
        let mut left = room;
        for (at, part) in order {
            let known = chosen.iter().position(|(other, _)| *other == at);
            // The date in front of a new line, and a mark where something is left out.
            let size = self.parts[at][part].text.chars().count() + 3 + if known.is_some() { 0 } else { 15 };
            if size <= left {
                left -= size;
                match known {
                    Some(known) => {
                        chosen[known].1.insert(part);
                    }
                    None => chosen.push((at, BTreeSet::from([part]))),
                }
            }
        }
        chosen
    }

    fn told(&self, chosen: &[(usize, BTreeSet<usize>)]) -> Vec<Saying> {
        chosen.iter().map(|(at, kept)| Saying { again: self.again[*at], ..excerpt(&self.all[*at], &self.parts[*at], kept) }).collect()
    }
}

/// What still holds of everything that was said, each part oldest first: what is
/// sure to, and what may, as far as it fits. What a later message about the same
/// thing replaced is left out.
fn pick(all: &[Saying], room: usize) -> ([Vec<Saying>; 2], Vec<[Saying; 2]>) {
    let past = Past::new(all);
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (at, parts) in past.parts.iter().enumerate() {
        found.extend(parts.iter().enumerate().filter(|(_, part)| part.sure >= HOLDS).map(|(part, text)| (text.sure, at, part)));
    }
    // One that was surely a rule and is replaced in quite other words may hold beside it.
    let doubtful: Vec<(usize, usize)> = found.iter().filter(|(sure, at, _)| *sure >= SURE && past.later(*at, SAME).is_some_and(|later| past.alike(*at, later) < CLEAR && !changes(&all[later].text))).map(|(_, at, part)| (*at, *part)).collect();
    found.retain(|(_, at, _)| past.later(*at, SAME).is_none());
    // Where room is short, a later word is more likely to be the one that counts.
    // So is one that had to be said again.
    let worth = |one: &(f64, usize, usize)| one.0 + RECENT * one.1 as f64 / all.len() as f64 + RECENT * past.again[one.1].min(3) as f64;
    found.sort_by(|a, b| worth(b).total_cmp(&worth(a)).then(b.1.cmp(&a.1)));
    let (sure, may): (Vec<_>, Vec<_>) = found.into_iter().partition(|(sure, ..)| *sure >= SURE);
    let mut left = room;
    let mut told = Vec::new();
    let blocks = [sure, may].map(|found| {
        let mut chosen = past.fit(found.into_iter().map(|(_, at, part)| (at, part)), left);
        chosen.sort_by_key(|(at, _)| *at);
        told.extend(chosen.iter().flat_map(|(at, parts)| parts.iter().map(|part| (*at, *part))));
        let block = past.told(&chosen);
        left = left.saturating_sub(block.iter().map(|saying| line(saying).chars().count() + 1).sum());
        block
    });
    told.extend(doubtful);
    told.sort_unstable();
    let open = unclear(&past, &told);
    (blocks, open)
}

/// The rules that are sure enough to be offered to everyone who works here, each short enough for a list.
pub fn rules(repo: &Path, most: usize) -> Vec<Saying> {
    single(repo, SURE, most)
}

/// Everything that may be a rule, to hold code to where it says something definite.
pub fn definite(repo: &Path) -> Vec<Saying> {
    single(repo, HOLDS, LONGEST)
}

/// The sentences that are this sure to hold, oldest first.
fn single(repo: &Path, least: f64, most: usize) -> Vec<Saying> {
    listed(&read(repo), least, most)
}

/// The rules that other projects may hear of.
fn firm(all: &[Saying]) -> Vec<Saying> {
    listed(all, SURE, LONGEST / 2)
}

fn listed(all: &[Saying], least: f64, most: usize) -> Vec<Saying> {
    let past = Past::new(all);
    let mut known = BTreeSet::new();
    let mut out = Vec::new();
    for (at, parts) in past.parts.iter().enumerate().filter(|(at, _)| past.later(*at, SAME).is_none()) {
        let rules = parts.iter().filter(|part| part.sure >= least && (SHORTEST..=most).contains(&part.text.chars().count()));
        out.extend(rules.filter(|part| known.insert(part.text.to_lowercase())).map(|part| Saying { text: part.text.to_owned(), again: past.again[at], ..all[at].clone() }));
    }
    out
}

/// What the user said earlier about what they ask now, the best match first:
/// the sentences that share the rarest words with it, and those that hold
/// before the others. What the agent has `heard` in this session is left out.
/// Where the request names a project of the folder, only that one counts.
fn matching(all: &[Saying], asked: &str, projects: Option<&Projects>, heard: impl Fn(&str) -> bool) -> Vec<Saying> {
    let past = Past::new(all);
    let subject = subject(asked);
    let words: Vec<Vec<BTreeSet<String>>> = past.parts.iter().map(|parts| parts.iter().map(|part| stems(part.text)).collect()).collect();
    let Some(request) = Request::new(&subject, past.words.iter().map(|words| words.iter().collect()).collect()) else { return Vec::new() };
    let wanted = projects.map(|projects| projects.named(asked)).unwrap_or_default();
    let elsewhere = |at: usize| {
        let about = || all[at].about.iter().cloned().chain(projects.into_iter().flat_map(|projects| projects.named(&all[at].text))).collect::<BTreeSet<_>>();
        !wanted.is_empty() && { let about = about(); !about.is_empty() && about.is_disjoint(&wanted) }
    };
    // A long request is about more than any one sentence, so only its rarest words are asked for.
    let mut rare: Vec<f64> = stems(&subject).into_iter().map(|word| request.shares(&BTreeSet::from([word]))).collect();
    rare.sort_by(|a, b| b.total_cmp(a));
    let whole: f64 = rare.iter().take(5).sum();
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (at, words) in words.iter().enumerate().filter(|(at, _)| !elsewhere(*at)) {
        // The sentence beside a rule may be the one that names the thing.
        let shares = words.iter().map(|words| request.shares(words)).fold(0.0, f64::max);
        for (part, text) in past.parts[at].iter().enumerate().filter(|(_, part)| !part.over) {
            let shares = if text.sure < 0.2 { request.shares(&words[part]) } else { shares };
            found.push((shares * (0.1 + text.sure), at, part));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    // An errand is done, so it has to be about the very same thing. A rule may share less with the request.
    let least = (whole * 0.12).max(1e-9);
    let mut order: Vec<(usize, usize)> = Vec::new();
    for (_, at, part) in found.into_iter().filter(|(value, ..)| *value >= least) {
        // What replaced it comes with it, and before it.
        if let Some(later) = past.later(at, SAME).filter(|later| !elsewhere(*later)) {
            order.extend(past.lasting(later).map(|part| (later, part)));
        }
        order.push((at, part));
    }
    let mut known = BTreeSet::new();
    order.retain(|(at, part)| known.insert((*at, *part)) && !heard(past.parts[*at][*part].text));
    let mut messages = BTreeSet::new();
    order.retain(|(at, _)| messages.contains(at) || messages.len() < FEW && messages.insert(*at));
    past.told(&past.fit(order.into_iter(), ASIDE))
}

/// What a request is about: it without the words that only say what to do with
/// it, which half of all requests share. As it is, when little else is left.
fn subject(asked: &str) -> String {
    static TASK: LazyLock<Regex> = LazyLock::new(|| {
        let words = [
            "improve|update|fix|check|change|look|continue|finish|handle|start|show|create|implement|adjust|correct|clean|please",
            "gelistir|iyilestir|duzelt|guncelle|hallet|degistir|kontrol|devam|bitir|incele|goster|olustur|hazirla|duzenle|calistir",
            "verbesser|aktualisier|korrigier|behebe|pruf|ander|zeig|erstell|anpass|mejora|actualiza|arregla|revisa|cambia|muestra|crea|corrige|ameliore|verifie|montre|modifie",
        ];
        Regex::new(&format!("^(?:{})", words.join("|"))).expect("a valid pattern")
    });
    let plain = |word: &str| word.chars().flat_map(char::to_lowercase).filter_map(plain).collect::<String>();
    let rest = asked.split_whitespace().filter(|word| !TASK.is_match(&plain(word))).collect::<Vec<_>>().join(" ");
    if stems(&rest).len() < 3 { asked.to_owned() } else { rest }
}

/// Sentences that cannot both hold, where nothing tells which one does: the
/// words are too different to be sure that the later one was meant to replace
/// the other.
fn unclear(past: &Past, told: &[(usize, usize)]) -> Vec<[Saying; 2]> {
    const MOST: usize = 3;
    let words: Vec<BTreeSet<String>> = told.iter().map(|(at, part)| telling(past.parts[*at][*part].text)).collect();
    let worth = |words: &mut dyn Iterator<Item = &String>| words.map(|word| past.worth.get(word).copied().unwrap_or(0.0)).sum::<f64>();
    let mut out: Vec<(f64, [Saying; 2])> = Vec::new();
    for (place, (at, part)) in told.iter().enumerate() {
        for (other, (later, second)) in told.iter().enumerate().skip(place + 1).filter(|(_, (later, second))| later != at && past.parts[*later][*second].sure >= SURE && past.parts[*at][*part].sure >= SURE) {
            let both = words[place].intersection(&words[other]).count();
            let alike = worth(&mut words[place].intersection(&words[other])) / worth(&mut words[place].union(&words[other])).max(1e-9);
            let (one, two) = (past.parts[*at][*part].text, past.parts[*later][*second].text);
            if both > 1 && alike >= 0.25 && contrary(one, two) {
                let say = |at: usize, text: &str| Saying { text: text.to_owned(), ..past.all[at].clone() };
                out.push((alike, [say(*at, one), say(*later, two)]));
            }
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().take(MOST).map(|(_, pair)| pair).collect()
}

/// Whether a text says itself that something is different now.
fn changes(text: &str) -> bool {
    static NOW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:from now on|no longer|any ?more|instead|now|changed?|new rule|bundan (?:sonra|b[oö]yle)|art[ıi]k|yerine|de[gğ]i[sş]ti|ab (?:jetzt|sofort)|nicht mehr|jetzt|statt|a partir de ahora|ya no|ahora|en vez|d[eé]sormais|maintenant|au lieu)\b").expect("a valid pattern")
    });
    NOW.is_match(text)
}

/// Whether two sentences about one thing cannot both hold: another number of
/// the same unit, or one says no.
fn contrary(one: &str, other: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+(?:[.,]\d+)?)\s*(%|\p{L}+)").expect("a valid pattern"));
    static NO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:no|not|never|don'?t|doesn'?t|without|stop|nicht|kein\w*|nie|ohne|nunca|sin|jamais|pas|asla|hi[cç]bir|yok|yasak|de[gğ]il|istemiyor\w*|\w{2,}m[ae]|\w{2,}m[ae]y[ıi]n|\w{2,}m[ae]s[ıi]n\w*|\w{2,}m[ıiuü]yoruz)\b").expect("a valid pattern")
    });
    let numbers = |text: &str| NUMBER.captures_iter(text).map(|found| (found[2].to_lowercase().chars().take(4).collect::<String>(), found[1].replace(',', "."))).collect::<BTreeMap<_, _>>();
    let (a, b) = (numbers(one), numbers(other));
    let differs = a.iter().any(|(unit, number)| b.get(unit).is_some_and(|other| other != number)) && a.iter().all(|(unit, number)| b.get(unit) != Some(number));
    differs || NO.is_match(one) != NO.is_match(other)
}

/// A message with a mark where something is left out.
fn excerpt(saying: &Saying, parts: &[Part], kept: &BTreeSet<usize>) -> Saying {
    let mut text = String::new();
    let mut next = 0;
    for part in kept {
        text.push_str(if *part > next { "… " } else { "" });
        text.push_str(parts[*part].text);
        text.push(' ');
        next = part + 1;
    }
    Saying { text: text.trim_end().to_owned(), ..saying.clone() }
}

/// What goes with a request: what the user said about it in sessions before
/// this one. `log` holds what this session has already heard.
pub fn recall(repo: &Path, asked: &str, log: &str) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project that may matter here, the best match first, word for word. The requests in it are done. What it says about how things are here, or how the user wants them, still holds: follow it without being asked, and say where you did. Where two lines differ, the one with the later date holds.";
    let all = read(repo);
    let asked = one_line(&typed(asked));
    let lines = matching(&all, &asked, Projects::inside(repo).as_ref(), |text| asked.contains(text) || heard(log, text)).iter().map(line).collect::<Vec<_>>().join("\n");
    (!lines.is_empty()).then(|| format!("{HEAD}\n{lines}"))
}

/// Why agents hear a message or do not, in one line for each sentence of it.
pub fn why(repo: &Path, wanted: &str) -> Vec<(Saying, Vec<String>)> {
    let all = read(repo);
    let past = Past::new(&all);
    let wanted = wanted.to_lowercase();
    let quote = |words: Vec<String>| words.iter().map(|word| format!("\"{word}\"")).collect::<Vec<_>>().join(", ");
    let explain = |(at, saying): (usize, &Saying)| {
        let later = past.later(at, SAME);
        let of = |part: &Part| {
            let what = if past.parts[at].len() > 1 { format!("\"{}\": ", cut(part.text, 60)) } else { String::new() };
            let percent = (part.sure * 100.0).round();
            let state = match later {
                _ if part.over => "no longer told: it was said for a while, and that is over".to_owned(),
                Some(later) if part.sure >= HOLDS => format!("no longer told: \"{}\" of {} is about the same thing", cut(&all[later].text, 60), all[later].at.get(..10).unwrap_or("a later day")),
                _ if part.sure >= SURE => format!("told at every start: {} sound like a rule ({percent}%)", quote(because(part.text))),
                _ if part.sure >= HOLDS => format!("told at a start that has room: {} may be a rule ({percent}%)", quote(because(part.text))),
                _ => format!("told only with a request about it: it sounds like an errand ({percent}% a rule)"),
            };
            format!("{what}{state}")
        };
        let mut lines: Vec<String> = past.parts[at].iter().map(of).collect();
        // The words by which a request finds it, as they stand in the message.
        let mut words: Vec<(f64, String)> = Vec::new();
        for word in saying.text.split(|sign: char| !sign.is_alphanumeric()).filter(|word| word.chars().count() > 2) {
            let value = stems(word).iter().filter(|stem| !EMPTY.contains(&stem.as_str())).filter_map(|stem| past.worth.get(stem)).copied().fold(0.0, f64::max);
            if value > 0.0 && !words.iter().any(|(_, known)| known.eq_ignore_ascii_case(word)) {
                words.push((value, word.to_owned()));
            }
        }
        words.sort_by(|a, b| b.0.total_cmp(&a.0));
        words.truncate(5);
        if !words.is_empty() {
            lines.push(format!("a request finds it by {}", quote(words.into_iter().map(|(_, word)| word).collect())));
        }
        (Saying { again: past.again[at], ..saying.clone() }, lines)
    };
    all.iter().enumerate().filter(|(_, saying)| saying.text.to_lowercase().contains(&wanted)).map(explain).collect()
}

pub fn line(saying: &Saying) -> String {
    let again = if saying.again > 0 { format!(", said {} times", saying.again + 1) } else { String::new() };
    let about = if saying.about.len() == 1 { saying.about.iter().map(|name| format!(", about {name}")).collect() } else { String::new() };
    format!("- {}{again}{about}: {}", saying.at.get(..10).unwrap_or("earlier"), cut(&saying.text, LONGEST))
}

/// What an agent is told as its session starts, in at most `used` less than all the room there is.
pub fn tell(repo: &Path, used: usize) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project about how things are here, or how the user wants them, oldest first, word for word. It still holds unless a later line changes it: follow it without being asked, and say where you did.";
    const MAY: &str = "This was said too. Requests in it are done, but it may hold something that still counts:";
    const OTHERS: &str = "The user said this in several other projects beside this one, so it is likely to hold here too, unless something here says otherwise:";
    const UNCLEAR: &str = "These differ, and nothing says which one holds. When your work depends on it, ask the user before you start; if nobody can answer, take the later one and say so:";
    let all = read(repo);
    let others = everywhere(repo, &firm(&all));
    if all.is_empty() && others.is_empty() {
        return None;
    }
    let block = |head: &str, lines: Vec<String>| (!lines.is_empty()).then(|| format!("{head}\n{}", lines.join("\n")));
    let others = block(OTHERS, others.iter().map(|(saying, projects)| format!("- in {projects} projects: {}", saying.text)).collect());
    let left = ROOM.saturating_sub(used + others.as_ref().map_or(0, |text| text.chars().count()));
    let ([sure, may], open) = pick(&all, left.saturating_sub(HEAD.len() + MAY.len() + 100));
    let more = all.len().saturating_sub(sure.len() + may.len());
    let more = (more > 0).then(|| format!("({more} more: `unsaid said <word>` finds them)"));
    let lines = |told: &[Saying]| told.iter().map(line).collect::<Vec<_>>();
    let told = [block(HEAD, lines(&sure)), block(MAY, lines(&may)), others, more].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    // Its lines stand above as well, so it is left out where there is no room.
    let open = block(UNCLEAR, open.iter().map(|[one, other]| format!("{}\n  and {}", line(one), &line(other)[2..])).collect());
    match open {
        Some(open) if used + told.chars().count() + open.chars().count() < ROOM => Some(format!("{told}\n\n{open}")),
        _ => Some(told),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(day: usize, text: &str) -> Saying {
        Saying { at: format!("2026-12-{day:02}T10:00:00Z"), text: text.into(), ..Saying::default() }
    }

    #[test]
    fn a_message_is_passed_on_without_what_was_pasted_into_it() {
        assert_eq!(tidy("Fix this\n```\nerror 14\n```\nand  keep it small").as_deref(), Some("Fix this and keep it small"));
        for text in ["ok", "devam et", "/compact", "[Image #4]", "{\"a\": \"some json here\"}"] {
            assert_eq!(tidy(text), None, "{text}");
        }
    }

    #[test]
    fn above_the_project_only_what_was_about_it_counts() {
        let root = PathBuf::from("/work/shop");
        let kind = |text: &str| EventKind::User(text.into());
        let call = |command: &str| EventKind::Call { id: "1".into(), name: "Bash".into(), input: serde_json::json!({ "command": command }) };
        let session = |cwd: &str, kinds: Vec<EventKind>| Session {
            agent: "claude".into(),
            id: "a".into(),
            conversation: None,
            cwd: Some(cwd.into()),
            sidechain: false,
            events: kinds.into_iter().map(|kind| agent_sessions::Event { cwd: None, at: None, kind }).collect(),
        };
        let texts = |session: &Session| sayings(session, std::slice::from_ref(&root), None).into_iter().map(|saying| saying.text).collect::<Vec<_>>();
        let talk = || vec![kind("Fix the footer of the blog"), call("cat blog/a.ts"), kind("Never push on a Friday"), kind("Now the cart of the shop"), call("cat shop/cart.ts")];
        assert_eq!(texts(&session("/work", talk())), ["Never push on a Friday", "Now the cart of the shop"]);
        assert_eq!(texts(&session("/work", talk()[..3].to_vec())).len(), 0);
        assert_eq!(texts(&session("/work/shop", talk())).len(), 3);
        assert_eq!(texts(&session("/work/blog", talk())).len(), 0);
    }

    fn texts(sayings: &[Saying]) -> Vec<&str> {
        sayings.iter().map(|saying| saying.text.as_str()).collect()
    }

    #[test]
    fn what_holds_is_told_and_what_is_done_is_not() {
        let all = [
            say(1, "add a price column to the services table. money is always whole cents"),
            say(2, "move the logo 4px to the left"),
            say(3, "commit et ama mesajlar hep ingilizce olsun"),
            say(4, "why is the build red?"),
            say(5, "rename Card.tsx to Tile.tsx"),
            say(6, "wir schreiben Preise immer mit Komma, nie mit Punkt"),
        ];
        let ([sure, may], _) = pick(&all, 2_000);
        let told = [texts(&sure), texts(&may)].concat().join("\n");
        for rule in ["money is always whole cents", "mesajlar hep ingilizce olsun", "immer mit Komma"] {
            assert!(told.contains(rule), "{rule} is missing in {told}");
        }
        for errand in ["the logo", "why is the build red", "Tile.tsx"] {
            assert!(!told.contains(errand), "{errand} is over: {told}");
        }
    }

    #[test]
    fn a_rule_is_told_before_what_may_be_one_and_an_errand_beside_it_is_left_out() {
        let mut all = vec![say(1, "Rename a.ts to b.ts. We never deploy on a Friday.")];
        all.extend((2..28).map(|n| say(n, &format!("Move picture {n} over there"))));
        let ([sure, _], _) = pick(&all, 200);
        assert_eq!(texts(&sure), ["… We never deploy on a Friday."]);
    }

    #[test]
    fn the_later_word_replaces_the_earlier_one() {
        let mut all = vec![say(1, "customers can always cancel a booking until 2 hours before the pickup"), say(9, "customers can always cancel a booking until 4 hours before the pickup")];
        all.extend((10..28).map(|n| say(n, &format!("Move picture {n} over there"))));
        let ([sure, may], _) = pick(&all, 2_000);
        let told = [texts(&sure), texts(&may)].concat().join("\n");
        assert!(told.contains("4 hours") && !told.contains("2 hours"), "{told}");
        // Said in other words it is not sure to be the same thing, so both are told, the later one first.
        all[1] = say(9, "drivers stood in front of a closed door again, so from now on the pickup is free to cancel only until 4 hours before");
        let found = matching(&all, "Write the text about how to cancel a pickup", None, |_| false);
        assert!(found[0].text.contains("4 hours"), "{found:?}");
    }

    #[test]
    fn a_request_finds_what_was_said_about_it_long_ago() {
        let mut all = vec![say(1, "Rename the button. The reset links die after 45 minutes."), say(2, "telefonları başında 00 ile tutuyoruz")];
        all.extend((0..400).map(|n| say(3, &format!("We changed row {n} of the product list, it is not blue"))));
        let found = |asked: &str, heard: &str| matching(&all, asked, None, |text| heard.contains(text)).into_iter().map(|saying| saying.at[8..10].to_owned()).collect::<Vec<_>>();
        assert_eq!(found("Write src/tokens.ts with an export resetLinkExpired(at)", ""), ["01"]);
        assert_eq!(found("Add a function storedPhone(input)", ""), ["02"]);
        assert_eq!(found("Add a function storedPhone(input)", "telefonları başında 00 ile tutuyoruz"), [""; 0], "it has heard that");
        assert_eq!(found("Change a row of the product list", ""), [""; 0], "what everything is about tells nothing");
        assert_eq!(found("reset it", ""), [""; 0]);
    }

    #[test]
    fn a_pasted_sentence_is_no_rule_and_a_long_line_is_cut() {
        let paste = format!("we always {}", "log every line of it ".repeat(40));
        assert_eq!(parts(&paste)[0].sure, 0.0);
        assert!(line(&say(1, &paste)).chars().count() < LONGEST + 20);
    }

    #[test]
    fn what_was_said_twice_counts_once_and_what_was_forgotten_not_at_all() {
        let all = || vec![say(3, "never use a mock"), say(1, "Never use a mock"), say(2, "Sessions last 8 hours")];
        assert_eq!(order(all(), &BTreeSet::new()), [say(2, "Sessions last 8 hours"), Saying { again: 1, ..say(3, "never use a mock") }]);
        assert_eq!(order(all(), &BTreeSet::from(["sessions last 8 hours".into()])), [Saying { again: 1, ..say(3, "never use a mock") }]);
    }
}

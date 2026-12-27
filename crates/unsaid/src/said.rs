//! What the user said in earlier sessions of a project, word for word, so that
//! it holds in the next one without being said again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_sessions::words::{cut, hide, line as one_line, typed};
use agent_sessions::seek::{Request, heard, stems};
use agent_sessions::{EventKind, Session, hook, pages};
use serde::{Deserialize, Serialize};

use crate::lasting::sure;
use crate::review::is_instructions;

/// Agents cut a longer note from a hook, so what matters has to fit.
const ROOM: usize = 9_000;
/// What may be added to one request. It comes again with the next, so it is short.
const ASIDE: usize = 2_000;
/// And to the first one of a session.
const FIRST: usize = 5_000;
/// More than this of one message is a paste, and a longer sentence is no rule.
const WHOLE: usize = 4_000;
const LONGEST: usize = 400;
/// Shorter than this is "ok" or "go on".
const SHORTEST: usize = 15;
/// A sentence this sure to hold is told as a session starts.
const HOLDS: f64 = 0.35;
/// And one this sure before all others.
pub const SURE: f64 = 0.65;
/// What the newest message has over the oldest where both are as sure.
const RECENT: f64 = 0.1;
/// Of two messages that share this much of what is special in them, the later one replaces the other.
const SAME: f64 = 0.24;
/// With less it may, so both are told.
const ALIKE: f64 = 0.1;

/// One message of the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saying {
    pub at: String,
    pub text: String,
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
fn sayings(session: &Session, roots: &[PathBuf]) -> Vec<Saying> {
    let Some(place) = session.cwd.as_deref().and_then(|cwd| place(cwd, roots)) else { return Vec::new() };
    let mut out: Vec<(Saying, bool)> = Vec::new();
    let mut open = false;
    for event in &session.events {
        match &event.kind {
            EventKind::User(text) if !is_instructions(text) => {
                let said = tidy(text).map(|text| (Saying { at: event.at.clone().unwrap_or_default(), text }, matches!(place, Place::Inside)));
                open = said.is_some();
                out.extend(said);
            }
            EventKind::Call { input, .. } if let (Place::Above(names), true, Some(last)) = (&place, open, out.last_mut()) && !last.1 => {
                let input = input.to_string();
                last.1 = names.iter().any(|name| input.contains(name));
            }
            _ => {}
        }
    }
    let ever = out.iter().any(|(_, here)| *here);
    out.into_iter().filter(|(saying, here)| *here || ever && parts(&saying.text).iter().any(|part| part.sure > 0.5)).map(|(saying, _)| saying).collect()
}

/// A message as it is passed on: without what was pasted into it, and on one line.
fn tidy(text: &str) -> Option<String> {
    let own = one_line(&typed(text));
    // After a command of the agent, such as `/plan`, come the words of the user.
    let own = if own.starts_with('/') { own.split_once(' ').map(|(_, rest)| rest.to_owned())? } else { own };
    if own.chars().count() < SHORTEST || own.starts_with(['<', '{']) {
        return None;
    }
    Some(cut(&hide(&own), WHOLE))
}

/// The messages the user does not want to be told again, in lower case.
fn forgotten(file: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Everything that may be told, oldest first. Said twice, it counts as said the last time.
fn order(sayings: Vec<Saying>, forgotten: &BTreeSet<String>) -> Vec<Saying> {
    let mut last: BTreeMap<String, Saying> = BTreeMap::new();
    for saying in sayings {
        let text = saying.text.to_lowercase();
        if !forgotten.contains(&text) && last.get(&text).is_none_or(|kept| kept.at < saying.at) {
            last.insert(text, saying);
        }
    }
    let mut out: Vec<Saying> = last.into_values().collect();
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

fn read_with(repo: &Path) -> (Vec<Saying>, PathBuf, BTreeSet<String>) {
    let roots = roots(repo);
    let file = pages::store("unsaid-forgotten", &roots[0]);
    let forgotten = forgotten(&file);
    let all = pages::read("unsaid-words", &roots, |session| sayings(session, &roots)).into_iter().flatten().collect();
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
}

fn parts(text: &str) -> Vec<Part<'_>> {
    let list = sentences(text);
    let last = list.len().saturating_sub(1);
    // One that is longer than a rule was pasted.
    let judge = |(at, text): (usize, &'_ str)| if text.chars().count() > LONGEST { 0.0 } else { sure(text, at == 0, at == last) };
    list.iter().enumerate().map(|(at, text)| Part { text, sure: judge((at, text)) }).collect()
}

/// Everything the user said, by its words.
struct Past<'a> {
    all: &'a [Saying],
    parts: Vec<Vec<Part<'a>>>,
    words: Vec<BTreeSet<String>>,
    /// What a word says about a message that holds it: more, the fewer do.
    worth: BTreeMap<String, f64>,
}

impl<'a> Past<'a> {
    fn new(all: &'a [Saying]) -> Self {
        let parts: Vec<Vec<Part>> = all.iter().map(|saying| parts(&saying.text)).collect();
        let words: Vec<BTreeSet<String>> = all.iter().map(|saying| stems(&saying.text)).collect();
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for word in words.iter().flatten() {
            *count.entry(word.clone()).or_default() += 1;
        }
        let size = all.len().max(30) as f64;
        Self { all, parts, words, worth: count.into_iter().map(|(word, count)| (word, (size / count as f64).ln())).collect() }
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
        let lasting = (at + 1..self.all.len()).filter(|other| self.parts[*other].iter().any(|part| part.sure >= HOLDS));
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
        chosen.iter().map(|(at, kept)| excerpt(&self.all[*at], &self.parts[*at], kept)).collect()
    }
}

/// What still holds of everything that was said, each part oldest first: what is
/// sure to, and what may, as far as it fits. What a later message about the same
/// thing replaced is left out.
fn pick(all: &[Saying], room: usize) -> [Vec<Saying>; 2] {
    let past = Past::new(all);
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (at, parts) in past.parts.iter().enumerate() {
        found.extend(parts.iter().enumerate().filter(|(_, part)| part.sure >= HOLDS).map(|(part, text)| (text.sure, at, part)));
    }
    found.retain(|(_, at, _)| past.later(*at, SAME).is_none());
    // Where room is short, a later word is more likely to be the one that counts.
    let worth = |one: &(f64, usize, usize)| one.0 + RECENT * one.1 as f64 / all.len() as f64;
    found.sort_by(|a, b| worth(b).total_cmp(&worth(a)).then(b.1.cmp(&a.1)));
    let (sure, may): (Vec<_>, Vec<_>) = found.into_iter().partition(|(sure, ..)| *sure >= SURE);
    let mut left = room;
    [sure, may].map(|found| {
        let mut chosen = past.fit(found.into_iter().map(|(_, at, part)| (at, part)), left);
        chosen.sort_by_key(|(at, _)| *at);
        let told = past.told(&chosen);
        left = left.saturating_sub(told.iter().map(|saying| line(saying).chars().count() + 1).sum());
        told
    })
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
    let all = read(repo);
    let past = Past::new(&all);
    let mut known = BTreeSet::new();
    let mut out = Vec::new();
    for (at, parts) in past.parts.iter().enumerate().filter(|(at, _)| past.later(*at, SAME).is_none()) {
        let rules = parts.iter().filter(|part| part.sure >= least && (SHORTEST..=most).contains(&part.text.chars().count()));
        out.extend(rules.filter(|part| known.insert(part.text.to_lowercase())).map(|part| Saying { at: all[at].at.clone(), text: part.text.to_owned() }));
    }
    out
}

/// What the user said earlier about what they ask now, the best match first:
/// the sentences that share the rarest words with it, and those that hold
/// before the others. What the agent has `heard` in this session is left out.
fn matching(all: &[Saying], asked: &str, room: usize, heard: impl Fn(&str) -> bool) -> Vec<Saying> {
    let past = Past::new(all);
    let words: Vec<Vec<BTreeSet<String>>> = past.parts.iter().map(|parts| parts.iter().map(|part| stems(part.text)).collect()).collect();
    let Some(request) = Request::new(asked, past.words.iter().map(|words| words.iter().collect()).collect()) else { return Vec::new() };
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (at, words) in words.iter().enumerate() {
        let around = words.iter().map(|words| request.shares(words)).fold(0.0, f64::max);
        for (part, words) in words.iter().enumerate() {
            // The sentence beside it may be the one that names the thing.
            let value = request.shares(words).max(around / 2.0) * (0.1 + past.parts[at][part].sure);
            if value > 0.0 {
                found.push((value, at, part));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    // Beside a good match, one that shares only a common word is noise.
    let least = found.first().map_or(0.0, |best| best.0) * 0.2;
    let mut order: Vec<(usize, usize)> = Vec::new();
    for (_, at, part) in found.into_iter().filter(|(value, ..)| *value >= least) {
        // What may have replaced it comes with it, and before it.
        if let Some(later) = past.later(at, ALIKE) {
            order.extend(past.lasting(later).map(|part| (later, part)));
        }
        order.push((at, part));
    }
    if room > ASIDE {
        // The first request has room for lasting sentences that the start had none for.
        let mut rest: Vec<(f64, usize, usize)> = Vec::new();
        for (at, parts) in past.parts.iter().enumerate() {
            rest.extend(parts.iter().enumerate().filter(|(_, part)| part.sure >= HOLDS).map(|(part, text)| (text.sure, at, part)));
        }
        rest.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        order.extend(rest.into_iter().map(|(_, at, part)| (at, part)));
    }
    let mut known = BTreeSet::new();
    order.retain(|(at, part)| known.insert((*at, *part)) && !heard(past.parts[*at][*part].text));
    past.told(&past.fit(order.into_iter(), room))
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
    Saying { at: saying.at.clone(), text: text.trim_end().to_owned() }
}

/// What goes with a request: what the user said about it in sessions before
/// this one. `log` holds what this session has already heard.
pub fn recall(repo: &Path, asked: &str, log: &str) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project that may matter here, the best match first, word for word. The requests in it are done. What it says about how things are here, or how the user wants them, still holds: follow it without being asked, and say where you did. Where two lines differ, the one with the later date holds.";
    let all = read(repo);
    let asked = one_line(&typed(asked));
    let room = if log.contains(&HEAD[..60]) { ASIDE } else { FIRST };
    let lines = matching(&all, &asked, room, |text| asked.contains(text) || heard(log, text)).iter().map(line).collect::<Vec<_>>().join("\n");
    (!lines.is_empty()).then(|| format!("{HEAD}\n{lines}"))
}

pub fn line(saying: &Saying) -> String {
    format!("- {}: {}", saying.at.get(..10).unwrap_or("earlier"), cut(&saying.text, LONGEST))
}

/// What an agent is told as its session starts, in at most `used` less than all the room there is.
pub fn tell(repo: &Path, used: usize) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project about how things are here, or how the user wants them, oldest first, word for word. It still holds unless a later line changes it: follow it without being asked, and say where you did.";
    const MAY: &str = "This was said too. Requests in it are done, but it may hold something that still counts:";
    let all = read(repo);
    let [sure, may] = pick(&all, ROOM.saturating_sub(used + HEAD.len() + MAY.len() + 100));
    let more = all.len().saturating_sub(sure.len() + may.len());
    if all.is_empty() {
        return None;
    }
    let block = |head: &str, told: &[Saying]| (!told.is_empty()).then(|| format!("{head}\n{}", told.iter().map(line).collect::<Vec<_>>().join("\n")));
    let more = (more > 0).then(|| format!("({more} more: `unsaid said <word>` finds them)"));
    Some([block(HEAD, &sure), block(MAY, &may), more].into_iter().flatten().collect::<Vec<_>>().join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(day: usize, text: &str) -> Saying {
        Saying { at: format!("2026-12-{day:02}T10:00:00Z"), text: text.into() }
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
        let texts = |session: &Session| sayings(session, std::slice::from_ref(&root)).into_iter().map(|saying| saying.text).collect::<Vec<_>>();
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
        let [sure, may] = pick(&all, 2_000);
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
        let [sure, _] = pick(&all, 200);
        assert_eq!(texts(&sure), ["… We never deploy on a Friday."]);
    }

    #[test]
    fn the_later_word_replaces_the_earlier_one() {
        let mut all = vec![say(1, "customers can always cancel a booking until 2 hours before the pickup"), say(9, "customers can always cancel a booking until 4 hours before the pickup")];
        all.extend((10..28).map(|n| say(n, &format!("Move picture {n} over there"))));
        let [sure, may] = pick(&all, 2_000);
        let told = [texts(&sure), texts(&may)].concat().join("\n");
        assert!(told.contains("4 hours") && !told.contains("2 hours"), "{told}");
        // Said in other words it is not sure to be the same thing, so both are told, the later one first.
        all[1] = say(9, "drivers stood in front of a closed door again, so from now on the pickup is free to cancel only until 4 hours before");
        let found = matching(&all, "Write the text about how to cancel a pickup", ASIDE, |_| false);
        assert!(found[0].text.contains("4 hours"), "{found:?}");
    }

    #[test]
    fn a_request_finds_what_was_said_about_it_long_ago() {
        let mut all = vec![say(1, "Rename the button. The reset links die after 45 minutes."), say(2, "telefonları başında 00 ile tutuyoruz")];
        all.extend((0..400).map(|n| say(3, &format!("We changed row {n} of the product list, it is not blue"))));
        let found = |asked: &str, heard: &str| matching(&all, asked, ASIDE, |text| heard.contains(text)).into_iter().map(|saying| saying.at[8..10].to_owned()).collect::<Vec<_>>();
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
        assert_eq!(order(all(), &BTreeSet::new()), [say(2, "Sessions last 8 hours"), say(3, "never use a mock")]);
        assert_eq!(order(all(), &BTreeSet::from(["sessions last 8 hours".into()])), [say(3, "never use a mock")]);
    }
}

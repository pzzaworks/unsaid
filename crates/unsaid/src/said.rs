//! What the user said in earlier sessions of a project, word for word, so that
//! it holds in the next one without being said again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::words::{cut, hide, line as one_line, typed};
use agent_sessions::{EventKind, Session, hook, pages};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::review::is_instructions;

/// Agents cut a longer note from a hook, so what matters has to fit.
const ROOM: usize = 9_000;
/// The part of it that only lasting words may fill.
const LASTING: usize = 6_500;
/// More than this of one message is an order or a paste, not a habit.
const LONGEST: usize = 400;
/// Shorter than this is "ok" or "go on".
const SHORTEST: usize = 15;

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
    out.into_iter().filter(|(saying, here)| *here || ever && lasts(&saying.text)).map(|(saying, _)| saying).collect()
}

/// A message as it is passed on: without what was pasted into it, on one line, and short.
fn tidy(text: &str) -> Option<String> {
    let own = one_line(&typed(text));
    // After a command of the agent, such as `/plan`, come the words of the user.
    let own = if own.starts_with('/') { own.split_once(' ').map(|(_, rest)| rest.to_owned())? } else { own };
    if own.chars().count() < SHORTEST || own.starts_with(['<', '{']) {
        return None;
    }
    Some(shorten(&hide(&own)))
}

/// A long message comes down to the sentences that sound lasting, or to its start.
fn shorten(text: &str) -> String {
    if text.chars().count() <= LONGEST {
        return text.to_owned();
    }
    let mut out = String::new();
    for sentence in text.split_inclusive(['.', '!', '?', ';']).filter(|sentence| lasts(sentence)) {
        if out.chars().count() + sentence.chars().count() > LONGEST {
            break;
        }
        out.push_str(sentence);
    }
    let out = out.trim();
    if out.is_empty() { cut(text, LONGEST) } else { out.to_owned() }
}

/// Whether words sound as if they were meant for more than one task: they carry
/// a number, or say how things always are. Other words are told too, after these.
fn lasts(text: &str) -> bool {
    static SIGNS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\d|\b(always|never|every ?time|from now on|any ?more|by default|we|our|ours|must|mustn't|should|shouldn't|don't|do not|no longer|instead|only|prefer|rule|rules|policy|legal|everywhere",
            r"|hep|her zaman|her seferinde|asla|hi[cç]|sak[ıi]n|bundan sonra|art[ıi]k|bizde|bizim|biz|olmas[ıi]n|olmamal[ıi]|olmal[ıi]|laz[ıi]m|gerek|sadece|yerine|s[uü]rekli",
            r"|immer|nie|niemals|ab jetzt|nur|wir|unsere?|siempre|nunca|jamás|solo|nuestr[oa]|toujours|jamais|nous|notre|sempre|mai|nosso|noi)\b",
            r"|всегда|никогда|только|总是|从不|必须|不要|只|いつも|常に|必ず|しない|항상|절대"
        ))
        .expect("a valid pattern")
    });
    SIGNS.is_match(text)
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
    let all = pages::read("unsaid-said", &roots, |session| sayings(session, &roots)).into_iter().flatten().collect();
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

/// The sayings that fit into `room`, oldest first: the lasting ones before the others, the newest before the older.
fn pick(all: &[Saying], room: usize) -> Vec<&Saying> {
    let mut left = room;
    let mut chosen = BTreeSet::new();
    let mut take = |at: usize, floor: usize| {
        let size = line(&all[at]).chars().count() + 1;
        if size + floor <= left && chosen.insert(at) {
            left -= size;
        }
    };
    let newest = || (0..all.len()).rev();
    newest().filter(|at| lasts(&all[*at].text)).for_each(|at| take(at, room.saturating_sub(LASTING)));
    newest().for_each(|at| take(at, 0));
    chosen.into_iter().map(|at| &all[at]).collect()
}

pub fn line(saying: &Saying) -> String {
    format!("- {}: {}", saying.at.get(..10).unwrap_or("earlier"), saying.text)
}

/// What an agent is told as its session starts, in at most `used` less than all the room there is.
pub fn tell(repo: &Path, used: usize) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project, oldest first, word for word. The requests in it are done. What it says about how things are here, or how the user wants them, still holds unless a later line changes it: follow it without being asked, and say where you did.";
    let all = read(repo);
    let chosen = pick(&all, ROOM.saturating_sub(used + HEAD.len() + 100));
    let more = all.len() - chosen.len();
    let more = if more > 0 { format!("\n({more} more: `unsaid said <word>` finds them)") } else { String::new() };
    let lines = chosen.into_iter().map(line).collect::<Vec<_>>().join("\n");
    (!lines.is_empty()).then(|| format!("{HEAD}\n{lines}{more}"))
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

    #[test]
    fn a_long_message_keeps_its_lasting_sentences() {
        let filler = "Look at the page and move the picture a little to the left side. ".repeat(12);
        assert_eq!(shorten(&format!("{filler}Sessions always last 8 hours. {filler}")), "Sessions always last 8 hours.");
        assert!(shorten(&filler).ends_with("[…]") && shorten(&filler).chars().count() <= LONGEST + 4);
    }

    #[test]
    fn words_in_other_languages_last_too() {
        for text in ["bizde oturumlar hep sekiz saat", "bundan sonra push etme", "Wir nutzen immer Postgres", "siempre en inglés", "测试必须通过", "We never mock the database"] {
            assert!(lasts(text), "{text}");
        }
        assert!(!lasts("Rename the button and move it"));
    }

    #[test]
    fn lasting_words_come_before_newer_errands() {
        let mut all = vec![say(1, "Reset links always die after twenty minutes")];
        all.extend((0..60).map(|n| say(2 + n / 10, &format!("Please move the {} picture {}", "x".repeat(n), "over there ".repeat(12)))));
        let chosen = pick(&all, 1_500);
        assert_eq!(chosen[0], &all[0]);
        assert_eq!(chosen.last().unwrap(), &all.last().unwrap());
        assert!(chosen.iter().map(|saying| line(saying).chars().count() + 1).sum::<usize>() <= 1_500);
    }

    #[test]
    fn what_was_said_twice_counts_once_and_what_was_forgotten_not_at_all() {
        let all = || vec![say(3, "never use a mock"), say(1, "Never use a mock"), say(2, "Sessions last 8 hours")];
        assert_eq!(order(all(), &BTreeSet::new()), [say(2, "Sessions last 8 hours"), say(3, "never use a mock")]);
        assert_eq!(order(all(), &BTreeSet::from(["sessions last 8 hours".into()])), [say(3, "never use a mock")]);
    }
}

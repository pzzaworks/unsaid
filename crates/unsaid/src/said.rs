//! What the user said in earlier sessions of a project, word for word, so that
//! it holds in the next one without being said again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use agent_sessions::words::{cut, hide, line as one_line, typed};
use agent_sessions::seek::{Request, heard, stems};
use agent_sessions::{EventKind, Session, hook, pages};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::review::is_instructions;

/// Agents cut a longer note from a hook, so what matters has to fit.
const ROOM: usize = 9_000;
/// The part of it that is kept for orders, which may hold a habit too.
const ORDERS: usize = 2_500;
/// What may be added to one request. It comes again with the next, so it is short.
const ASIDE: usize = 2_500;
/// And to the first one of a session.
const FIRST: usize = 6_000;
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

/// How likely a sentence holds beyond the day it was said, from 0 for an order
/// or a question to 4 for one that says how things always are.
fn weight(sentence: &str) -> usize {
    static ALWAYS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(always|never|every ?time|from now on|any ?more|by default|no longer|with us|ours?|policy|rules?|legal|convention|standard",
            r"|hep|her zaman|her seferinde|asla|sak[ıi]n|bundan sonra|art[ıi]k|bizde|bizim|s[uü]rekli|kural",
            r"|immer|niemals|ab jetzt|bei uns|unsere?|siempre|nunca|jamás|nuestr[oa]s?|toujours|jamais|chez nous|notre|sempre|mai|nosso|noi)\b",
            r"|всегда|никогда|总是|从不|いつも|常に|必ず|항상|절대"
        ))
        .expect("a valid pattern")
    });
    // What is forbidden, demanded or kept, and by whom.
    static HOLDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(don't|do not|doesn't|can't|cannot|must|mustn't|has to|have to|needs? to|not even|nothing|nobody|no one|stays?|keep|instead of|rather than|only|at (?:most|least)|max(?:imum)?|min(?:imum)?|per|each|every|prefer|insists?|allowed|agreed|contract|requires?|required|customers?|clients?|support|partners?|law",
            r"|olmas[ıi]n|olmamal[ıi]|olmal[ıi]|laz[ıi]m|gerek(?:iyor)?|sadece|en (?:az|fazla)|yasak|istemiyor|istiyor|m[uü][sş]teri(?:ler)?|kullanm[ıi]yoruz|kullan[ıi]yoruz",
            r"|nur|kein(?:e|en)?|nicht|muss|m[uü]ssen|darf|d[uü]rfen|h[oö]chstens|mindestens|kunden?|solo|nada|debe[n]?|hay que|m[aá]ximo|m[ií]nimo|clientes?|seulement|jamais|doit|doivent|il faut|au (?:plus|moins)|maximum|clients)\b"
        ))
        .expect("a valid pattern")
    });
    // What was so on that day, or happened to the one who writes.
    static TODAY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(today|yesterday|tomorrow|tonight|this (?:morning|week|afternoon)|last (?:week|night)|right now|for now|just now|i'm|i am|i was|i spent|i just|i've|i'll|let me|lol|thanks",
            r"|bug[uü]n|d[uü]n|yar[ıi]n|[sş]imdi|[sş]imdilik|ge[cç]en hafta|heute|gestern|morgen|gerade|ich bin|ich habe|hoy|ayer|ma[nñ]ana|ahora|estoy|aujourd'hui|hier|demain|je suis|j'ai)\b"
        ))
        .expect("a valid pattern")
    });
    static ORDER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:(?:and|then|now|also|please|ok(?:ay)?|so|hey|quick one|can you|could you)[,: ]+)*(?:add|answer|build|bump|call|change|check|commit|continue|create|delete|do|does|did|explain|find|fix|give|go|how|implement|install|is|are|list|look|make|move|open|print|push|put|read|remove|rename|replace|review|run|say|search|show|sort|split|take|tell|test|try|update|use|what|when|where|which|why|write)\b",
            r"|\b(?:ekle|yaz|sil|d[uü]zelt|de[gğ]i[sş]tir|s[oö]yle|g[oö]ster|bak|[cç]al[ıi][sş]t[ıi]r|kald[ıi]r|olu[sş]tur|yap)(?:[ıi]n)?[.!]?$"
        ))
        .expect("a valid pattern")
    });
    let holds = HOLDS.is_match(sentence);
    if sentence.ends_with(['?', '？']) {
        return 0;
    }
    if ORDER.is_match(sentence) && !ALWAYS.is_match(sentence) {
        // "Use X for dates, not Y" is an order that lasts, and "add Y" is none.
        return usize::from(holds);
    }
    let sure = 1 + 2 * usize::from(ALWAYS.is_match(sentence)) + usize::from(holds) + usize::from(!holds && lasts(sentence));
    sure.min(4) - usize::from(TODAY.is_match(sentence) && sure > 1)
}

/// What fits into `room`, oldest first. Sentences that sound lasting come before
/// plain ones, those before orders, and the newest of a kind before the older.
fn pick(all: &[Saying], room: usize) -> Vec<Saying> {
    if all.iter().map(|saying| line(saying).chars().count() + 1).sum::<usize>() <= room {
        return all.to_vec();
    }
    let parts: Vec<Vec<&str>> = all.iter().map(|saying| sentences(&saying.text)).collect();
    let mut chosen: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut left = room;
    for wanted in (0..=4).rev() {
        let floor = if wanted > 0 { ORDERS.min(room / 4) } else { 0 };
        for at in (0..all.len()).rev() {
            let fits: Vec<usize> = (0..parts[at].len()).filter(|part| weight(parts[at][*part]) == wanted).collect();
            // An order says what a sentence beside it was about only where there is none.
            if fits.is_empty() || wanted == 0 && chosen.contains_key(&at) {
                continue;
            }
            // The date in front of a new line, and a mark where something is left out.
            let size = fits.iter().map(|part| parts[at][*part].chars().count() + 3).sum::<usize>() + if chosen.contains_key(&at) { 0 } else { 15 };
            if size + floor <= left {
                left -= size;
                chosen.entry(at).or_default().extend(fits);
            }
        }
    }
    chosen.into_iter().map(|(at, kept)| excerpt(&all[at], &parts[at], &kept)).collect()
}

/// What the user said earlier about what they ask now: the sentences that share
/// the rarest words with it, and those that sound lasting before the others.
/// What the agent has `heard` in this session is left out.
fn matching(all: &[Saying], asked: &str, room: usize, heard: impl Fn(&str) -> bool) -> Vec<Saying> {
    let parts: Vec<Vec<&str>> = all.iter().map(|saying| sentences(&saying.text)).collect();
    let words: Vec<Vec<BTreeSet<String>>> = parts.iter().map(|parts| parts.iter().map(|part| stems(part)).collect()).collect();
    let Some(request) = Request::new(asked, words.iter().map(|words| words.iter().flatten().collect()).collect()) else { return Vec::new() };
    let worth = |words: &BTreeSet<String>| request.shares(words);
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (at, words) in words.iter().enumerate() {
        let around = words.iter().map(worth).fold(0.0, f64::max);
        for (part, words) in words.iter().enumerate() {
            // The sentence beside it may be the one that names the thing.
            let value = worth(words).max(around / 3.0) * [0.4, 1.0, 1.6, 2.2, 2.6][weight(parts[at][part]).min(4)];
            if value > 0.0 && !heard(parts[at][part]) {
                found.push((value, at, part));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    // Beside a good match, one that shares only a common word is noise.
    let least = found.first().map_or(0.0, |best| best.0) * 0.15;
    found.retain(|(value, ..)| *value >= least);
    if room > ASIDE {
        // The first request has room for lasting sentences that the start had none for.
        let mut rest: Vec<(f64, usize, usize)> = Vec::new();
        for (at, parts) in parts.iter().enumerate() {
            rest.extend(parts.iter().enumerate().filter(|(_, part)| weight(part) > 1 && !heard(part)).map(|(at_part, part)| (weight(part) as f64, at, at_part)));
        }
        rest.retain(|(_, at, part)| !found.iter().any(|(_, a, b)| (a, b) == (at, part)));
        rest.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        found.extend(rest);
    }
    let mut chosen: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut left = room;
    for (_, at, part) in found {
        let size = parts[at][part].chars().count() + 3 + if chosen.contains_key(&at) { 0 } else { 15 };
        if size <= left {
            left -= size;
            chosen.entry(at).or_default().insert(part);
        }
    }
    chosen.into_iter().map(|(at, kept)| excerpt(&all[at], &parts[at], &kept)).collect()
}

/// A message with a mark where something is left out.
fn excerpt(saying: &Saying, parts: &[&str], kept: &BTreeSet<usize>) -> Saying {
    let mut text = String::new();
    let mut next = 0;
    for part in kept {
        text.push_str(if *part > next { "… " } else { "" });
        text.push_str(parts[*part]);
        text.push(' ');
        next = part + 1;
    }
    Saying { at: saying.at.clone(), text: text.trim_end().to_owned() }
}

/// What goes with a request: what the user said about it in sessions before
/// this one. `log` holds what this session has already heard.
pub fn recall(repo: &Path, asked: &str, log: &str) -> Option<String> {
    const HEAD: &str = "What the user said in earlier sessions of this project that may matter here, oldest first, word for word. The requests in it are done. What it says about how things are here, or how the user wants them, still holds unless a later line changes it: follow it without being asked, and say where you did.";
    let all = read(repo);
    let asked = one_line(&typed(asked));
    let room = if log.contains(&HEAD[..60]) { ASIDE } else { FIRST };
    let lines = matching(&all, &asked, room, |text| asked.contains(text) || heard(log, text)).iter().map(line).collect::<Vec<_>>().join("\n");
    (!lines.is_empty()).then(|| format!("{HEAD}\n{lines}"))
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
    let lines = chosen.iter().map(line).collect::<Vec<_>>().join("\n");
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
        all.extend((0..60).map(|n| say(2 + n / 10, format!("Please move the {} picture {}", "x".repeat(n), "over there ".repeat(12)).trim())));
        let chosen = pick(&all, 1_500);
        assert_eq!(chosen[0], all[0]);
        assert_eq!(chosen.last(), all.last());
        assert!(chosen.iter().map(|saying| line(saying).chars().count() + 1).sum::<usize>() <= 1_500);
    }

    #[test]
    fn the_order_around_a_rule_is_left_out() {
        let texts = |text: &str| pick(&[say(1, text), say(2, &"Move the picture. ".repeat(60))], 200).remove(0).text;
        assert_eq!(texts("Rename a.ts to b.ts. Shipping is free from 6.90 on. Is that clear?"), "… Shipping is free from 6.90 on.");
        assert_eq!(texts("Bizde oturumlar hep 8 saat. Yorum ekle."), "Bizde oturumlar hep 8 saat.");
        assert_eq!(texts("Rename a.ts to b.ts. Then run it."), "Rename a.ts to b.ts. Then run it.");
        let all = [say(1, "Rename a.ts to b.ts. Shipping is free from 6.90 on.")];
        assert_eq!(pick(&all, 200), all, "with room for everything, nothing is left out");
        assert_eq!(["Why do you always ask?", "Add 3 tests", "It looks fine", "We round every line", "Always run the tests", "Use pnpm, not npm, only that", "I'm at it for 3 hours today"].map(weight), [0, 0, 1, 2, 4, 1, 1]);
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
    fn what_was_said_twice_counts_once_and_what_was_forgotten_not_at_all() {
        let all = || vec![say(3, "never use a mock"), say(1, "Never use a mock"), say(2, "Sessions last 8 hours")];
        assert_eq!(order(all(), &BTreeSet::new()), [say(2, "Sessions last 8 hours"), say(3, "never use a mock")]);
        assert_eq!(order(all(), &BTreeSet::from(["sessions last 8 hours".into()])), [say(3, "never use a mock")]);
    }
}

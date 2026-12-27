//! Holds what a session wrote to the rules that the user gave in earlier ones,
//! where that can be told for sure, in their words or in the English line that an
//! agent noted of them: another number, a package that was turned
//! down, a file that was to be left alone.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use agent_sessions::seek::stems;
use agent_sessions::words::cut;
use agent_sessions::{Action, Event, EventKind, Session, actions};
use regex::Regex;

use crate::amount;
use crate::review::{Choice, Kind, Prose};
use crate::lasting::sure;
use crate::said::{SURE, Saying};
use crate::script::digits;

/// Words of a name that say what kind of number it is, not what it is about.
const PLAIN: &[&str] = &["max", "min", "limit", "count", "size", "defau", "ttl", "timeo", "time", "durat", "total", "numbe", "lengt", "expir", "value", "allow", "day", "hour", "minut", "secon", "week", "month", "year", "inter", "after", "age", "lifet", "windo"];

/// Names of files that say nothing about what the numbers in them are for.
const ANY: &[&str] = &["id", "ids", "index", "main", "app", "util", "helpe", "commo", "share", "confi", "setti", "const", "type", "lib", "core", "base", "model", "store", "serve"];

/// The rule about the thing that a value is for, and whether one of its numbers is this one.
fn number<'a>(choice: &Choice, rules: &'a [Saying]) -> Option<(&'a Saying, bool)> {
    let pick = choice.pick();
    // `DAY_MS` is no limit, only a unit.
    let name = amount::unit(&choice.question).0.split(' ').filter(|word| !amount::is_unit(word)).collect::<Vec<_>>().join(" ");
    let telling = |text: &str| stems(text).into_iter().filter(|word| !PLAIN.contains(&word.as_str())).collect::<Vec<_>>();
    // `MIN_LENGTH` in `password.mjs` is about passwords.
    let file = choice.file.rsplit('/').next().and_then(|name| name.split('.').next()).unwrap_or_default();
    let named = Some(telling(&name)).filter(|words| !words.is_empty());
    // That is a weaker hint, so the sentence has to sound like a rule for sure.
    let least = if named.is_some() { 0.0 } else { SURE };
    let about = named.unwrap_or_else(|| telling(file).into_iter().filter(|word| !ANY.contains(&word.as_str())).collect());
    // "At least 14" says nothing about the most.
    static LEAST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:at least|min\w*|(?:no|not|never|nothing) (?:less|fewer|shorter|lower|below|under)|or (?:more|longer))\b").expect("a valid pattern"));
    static MOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:at most|max\w*|(?:no|not|never) (?:more|longer|higher) than|never (?:over|above)|up to)\b").expect("a valid pattern"));
    let word = |words: &[&str]| choice.question.split(' ').any(|word| words.contains(&word));
    let other_end = |text: &str| word(&["max", "maximum", "most"]) && LEAST.is_match(text) && !MOST.is_match(text) || word(&["min", "minimum", "least"]) && MOST.is_match(text) && !LEAST.is_match(text);
    // "Merge the entries 311 and 1290" names two things and limits nothing.
    static ENTRY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:#|\b(?:ids?|nr|no|entr(?:y|ies)|tickets?|issues?|row|line)\b\.?:? ?#?)\d").expect("a valid pattern"));
    // The last word on it counts.
    let whole = |rule: &Saying| digits(&rule.whole());
    let rule = rules.iter().rev().find(|rule| {
        let text = whole(rule);
        let words = stems(&text);
        !ENTRY.is_match(&text) && !about.is_empty() && !other_end(&text) && about.iter().all(|word| words.contains(word)) && Prose::new(&text).gives_like(&pick) && (!rule.noted.is_empty() || sure(&rule.text, true, true) >= least)
    })?;
    Some((rule, Prose::new(&whole(rule)).answers(&pick)))
}

/// The rule that turns a package down: "no moment here", "date-fns instead of moment".
fn turned_down<'a>(name: &str, rules: &'a [Saying]) -> Option<&'a Saying> {
    const NO: &str = r"no|not|never|without|instead of|rather than|don't (?:use|want|add)|do not (?:use|want|add)";
    const AFTER: &str = r"is out|is banned";
    let name = regex::escape(&name.to_lowercase());
    let turned = Regex::new(&format!(r"(?:^|[^\w-])(?:(?:{NO}) (?:\w+ )?`?{name}`?|`?{name}`? (?:\w+ )?(?:{AFTER}))(?:$|[^\w/-])")).ok()?;
    rules.iter().rev().find(|rule| turned.is_match(&rule.whole().to_lowercase()))
}

/// The files and folders that a rule says to leave alone.
fn alone(rule: &str) -> impl Iterator<Item = &str> {
    static ALONE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:lea?ve?\b.*\balone|(?:don'?t|do not|never|nobody|no one|must not) (?:touch|edit|change|modify)\w*|must not be (?:touched|edited|changed|modified)|hands off|off limits|read.?only)").expect("a valid pattern")
    });
    static PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w@.\[\]-]*(?:/[\w@.\[\]-]+)+/?|[\w-]+\.\w{1,5}\b").expect("a valid pattern"));
    let says = ALONE.is_match(rule);
    PATH.find_iter(rule).filter(move |_| says).map(|path| path.as_str().trim_start_matches("./").trim_end_matches(['/', '.']))
}

/// The rule that says to leave a file or its folder alone.
fn left_alone<'a>(file: &str, rules: &'a [Saying]) -> Option<&'a Saying> {
    let holds = |path: &str| {
        file == path || file.strip_prefix(path).is_some_and(|rest| rest.starts_with('/')) || !path.contains('/') && file.rsplit('/').next() == Some(path)
    };
    rules.iter().rev().find(|rule| alone(&rule.whole()).any(holds))
}

/// Whether the agent spoke of the file after it changed it, and the user went on.
fn accepted(after: &[Event], name: &str) -> bool {
    let told = after.iter().position(|event| matches!(&event.kind, EventKind::Agent(text) if text.contains(name)));
    told.is_some_and(|at| after[at..].iter().any(|event| matches!(event.kind, EventKind::User(_))))
}

/// How a session's work stands to the rules of earlier ones.
#[derive(Debug, Default)]
pub struct Held {
    /// What goes against a rule, as a line for each: what it is, and what the user had said.
    pub against: Vec<String>,
    /// The values that are as the user said, so there is nothing to tell about them.
    pub said: Vec<String>,
    kept: BTreeSet<String>,
    broken: BTreeSet<String>,
}

impl Held {
    /// How many of the rules that the work had to do with it keeps, in one line for the user.
    pub fn summary(&self) -> Option<String> {
        let kept = self.kept.difference(&self.broken).count();
        let all = kept + self.broken.len();
        let which = |rules: &BTreeSet<String>| rules.iter().map(|rule| format!("\"{}\"", cut(rule, 60))).collect::<Vec<_>>().join(", ");
        let not = if self.broken.is_empty() { String::new() } else { format!(". Not kept: {}", which(&self.broken)) };
        (all > 0).then(|| format!("unsaid: {kept} of {all} {} kept that you gave in earlier sessions and this work had to do with{not}", if all == 1 { "rule is" } else { "rules are" }))
    }
}

/// Holds everything in a session to the rules. Words of this session win over older ones.
pub fn hold(session: &Session, repo: &Path, choices: &[(&Path, &Choice)], rules: &[Saying]) -> Held {
    let asked: String = session.events.iter().filter_map(|event| if let EventKind::User(text) = &event.kind { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join("\n");
    // Its own requests are on disk like the earlier ones.
    let said_now = asked.split_whitespace().collect::<Vec<_>>().join(" ");
    let rules: Vec<Saying> = rules.iter().filter(|rule| !said_now.contains(&rule.text)).cloned().collect();
    let rules = rules.as_slice();
    let mut out = Vec::new();
    let mut kept = BTreeSet::new();
    let mut said = Vec::new();
    let mut broken = BTreeSet::new();
    let mut tell = |what: String, rule: &Saying| {
        broken.insert(rule.text.clone());
        let line = format!("- {what}, but on {} the user said: \"{}\"{}", rule.at.get(..10).unwrap_or("an earlier day"), rule.text, rule.beside());
        if !out.contains(&line) {
            out.push(line);
        }
    };
    for (root, choice) in choices.iter().filter(|(_, choice)| choice.settled.is_none() && !choice.answered) {
        let rule = match choice.kind {
            Kind::Value => match number(choice, rules) {
                Some((rule, true)) => {
                    kept.insert(rule.text.clone());
                    said.push(choice.to_string());
                    None
                }
                found => found.map(|(rule, _)| rule),
            },
            Kind::Package => turned_down(choice.question.trim_start_matches("package "), rules),
            _ => None,
        };
        let file = root.join(&choice.file);
        rule.into_iter().for_each(|rule| tell(format!("{choice} in {}:{}", file.strip_prefix(repo).unwrap_or(&file).display(), choice.line), rule));
    }
    let mut wrote = false;
    for (at, event) in session.events.iter().enumerate() {
        let EventKind::Call { name, input, .. } = &event.kind else { continue };
        for action in actions(name, input) {
            let Action::Write { path, .. } = action else { continue };
            wrote = true;
            let path = Path::new(&path);
            let Some(file) = (if path.is_absolute() { path.strip_prefix(repo).ok() } else { Some(path) }).and_then(Path::to_str) else { continue };
            let name = file.rsplit('/').next().unwrap_or(file);
            left_alone(file, rules).filter(|_| !asked.contains(name) && !accepted(&session.events[at..], name)).into_iter().for_each(|rule| tell(format!("you changed {file}"), rule));
        }
    }
    // Work that wrote something could have changed those files too.
    kept.extend(rules.iter().filter(|rule| wrote && alone(&rule.whole()).any(|path| path.contains(['/', '.']) && repo.join(path).exists())).map(|rule| rule.text.clone()));
    Held { against: out, said, kept, broken }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Pick;

    fn rules(texts: &[&str]) -> Vec<Saying> {
        texts.iter().enumerate().map(|(day, text)| Saying { at: format!("2026-12-{:02}T10:00:00Z", day + 1), text: (*text).into(), ..Saying::default() }).collect()
    }

    fn value(question: &str, answer: &str) -> Choice {
        Choice::new(Kind::Value, Pick { question: question.into(), answer: answer.into() }, "src/a.ts".into(), 3, None)
    }

    #[test]
    fn the_number_of_an_entry_is_no_limit() {
        let rules = [Saying { at: "2026-12-01".into(), text: "always merge the double entries of Lola, ids 311 and 1290, when the owner is the same".into(), ..Saying::default() }];
        for file in ["src/ids.mjs", "src/entries.mjs", "src/owner.mjs"] {
            assert!(number(&Choice { file: file.into(), ..value("length", "10") }, &rules).is_none(), "{file}");
        }
    }

    #[test]
    fn another_number_for_the_same_thing_goes_against_a_rule() {
        let rules = rules(&["reset links die after 20 minutes", "a password here is never shorter than 12 characters", "an sms has at most 160 characters, a phone does not matter", "reset links die after 45 minutes"]);
        let found = |question: &str, answer: &str| number(&value(question, answer), &rules).filter(|(_, kept)| !kept).map(|(rule, _)| rule.at[8..10].to_owned());
        assert_eq!(found("reset link ttl minutes", "30").as_deref(), Some("04"), "the later rule counts");
        assert_eq!(found("reset link ttl minutes", "45"), None);
        assert_eq!(found("reset link ttl ms", "2700000"), None, "45 minutes in another unit");
        assert_eq!(found("password min length", "8").as_deref(), Some("02"));
        assert_eq!(found("invoice ttl minutes", "30"), None, "nobody spoke of invoices");
        assert_eq!(found("max attempts", "3"), None);
        assert_eq!(found("password max length", "128"), None, "the rule is about the least");
        let inside = |file: &str| number(&Choice { file: file.into(), ..value("min length", "8") }, &rules).filter(|(_, kept)| !kept).map(|(rule, _)| rule.at[8..10].to_owned());
        assert_eq!((inside("src/password.mjs").as_deref(), inside("src/name.mjs")), (Some("02"), None), "the file says what it is about");
    }

    #[test]
    fn a_package_that_was_turned_down_goes_against_a_rule() {
        let rules = rules(&["we use date-fns, not moment", "use fetch instead of axios", "zod is fine for that"]);
        assert!(turned_down("moment", &rules).is_some() && turned_down("axios", &rules).is_some());
        assert!(turned_down("zod", &rules).is_none() && turned_down("date-fns", &rules).is_none() && turned_down("moment-timezone", &rules).is_none());
    }

    /// Words in a language that nothing here can read, and what the agent noted of them.
    fn noted(text: &str, note: &str) -> [Saying; 1] {
        [Saying { at: "2026-12-05T10:00:00Z".into(), text: text.into(), noted: vec![note.into()], ..Saying::default() }]
    }

    #[test]
    fn a_rule_in_any_language_is_held_to_by_its_note() {
        let short = noted("漢字 12", "Passwords have at least 12 characters.");
        assert_eq!(number(&value("password min length", "8"), &short).map(|(_, kept)| kept), Some(false));
        assert_eq!(number(&value("password min length", "12"), &short).map(|(_, kept)| kept), Some(true));
        assert!(number(&value("password max length", "128"), &short).is_none(), "the rule is about the least");
        let other = noted("漢字 14", "Passwords have at least 12 characters.");
        assert!(number(&value("password min length", "8"), &other).is_none(), "the user never said 12");
        assert!(turned_down("moment", &noted("漢字 moment", "Do not use moment, use date-fns.")).is_some());
        assert!(left_alone("src/pay/a.ts", &noted("src/pay 漢字", "Never touch src/pay.")).is_some());
    }

    #[test]
    fn a_file_that_was_to_be_left_alone_goes_against_a_rule() {
        let rules = rules(&["leav src/lib/routing alone thats marcos", "dont touch legacy.css", "src/pay is where the money is"]);
        assert!(left_alone("src/lib/routing/order.ts", &rules).is_some() && left_alone("web/legacy.css", &rules).is_some());
        assert!(left_alone("src/lib/routings.ts", &rules).is_none() && left_alone("src/pay/a.ts", &rules).is_none());
    }
}
